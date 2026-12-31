use crate::pill::Pill;
use idolfestive_core::{
    AdbConfig, MemorySnapshot, RuntimeConfig, RuntimeEnvironment, ServerRunMode,
    auto_reverse_with_config,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _,
    alert::Alert,
    button::{Button, ButtonVariants as _},
    description_list::{DescriptionItem, DescriptionList},
    group_box::GroupBox,
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
    notification::Notification,
    scroll::ScrollableElement as _,
    spinner::Spinner,

    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::sync::Arc;
use std::time::Duration;

use crate::app_state::{
    GuiLaunchOptions, LoadStatus, RuntimeSnapshot, ServerLifecycle, ServerProcessState,
    probe_tcp_listening,
};
use crate::logs::{LogSource, LogsTab, RuntimeLogHub};

pub enum OverviewEvent {
    ReloadRequested { include_assets: bool },
    OpenLogsRequested(LogsTab),
    OpenSettingsPaths,
}

pub struct OverviewPanel {
    options: GuiLaunchOptions,
    logs: Arc<RuntimeLogHub>,
    status: LoadStatus,
    server: ServerProcessState,
    config_override: Option<RuntimeConfig>,
    asset_index_busy: bool,
    server_watch_task: Option<Task<()>>,
    adb_task: Option<Task<()>>,
}

impl EventEmitter<OverviewEvent> for OverviewPanel {}

impl OverviewPanel {
    pub fn new(
        options: GuiLaunchOptions,
        logs: Arc<RuntimeLogHub>,
        _cx: &mut Context<Self>,
    ) -> Self {
        let initial_mode = options.initial_mode();
        Self {
            options,
            logs,
            status: LoadStatus::Loading { mode: initial_mode },
            server: ServerProcessState::default(),
            config_override: None,
            asset_index_busy: false,
            server_watch_task: None,
            adb_task: None,
        }
    }

    pub fn set_status(&mut self, status: &LoadStatus, cx: &mut Context<Self>) {
        match status {
            LoadStatus::Loading { mode } => {
                self.status = LoadStatus::Loading { mode: *mode };
            }
            LoadStatus::Loaded(snapshot) => {
                self.asset_index_busy = false;
                self.config_override = None;
                self.server.bind_address = snapshot.config.server_address.clone();
                let _ = self
                    .server
                    .attach_existing_if_running(&snapshot.paths.workspace_root, &self.logs);
                self.status = LoadStatus::Loaded(snapshot.clone());
            }
            LoadStatus::Failed { mode, message } => {
                self.asset_index_busy = false;
                self.status = LoadStatus::Failed {
                    mode: *mode,
                    message: message.clone(),
                };
            }
        }
        cx.notify();
    }

    /// Applies a freshly saved config so an immediate start or restart uses the new bind address
    /// instead of waiting for the asynchronous workspace snapshot reload.
    pub(crate) fn apply_config_change(&mut self, cfg: &RuntimeConfig) {
        self.server.bind_address = cfg.server_address.clone();
        self.config_override = Some(cfg.clone());
    }

    pub(crate) fn start_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let override_cfg = self.config_override.as_ref();
        let (mode, region_mode, addr, run_mode, adb_cfg) = match &self.status {
            LoadStatus::Loaded(snap) => (
                snap.paths.requested_mode,
                snap.region_init_mode,
                override_cfg
                    .map(|c| c.server_address.clone())
                    .unwrap_or_else(|| snap.config.server_address.clone()),
                ServerRunMode::parse_lossy(
                    override_cfg
                        .map(|c| c.server_run_mode.as_str())
                        .unwrap_or(&snap.config.server_run_mode),
                ),
                Some(
                    override_cfg
                        .map(|c| c.adb.clone())
                        .unwrap_or_else(|| snap.config.adb.clone()),
                ),
            ),
            _ => (
                self.options.initial_mode(),
                self.options.initial_region_mode(),
                override_cfg
                    .map(|c| c.server_address.clone())
                    .unwrap_or_else(|| self.server.bind_address.clone()),
                override_cfg
                    .map(|c| ServerRunMode::parse_lossy(&c.server_run_mode))
                    .unwrap_or(ServerRunMode::Auto),
                override_cfg.map(|c| c.adb.clone()),
            ),
        };

        match self.server.start(
            self.options.workspace_root(),
            self.options.reference_root(),
            mode,
            region_mode,
            &addr,
            run_mode,
            &self.logs,
        ) {
            Ok((pid, resolved)) => {
                window.push_notification(
                    Notification::info(format!(
                        "Starting {} idolfestive (PID {}) on {}. Check Runtime Logs -> Server for live boot progress.",
                        resolved.label(),
                        pid,
                        addr
                    ))
                    .title("Server starting"),
                    cx,
                );
                self.start_server_watcher(addr, adb_cfg, window, cx);
            }
            Err(err) => {
                let msg = format!("Could not start server: {}", err);
                self.server.last_error = Some(msg.clone());
                self.server.lifecycle = ServerLifecycle::Failed {
                    summary: msg.clone(),
                };
                self.logs.error(LogSource::Gui, msg.clone());
                window.push_notification(Notification::error(msg).title("Server start failed"), cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn restart_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.server_watch_task = None;
        let _ = self.server.stop(Some(&self.logs));
        self.start_server(window, cx);
    }

    fn toggle_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.server.is_active(&self.logs) {
            self.server_watch_task = None;
            let _ = self.server.stop(Some(&self.logs));
            window.push_notification(Notification::info("Server stopped"), cx);
            cx.notify();
            return;
        }
        self.start_server(window, cx);
    }

    fn start_server_watcher(
        &mut self,
        bind_addr: String,
        adb_cfg: Option<AdbConfig>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut adb_pending = adb_cfg;
        self.server_watch_task = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                let state = match this.update(cx, |panel, cx| {
                    let st = panel.server.poll_exit(&panel.logs);
                    cx.notify();
                    st
                }) {
                    Ok(st) => st,
                    Err(_) => break,
                };

                match state {
                    ServerLifecycle::Starting { .. } => {
                        let addr_probe = bind_addr.clone();
                        let ready = cx
                            .background_spawn(async move { probe_tcp_listening(&addr_probe) })
                            .await;
                        if ready {
                            let adb_to_run = adb_pending.take();
                            let _ = this.update_in(cx, |panel, window, cx| {
                                if let Some((pid, addr, run_mode)) =
                                    panel.server.mark_listening(&panel.logs)
                                {
                                    window.push_notification(
                                        Notification::success(format!(
                                            "{} server listening on {} (PID {})",
                                            run_mode.label(),
                                            addr,
                                            pid
                                        ))
                                        .title("Server ready"),
                                        cx,
                                    );
                                    if let Some(cfg) = adb_to_run
                                        && cfg.auto_reverse_on_start
                                    {
                                        panel.run_auto_reverse_async(cfg, window, cx);
                                    }
                                    cx.notify();
                                }
                            });
                        }
                        cx.background_executor()
                            .timer(Duration::from_millis(250))
                            .await;
                    }
                    ServerLifecycle::Listening { .. } => {
                        cx.background_executor()
                            .timer(Duration::from_millis(1000))
                            .await;
                    }
                    ServerLifecycle::Failed { summary } => {
                        let _ = this.update_in(cx, |_, window, cx| {
                            window.push_notification(
                                Notification::error(summary).title("Server exited unexpectedly"),
                                cx,
                            );
                            cx.notify();
                        });
                        break;
                    }
                    ServerLifecycle::Stopped => break,
                }
            }
        }));
    }

    fn run_auto_reverse_async(
        &mut self,
        adb: AdbConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let logs = self.logs.clone();
        logs.info(
            LogSource::Adb,
            format!(
                "Running auto-reverse tcp:{} -> tcp:{} (pinned='{}', excluded={:?})",
                adb.device_port, adb.host_port, adb.preferred_serial, adb.excluded_serials
            ),
        );
        self.adb_task = Some(cx.spawn_in(window, async move |_, cx| {
            let dev_port = adb.device_port;
            let host_port = adb.host_port;
            let res = cx
                .background_spawn(async move { auto_reverse_with_config(&adb) })
                .await;
            let _ = cx.update(|window, cx| match res {
                Ok(serial) => {
                    let msg = format!(
                        "ADB reverse active on {}: phone tcp:{} -> host tcp:{}",
                        serial, dev_port, host_port
                    );
                    logs.info(LogSource::Adb, msg.clone());
                    window.push_notification(
                        Notification::info(msg).title("ADB auto-reverse"),
                        cx,
                    );
                }
                Err(err) => {
                    let msg = format!("Auto-reverse skipped: {}", err);
                    logs.warn(LogSource::Adb, msg.clone());
                    window.push_notification(
                        Notification::warning(msg).title("ADB auto-reverse"),
                        cx,
                    );
                }
            });
        }));
    }

    fn enable_offline_local_cdn(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let LoadStatus::Loaded(snap) = &self.status else {
            return;
        };
        let mut next_cfg = snap.config.clone();
        next_cfg.cdn_server = "idolfestive".to_string();
        next_cfg.cdn_partial_file_capability = "mapped_file".to_string();
        next_cfg.adb.auto_reverse_on_start = true;
        let save_path = snap.paths.workspace_root.join("config.json");
        match next_cfg.save(&save_path) {
            Ok(()) => {
                window.push_notification(
                    Notification::success(
                        "Saved cdn_server='idolfestive', mapped_file, and ADB auto-reverse to config.json. Restart idolfestive to serve assets offline over USB.",
                    )
                    .title("Offline USB CDN enabled"),
                    cx,
                );
                cx.emit(OverviewEvent::ReloadRequested {
                    include_assets: snap.catalog.assets_indexed,
                });
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Failed to update config.json"),
                    cx,
                );
            }
        }
    }

    fn render_metric_tile(
        id: &'static str,
        label: &'static str,
        value: impl Into<SharedString>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        v_flex()
            .id(id)
            .flex_1()
            .min_w(gpui_kit::px(200.))
            .overflow_hidden()
            .p_3()
            .gap_1()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().group_box)
            .child(
                div()
                    .min_w_0()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .truncate()
                    .child(label),
            )
            .child(
                div()
                    .min_w_0()
                    .w_full()
                    .text_base()
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .truncate()
                    .child(value.into()),
            )
    }

    fn render_loaded(
        &mut self,
        snap: Arc<RuntimeSnapshot>,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lifecycle = self.server.poll_exit(&self.logs);
        let active = matches!(
            lifecycle,
            ServerLifecycle::Starting { .. } | ServerLifecycle::Listening { .. }
        );
        let starting_elapsed = self.server.elapsed_start_secs();
        let live_mem = MemorySnapshot::current().or(snap.memory);
        let mem_label = live_mem
            .map(|m| format!("{:.1} MiB (peak {:.1})", m.rss_mib(), m.hwm_mib()))
            .unwrap_or_else(|| "Unavailable".into());

        let gl_version = snap
            .region_reports
            .get("gl")
            .map(|r| r.master_version.as_str())
            .unwrap_or("Absent");
        let jp_version = snap
            .region_reports
            .get("jp")
            .map(|r| r.master_version.as_str())
            .unwrap_or("Absent");

        let server_status_tag = match &lifecycle {
            ServerLifecycle::Listening { pid, run_mode, .. } => {
                Pill::success().child(format!("{} (PID {})", run_mode.label(), pid))
            }
            ServerLifecycle::Starting { pid, run_mode, .. } => {
                Pill::warning().child(format!("Starting {} (PID {})...", run_mode.label(), pid))
            }
            ServerLifecycle::Failed { .. } => Pill::danger().child("Start failed"),
            ServerLifecycle::Stopped => Pill::secondary().child("Stopped"),
        };

        let server_action_btn = if active {
            Button::new("server-stop")
                .danger()
                .icon(IconName::Square)
                .label("Stop server")
                .on_click(cx.listener(|this, _, window, cx| this.toggle_server(window, cx)))
        } else {
            Button::new("server-start")
                .primary()
                .icon(IconName::Play)
                .label("Start server")
                .on_click(cx.listener(|this, _, window, cx| this.toggle_server(window, cx)))
        };

        let restart_btn = Button::new("server-restart")
            .outline()
            .icon(IconName::RotateCcw)
            .label("Restart")
            .on_click(cx.listener(|this, _, window, cx| this.restart_server(window, cx)));

        let index_assets_btn = Button::new("index-assets")
            .outline()
            .icon(IconName::Database)
            .label(if snap.catalog.assets_indexed {
                "Re-index asset DBs"
            } else {
                "Index 6x asset DBs"
            })
            .disabled(self.asset_index_busy)
            .on_click(cx.listener(|this, _, _, cx| {
                this.asset_index_busy = true;
                cx.notify();
                cx.emit(OverviewEvent::ReloadRequested {
                    include_assets: true,
                });
            }));

        let mut phase_list = DescriptionList::horizontal().columns(1).bordered(true);
        for p in &snap.startup_phases {
            let rss_text = p
                .rss_after_kib
                .map(|k| format!("{:.1} MiB", k as f64 / 1024.0))
                .unwrap_or_else(|| "n/a".into());
            phase_list = phase_list.item(
                p.name.clone(),
                format!("{:.2} ms  |  {}  |  {}", p.elapsed_ms, rss_text, p.detail),
                1,
            );
        }

        let detected_env = RuntimeEnvironment::detect();
        let configured_run_mode = ServerRunMode::parse_lossy(&snap.config.server_run_mode);
        let resolved_run_mode = configured_run_mode.resolve_for_env(detected_env);

        let summary_list = DescriptionList::horizontal()
            .columns(if compact { 1 } else { 2 })
            .bordered(true)
            .child(DescriptionItem::new("Effective data mode").value(snap.paths.effective_mode.clone()))
            .child(DescriptionItem::new("Execution mode").value(format!(
                "{} -> {} ({})",
                configured_run_mode.as_str(),
                resolved_run_mode.label(),
                detected_env.label()
            )))
            .child(DescriptionItem::new("Region backend layer").value(format!(
                "{} ({} locales)",
                snap.region_init_mode,
                snap.locales.locales.len()
            )))
            .child(DescriptionItem::new("Listen address").value(snap.config.server_address.clone()))
            .child(DescriptionItem::new("GL master version").value(gl_version.to_string()))
            .child(DescriptionItem::new("JP master version").value(jp_version.to_string()))
            .child(DescriptionItem::new("Resource policy").value(snap.config.resource_config_type.clone()))
            .child(DescriptionItem::new("Timezone").value(snap.config.timezone.clone()))
            .child(
                DescriptionItem::new("Static root")
                    .value(snap.paths.static_dir.canonical_path.display().to_string())
                    .span(if compact { 1 } else { 2 }),
            );

        let readiness = &snap.offline_readiness;
        let readiness_tag = if readiness.fully_independent {
            Pill::success().small().child("Fully independent")
        } else {
            Pill::warning().small().child("Needs offline setup")
        };

        let mut readiness_rows = v_flex().min_w_0().gap_1();
        for item in &readiness.checks {
            let badge = if item.passed {
                Pill::success().small().child("PASS")
            } else {
                Pill::warning().small().child("CHECK")
            };
            readiness_rows = readiness_rows.child(
                h_flex()
                    .id(ElementId::Name(SharedString::from(format!(
                        "offline-check-{}",
                        item.key
                    ))))
                    .min_w_0()
                    .p_2()
                    .gap_3()
                    .items_start()
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(div().w_16().flex_shrink_0().child(badge))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(div().min_w_0().text_sm().font_medium().child(item.label.clone()))
                            .child(
                                div()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(item.detail.clone()),
                            ),
                    ),
            );
        }

        let offline_box = GroupBox::new()
            .id("overview-offline-group")
            .title("Offline & USB independence check")
            .child(
                v_flex()
                    .min_w_0()
                    .gap_3()
                    .child(
                        h_flex()
                            .min_w_0()
                            .flex_wrap()
                            .justify_between()
                            .items_center()
                            .gap_3()
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .flex_wrap()
                                    .gap_2()
                                    .items_center()
                                    .child(div().flex_shrink_0().child(readiness_tag))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(format!(
                                                "{} local CDN entries indexed ({} tar, {} dirs)",
                                                readiness.indexed_assets,
                                                readiness.tar_archive_count,
                                                readiness.unpacked_root_count
                                            )),
                                    ),
                            )
                            .when(!readiness.fully_independent, |el| {
                                el.child(
                                    div().flex_shrink_0().child(
                                        Button::new("enable-offline-cdn-btn")
                                            .primary()
                                            .small()
                                            .icon(IconName::Check)
                                            .label("Enable Offline Local CDN")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.enable_offline_local_cdn(window, cx);
                                            })),
                                    ),
                                )
                            }),
                    )
                    .child(readiness_rows),
            );

        let header_controls: AnyElement = if compact {
            let entity_srv = cx.entity().downgrade();
            let entity_idx = cx.entity().downgrade();
            let entity_logs = cx.entity().downgrade();
            let srv_label = if active { "Stop server" } else { "Start server" };
            let srv_icon = if active {
                IconName::Square
            } else {
                IconName::Play
            };
            let idx_label = if snap.catalog.assets_indexed {
                "Re-index asset DBs"
            } else {
                "Index asset DBs"
            };
            let idx_disabled = self.asset_index_busy;
            let entity_restart = cx.entity().downgrade();
            h_flex()
                .gap_2()
                .flex_shrink_0()
                .child(server_status_tag)
                .child(
                    Button::new("overview-actions-dropdown")
                        .outline()
                        .small()
                        .icon(IconName::Ellipsis)
                        .label("Actions")
                        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                            let entity_srv = entity_srv.clone();
                            let entity_restart = entity_restart.clone();
                            let entity_idx = entity_idx.clone();
                            let entity_logs = entity_logs.clone();
                            menu.item(
                                PopupMenuItem::new(srv_label)
                                    .icon(Icon::new(srv_icon))
                                    .on_click(move |_, window, cx| {
                                        let _ = entity_srv.update(cx, |panel, cx| {
                                            panel.toggle_server(window, cx);
                                        });
                                    }),
                            )
                            .when(active, |m| {
                                m.item(
                                    PopupMenuItem::new("Restart server")
                                        .icon(Icon::new(IconName::RotateCcw))
                                        .on_click(move |_, window, cx| {
                                            let _ = entity_restart.update(cx, |panel, cx| {
                                                panel.restart_server(window, cx);
                                            });
                                        }),
                                )
                            })
                            .item(
                                PopupMenuItem::new("Open Server Logs")
                                    .icon(Icon::new(IconName::Activity))
                                    .on_click(move |_, _, cx| {
                                        let _ = entity_logs.update(cx, |_, cx| {
                                            cx.emit(OverviewEvent::OpenLogsRequested(
                                                LogsTab::Server,
                                            ));
                                        });
                                    }),
                            )
                            .separator()
                            .item(
                                PopupMenuItem::new(idx_label)
                                    .icon(Icon::new(IconName::Database))
                                    .disabled(idx_disabled)
                                    .on_click(move |_, _, cx| {
                                        let _ = entity_idx.update(cx, |panel, cx| {
                                            panel.asset_index_busy = true;
                                            cx.notify();
                                            cx.emit(OverviewEvent::ReloadRequested {
                                                include_assets: true,
                                            });
                                        });
                                    }),
                            )
                        }),
                )
                .into_any_element()
        } else {
            h_flex()
                .gap_2()
                .flex_shrink_0()
                .child(server_status_tag)
                .child(index_assets_btn)
                .when(active, |el| el.child(restart_btn))
                .child(server_action_btn)
                .into_any_element()
        };

        let is_starting = matches!(lifecycle, ServerLifecycle::Starting { .. });
        let starting_banner_text = match &lifecycle {
            ServerLifecycle::Starting {
                pid,
                bind_address,
                run_mode,
            } => format!(
                "{} idolfestive (PID {}) is booting and loading masterdata/assets before binding {} ({:.1}s elapsed)...",
                run_mode.label(),
                pid,
                bind_address,
                starting_elapsed.unwrap_or(0.0)
            ),
            _ => String::new(),
        };

        v_flex()
            .id("overview-scroll")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .p_6()
            .gap_5()
            .child(
                h_flex()
                    .min_w_0()
                    .justify_between()
                    .items_start()
                    .gap_4()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(div().text_xl().font_semibold().child("Overview"))
                            .child(
                                div()
                                    .min_w_0()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("Real process telemetry, server lifecycle, and verified database load timings."),
                            ),
                    )
                    .child(header_controls),
            )
            .when(is_starting, |this| {
                let theme = cx.theme();
                this.child(
                    h_flex()
                        .min_w_0()
                        .flex_wrap()
                        .justify_between()
                        .items_center()
                        .gap_3()
                        .p_3()
                        .rounded(theme.radius)
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.group_box)
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap_2()
                                .child(Spinner::new().small())
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(theme.foreground)
                                        .child(starting_banner_text.clone()),
                                ),
                        )
                        .child(
                            div().flex_shrink_0().child(
                                Button::new("overview-starting-open-logs")
                                    .outline()
                                    .small()
                                    .icon(IconName::Activity)
                                    .label("Open Server Logs")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(OverviewEvent::OpenLogsRequested(LogsTab::Server));
                                    })),
                            ),
                        ),
                )
            })
            .when_some(self.server.last_error.clone(), |this, err| {
                this.child(
                    v_flex()
                        .min_w_0()
                        .gap_2()
                        .child(Alert::error("server-proc-error", err).title("Server process failed"))
                        .child(
                            h_flex().gap_2().child(
                                Button::new("overview-err-open-logs")
                                    .outline()
                                    .small()
                                    .icon(IconName::Activity)
                                    .label("Inspect Server Logs")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(OverviewEvent::OpenLogsRequested(LogsTab::Server));
                                    })),
                            ),
                        ),
                )
            })
            .child(
                h_flex()
                    .min_w_0()
                    .gap_3()
                    .flex_wrap()
                    .child(Self::render_metric_tile("metric-mem", "Process memory (VmRSS)", mem_label, cx))
                    .child(Self::render_metric_tile(
                        "metric-boot",
                        "Snapshot load time",
                        format!("{:.0} ms", snap.total_load_ms),
                        cx,
                    ))
                    .child(Self::render_metric_tile(
                        "metric-cards",
                        "Masterdata cards",
                        snap.catalog.cards.len().to_string(),
                        cx,
                    ))
                    .child(Self::render_metric_tile(
                        "metric-users",
                        "Registered accounts",
                        snap.users.len().to_string(),
                        cx,
                    )),
            )
            .child(offline_box)
            .child(
                GroupBox::new()
                    .id("overview-runtime-group")
                    .title("Active configuration and regions")
                    .child(summary_list),
            )
            .child(
                GroupBox::new()
                    .id("overview-phases-group")
                    .title("Measured startup phases")
                    .child(phase_list),
            )
            .into_any_element()
    }
}

impl Render for OverviewPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let compact = window.viewport_size().width < window.rem_size() * 68.0;
        match &self.status {
            LoadStatus::Loading { mode } => v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_3()
                .p_6()
                .child(Spinner::new().large())
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!(
                            "Loading real masterdata and verifying manifests ({} mode)...",
                            mode
                        )),
                )
                .into_any_element(),
            LoadStatus::Failed { mode, message } => v_flex()
                .size_full()
                .p_6()
                .gap_4()
                .child(div().text_xl().font_semibold().child("Overview"))
                .child(
                    Alert::warning(
                        "overview-load-error",
                        format!(
                            "Required server directories were not found in the current workspace. Server files can be stored anywhere on your system: open Settings -> Data Paths to point IdolFestive to your folders.\n\nResolver details: {}",
                            message
                        ),
                    )
                    .title(format!("Server data directories not configured ({} mode)", mode)),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            Button::new("overview-open-settings-paths")
                                .primary()
                                .icon(IconName::Settings)
                                .label("Configure Paths in Settings")
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.emit(OverviewEvent::OpenSettingsPaths);
                                })),
                        )
                        .child(
                            Button::new("overview-retry")
                                .outline()
                                .icon(IconName::RefreshCw)
                                .label("Retry load")
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.emit(OverviewEvent::ReloadRequested {
                                        include_assets: false,
                                    });
                                })),
                        ),
                )
                .into_any_element(),
            LoadStatus::Loaded(snap) => self.render_loaded(snap.clone(), compact, cx),
        }
    }
}
