mod push;

use crate::app_state::{LoadStatus, RuntimeSnapshot};
use crate::logs::{LogSource, RuntimeLogHub};
use crate::pill::Pill;
use idolfestive_core::{
    AdbConfig, AdbSnapshot, AdbTunnelDirection, ResolvedPaths, RuntimeConfig, adb_connect,
    adb_disconnect, adb_enable_tcpip, adb_install_apk, add_forward_rule, add_reverse_rule,
    clear_forward_rules, clear_reverse_rules, inspect_adb, remove_forward_rule,
    remove_reverse_rule,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _,
    alert::Alert,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    empty::{Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle},
    form::{Field, Form},
    h_flex,
    input::{Input, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    notification::Notification,
    radio::RadioGroup,
    scroll::ScrollableElement as _,
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use push::{
    PushProgress, PushSelection, collect_push_files, find_built_server_apk, find_local_cdn_tar,
    format_bytes_human, probe_import_receiver, push_items_over_port,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone)]
pub enum AdbPanelEvent {
    ConfigSaved(RuntimeConfig),
}

pub struct AdbPanel {
    logs: Arc<RuntimeLogHub>,
    config_path: Option<PathBuf>,
    resolved_paths: Option<Arc<ResolvedPaths>>,
    loaded_config: Option<RuntimeConfig>,
    snapshot: Option<AdbSnapshot>,
    selected_serial: Option<String>,
    pinned_serial: String,
    excluded_serials: Vec<String>,
    exclude_input: Entity<InputState>,
    direction_idx: usize,
    device_port_input: Entity<InputState>,
    host_port_input: Entity<InputState>,
    wireless_input: Entity<InputState>,
    auto_reverse_on_start: bool,
    busy: bool,
    last_error: Option<String>,
    worker_task: Option<Task<()>>,
    // Android Server APK installer & USB Workspace Push state
    push_pin_input: Entity<InputState>,
    push_port_input: Entity<InputState>,
    push_selection: PushSelection,
    push_progress: Arc<Mutex<PushProgress>>,
    push_cancel: Arc<AtomicBool>,
    push_busy: bool,
    push_status_banner: Option<(bool, String)>,
    push_worker_task: Option<Task<()>>,
    push_poll_task: Option<Task<()>>,
}

impl EventEmitter<AdbPanelEvent> for AdbPanel {}

impl AdbPanel {
    pub fn new(logs: Arc<RuntimeLogHub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let device_port_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("8080")
                .default_value("8080")
        });
        let host_port_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("8080")
                .default_value("8080")
        });
        let wireless_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("192.168.1.50:5555"));
        let exclude_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Device serial to exclude"));
        let push_pin_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("6-digit PIN from phone"));
        let push_port_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("18089")
                .default_value("18089")
        });

        let mut panel = Self {
            logs,
            config_path: None,
            resolved_paths: None,
            loaded_config: None,
            snapshot: None,
            selected_serial: None,
            pinned_serial: String::new(),
            excluded_serials: Vec::new(),
            exclude_input,
            direction_idx: 0,
            device_port_input,
            host_port_input,
            wireless_input,
            auto_reverse_on_start: false,
            busy: false,
            last_error: None,
            worker_task: None,
            push_pin_input,
            push_port_input,
            push_selection: PushSelection::default(),
            push_progress: Arc::new(Mutex::new(PushProgress::default())),
            push_cancel: Arc::new(AtomicBool::new(false)),
            push_busy: false,
            push_status_banner: None,
            push_worker_task: None,
            push_poll_task: None,
        };
        panel.refresh(window, cx);
        panel
    }

    pub fn set_status(&mut self, status: &LoadStatus, window: &mut Window, cx: &mut Context<Self>) {
        if let LoadStatus::Loaded(snap) = status {
            let snap: &RuntimeSnapshot = snap.as_ref();
            self.config_path = Some(snap.paths.workspace_root.join("config.json"));
            self.resolved_paths = Some(snap.paths.clone());
            self.loaded_config = Some(snap.config.clone());
            let adb_cfg = &snap.config.adb;
            self.auto_reverse_on_start = adb_cfg.auto_reverse_on_start;
            self.pinned_serial = adb_cfg.preferred_serial.trim().to_string();
            self.excluded_serials = adb_cfg.excluded_serials.clone();
            self.device_port_input.update(cx, |s, cx| {
                s.set_value(adb_cfg.device_port.to_string(), window, cx)
            });
            self.host_port_input.update(cx, |s, cx| {
                s.set_value(adb_cfg.host_port.to_string(), window, cx)
            });
            self.wireless_input.update(cx, |s, cx| {
                s.set_value(adb_cfg.wireless_target.clone(), window, cx)
            });
            if !self.pinned_serial.is_empty() && self.selected_serial.is_none() {
                self.selected_serial = Some(self.pinned_serial.clone());
            }
            cx.notify();
        }
    }

    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let preferred = self.selected_serial.clone();
        let logs = self.logs.clone();
        self.busy = true;
        self.last_error = None;
        self.worker_task = Some(cx.spawn_in(window, async move |this, cx| {
            let snap = cx
                .background_spawn(async move { inspect_adb(preferred.as_deref()) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                if !snap.adb_available {
                    logs.warn(LogSource::Adb, "adb binary not found in PATH");
                } else {
                    logs.info(
                        LogSource::Adb,
                        format!(
                            "Inspected ADB: {} device(s), {} reverse rule(s), {} forward rule(s)",
                            snap.devices.len(),
                            snap.reverse_rules.len(),
                            snap.forward_rules.len()
                        ),
                    );
                }
                if this.selected_serial.is_none()
                    || !snap
                        .devices
                        .iter()
                        .any(|d| Some(&d.serial) == this.selected_serial.as_ref())
                {
                    this.selected_serial = snap.active_serial.clone();
                }
                this.snapshot = Some(snap);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn parse_ports(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<(u16, u16)> {
        let dev_port: u16 = match self.device_port_input.read(cx).value().trim().parse() {
            Ok(p) if p > 0 => p,
            _ => {
                window.push_notification(
                    Notification::warning("Device port must be between 1 and 65535")
                        .title("Invalid port"),
                    cx,
                );
                return None;
            }
        };
        let host_port: u16 = match self.host_port_input.read(cx).value().trim().parse() {
            Ok(p) if p > 0 => p,
            _ => {
                window.push_notification(
                    Notification::warning("Host port must be between 1 and 65535")
                        .title("Invalid port"),
                    cx,
                );
                return None;
            }
        };
        Some((dev_port, host_port))
    }

    fn apply_tunnel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((dev_port, host_port)) = self.parse_ports(window, cx) else {
            return;
        };
        let serial = self.selected_serial.clone();
        let direction = if self.direction_idx == 1 {
            AdbTunnelDirection::Forward
        } else {
            AdbTunnelDirection::Reverse
        };
        self.busy = true;
        cx.notify();

        self.worker_task = Some(cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    match direction {
                        AdbTunnelDirection::Reverse => {
                            add_reverse_rule(serial.as_deref(), dev_port, host_port)
                        }
                        AdbTunnelDirection::Forward => {
                            add_forward_rule(serial.as_deref(), host_port, dev_port)
                        }
                    }
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match res {
                    Ok(()) => {
                        let msg = match direction {
                            AdbTunnelDirection::Reverse => format!(
                                "ADB reverse active: phone localhost:{} -> PC localhost:{}",
                                dev_port, host_port
                            ),
                            AdbTunnelDirection::Forward => format!(
                                "ADB forward active: PC localhost:{} -> phone localhost:{}",
                                host_port, dev_port
                            ),
                        };
                        this.logs.info(LogSource::Adb, msg.clone());
                        window.push_notification(Notification::success(msg).title("Tunnel active"), cx);
                        this.refresh(window, cx);
                    }
                    Err(err) => {
                        this.last_error = Some(err.to_string());
                        this.logs
                            .error(LogSource::Adb, format!("ADB tunnel failed: {}", err));
                        window.push_notification(
                            Notification::error(err.to_string()).title("ADB tunnel failed"),
                            cx,
                        );
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn remove_tunnel(
        &mut self,
        direction: AdbTunnelDirection,
        serial: String,
        spec: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        cx.notify();
        self.worker_task = Some(cx.spawn_in(window, async move |this, cx| {
            let spec_bg = spec.clone();
            let res = cx
                .background_spawn(async move {
                    match direction {
                        AdbTunnelDirection::Reverse => {
                            remove_reverse_rule(Some(&serial), &spec_bg)
                        }
                        AdbTunnelDirection::Forward => {
                            remove_forward_rule(Some(&serial), &spec_bg)
                        }
                    }
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match res {
                    Ok(()) => {
                        let msg = format!("Removed tunnel {}", spec);
                        this.logs.info(LogSource::Adb, msg.clone());
                        window.push_notification(Notification::info(msg), cx);
                        this.refresh(window, cx);
                    }
                    Err(err) => {
                        this.logs
                            .error(LogSource::Adb, format!("Remove tunnel failed: {}", err));
                        window.push_notification(
                            Notification::error(err.to_string()).title("Remove failed"),
                            cx,
                        );
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn clear_all_tunnels(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let serial = self.selected_serial.clone();
        self.busy = true;
        cx.notify();
        self.worker_task = Some(cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let _ = clear_reverse_rules(serial.as_deref());
                    let _ = clear_forward_rules(serial.as_deref());
                    Ok::<(), anyhow::Error>(())
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                if res.is_ok() {
                    window.push_notification(
                        Notification::info("Cleared all ADB reverse and forward tunnels"),
                        cx,
                    );
                }
                this.refresh(window, cx);
            });
        }));
    }

    fn connect_wireless(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.wireless_input.read(cx).value().trim().to_string();
        self.busy = true;
        cx.notify();
        self.worker_task = Some(cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_spawn(async move { adb_connect(&target) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match res {
                    Ok(msg) => {
                        this.logs
                            .info(LogSource::Adb, format!("ADB connect: {}", msg));
                        window.push_notification(Notification::success(msg).title("ADB connect"), cx);
                        this.refresh(window, cx);
                    }
                    Err(err) => {
                        this.logs
                            .error(LogSource::Adb, format!("ADB connect failed: {}", err));
                        window.push_notification(
                            Notification::error(err.to_string()).title("ADB connect failed"),
                            cx,
                        );
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn disconnect_wireless(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.wireless_input.read(cx).value().trim().to_string();
        self.busy = true;
        cx.notify();
        self.worker_task = Some(cx.spawn_in(window, async move |this, cx| {
            let arg = if target.is_empty() { None } else { Some(target) };
            let res = cx
                .background_spawn(async move { adb_disconnect(arg.as_deref()) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match res {
                    Ok(msg) => {
                        window.push_notification(Notification::info(msg).title("ADB disconnect"), cx);
                        this.refresh(window, cx);
                    }
                    Err(err) => {
                        window.push_notification(
                            Notification::error(err.to_string()).title("ADB disconnect failed"),
                            cx,
                        );
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn enable_tcpip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let serial = self.selected_serial.clone();
        self.busy = true;
        cx.notify();
        self.worker_task = Some(cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_spawn(async move { adb_enable_tcpip(serial.as_deref(), 5555) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match res {
                    Ok(msg) => {
                        window.push_notification(
                            Notification::success(msg).title("ADB TCP/IP 5555 enabled"),
                            cx,
                        );
                        this.refresh(window, cx);
                    }
                    Err(err) => {
                        window.push_notification(
                            Notification::error(err.to_string()).title("ADB tcpip failed"),
                            cx,
                        );
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn save_adb_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(path), Some(mut cfg)) = (self.config_path.clone(), self.loaded_config.clone())
        else {
            window.push_notification(
                Notification::warning("Wait for workspace config.json to finish loading"),
                cx,
            );
            return;
        };
        let Some((dev_port, host_port)) = self.parse_ports(window, cx) else {
            return;
        };
        let mut adb = AdbConfig {
            auto_reverse_on_start: self.auto_reverse_on_start,
            device_port: dev_port,
            host_port,
            preferred_serial: self.pinned_serial.trim().to_string(),
            wireless_target: self.wireless_input.read(cx).value().trim().to_string(),
            excluded_serials: self.excluded_serials.clone(),
        };
        adb.normalize_exclusions();
        self.excluded_serials = adb.excluded_serials.clone();
        cfg.adb = adb;
        match cfg.save(&path) {
            Ok(()) => {
                self.loaded_config = Some(cfg.clone());
                let msg = format!(
                    "Saved ADB policy (auto_reverse={}, pinned='{}', excluded={:?}) to {}",
                    cfg.adb.auto_reverse_on_start,
                    cfg.adb.preferred_serial,
                    cfg.adb.excluded_serials,
                    path.display()
                );
                self.logs.info(LogSource::Adb, msg);
                window.push_notification(
                    Notification::success(format!("Saved ADB config to {}", path.display()))
                        .title("ADB config saved"),
                    cx,
                );
                cx.emit(AdbPanelEvent::ConfigSaved(cfg));
                cx.notify();
            }
            Err(err) => {
                self.logs
                    .error(LogSource::Adb, format!("Failed saving ADB config: {}", err));
                window.push_notification(
                    Notification::error(err.to_string()).title("Failed to save config.json"),
                    cx,
                );
            }
        }
    }

    fn pin_serial(&mut self, serial: String, window: &mut Window, cx: &mut Context<Self>) {
        let clean = serial.trim().to_string();
        if !clean.is_empty() {
            self.excluded_serials.retain(|s| s.trim() != clean);
        }
        self.pinned_serial = clean;
        self.save_adb_config(window, cx);
    }

    fn unpin_serial(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pinned_serial.clear();
        self.save_adb_config(window, cx);
    }

    fn exclude_serial(&mut self, serial: String, window: &mut Window, cx: &mut Context<Self>) {
        let clean = serial.trim().to_string();
        if clean.is_empty() {
            window.push_notification(
                Notification::warning("Enter a device serial to exclude"),
                cx,
            );
            return;
        }
        if self.pinned_serial.trim() == clean {
            self.pinned_serial.clear();
        }
        if !self.excluded_serials.iter().any(|s| s.trim() == clean) {
            self.excluded_serials.push(clean);
        }
        self.save_adb_config(window, cx);
    }

    fn remove_excluded_serial(&mut self, serial: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.excluded_serials.retain(|s| s.trim() != serial.trim());
        self.save_adb_config(window, cx);
    }

    fn clear_saved_wireless(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.wireless_input
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));
        self.save_adb_config(window, cx);
    }

    fn parse_push_port(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<u16> {
        match self.push_port_input.read(cx).value().trim().parse::<u16>() {
            Ok(p) if p > 0 => Some(p),
            _ => {
                window.push_notification(
                    Notification::warning("Import Receiver port must be between 1 and 65535")
                        .title("Invalid import port"),
                    cx,
                );
                None
            }
        }
    }

    fn install_server_apk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(paths) = self.resolved_paths.as_ref() else {
            window.push_notification(
                Notification::warning("Workspace is still loading").title("Not ready"),
                cx,
            );
            return;
        };
        let Some(apk_path) = find_built_server_apk(&paths.workspace_root) else {
            window.push_notification(
                Notification::warning(
                    "No built Server APK found in dist/android/. Run `python3 scripts/idolfestive_build.py android-server-apk` first.",
                )
                .title("Server APK not found"),
                cx,
            );
            return;
        };

        let serial = self.selected_serial.clone();
        self.busy = true;
        self.push_status_banner = None;
        cx.notify();

        self.worker_task = Some(cx.spawn_in(window, async move |this, cx| {
            let apk_bg = apk_path.clone();
            let res = cx
                .background_spawn(async move { adb_install_apk(serial.as_deref(), &apk_bg) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match res {
                    Ok(out) => {
                        let msg = format!(
                            "Installed {} via ADB ({})",
                            apk_path
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("idolfestive-server.apk"),
                            if out.is_empty() { "Success" } else { out.as_str() }
                        );
                        this.push_status_banner = Some((false, msg.clone()));
                        this.logs.info(LogSource::Adb, msg.clone());
                        window.push_notification(
                            Notification::success(msg).title("Android Server APK installed"),
                            cx,
                        );
                        cx.notify();
                    }
                    Err(err) => {
                        let msg = format!("ADB install failed: {}", err);
                        this.push_status_banner = Some((true, msg.clone()));
                        this.logs.error(LogSource::Adb, msg.clone());
                        window.push_notification(
                            Notification::error(msg).title("ADB install failed"),
                            cx,
                        );
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn probe_phone_receiver(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(port) = self.parse_push_port(window, cx) else {
            return;
        };
        let serial = self.selected_serial.clone();
        self.push_busy = true;
        self.push_status_banner = None;
        cx.notify();

        self.push_worker_task = Some(cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    add_forward_rule(serial.as_deref(), port, port)?;
                    probe_import_receiver(port)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.push_busy = false;
                match res {
                    Ok(_) => {
                        let msg = format!(
                            "ADB forward tcp:{0} -> tcp:{0} active and IdolFestive Import Receiver responded OK.",
                            port
                        );
                        this.push_status_banner = Some((false, msg.clone()));
                        this.logs.info(LogSource::Adb, msg.clone());
                        window.push_notification(
                            Notification::success(msg).title("Phone receiver ready"),
                            cx,
                        );
                        this.refresh(window, cx);
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        this.push_status_banner = Some((true, msg.clone()));
                        this.logs
                            .error(LogSource::Adb, format!("Receiver probe failed: {}", msg));
                        window.push_notification(
                            Notification::error(msg).title("Receiver not reachable"),
                            cx,
                        );
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn start_workspace_push(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(paths) = self.resolved_paths.clone() else {
            window.push_notification(
                Notification::warning("Workspace is still loading").title("Not ready"),
                cx,
            );
            return;
        };
        let Some(port) = self.parse_push_port(window, cx) else {
            return;
        };
        let pin = self.push_pin_input.read(cx).value().trim().to_string();
        if pin.len() != 6 || !pin.bytes().all(|b| b.is_ascii_digit()) {
            window.push_notification(
                Notification::warning(
                    "Enter the 6-digit pairing PIN displayed in the Android Server APK Import Receiver",
                )
                .title("Invalid pairing PIN"),
                cx,
            );
            return;
        }

        let items = match collect_push_files(
            &paths,
            self.loaded_config.as_ref(),
            &self.push_selection,
        ) {
            Ok(list) if !list.is_empty() => list,
            Ok(_) => {
                window.push_notification(
                    Notification::warning("No local files found for the selected categories")
                        .title("Nothing to push"),
                    cx,
                );
                return;
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Failed scanning workspace"),
                    cx,
                );
                return;
            }
        };

        let serial = self.selected_serial.clone();
        self.push_cancel.store(false, Ordering::Relaxed);
        self.push_busy = true;
        self.push_status_banner = None;
        let progress = self.push_progress.clone();
        let cancel = self.push_cancel.clone();

        // Poll shared progress state smoothly every 150ms while streaming.
        self.push_poll_task = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                let keep_going = this
                    .update(cx, |panel, cx| {
                        cx.notify();
                        panel.push_busy
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        }));

        self.logs.info(
            LogSource::Adb,
            format!(
                "Starting USB workspace push: {} file(s), {} total -> 127.0.0.1:{}",
                items.len(),
                format_bytes_human(items.iter().map(|i| i.size_bytes).sum()),
                port
            ),
        );

        self.push_worker_task = Some(cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    add_forward_rule(serial.as_deref(), port, port)?;
                    push_items_over_port(port, &pin, &items, progress, cancel)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.push_busy = false;
                this.push_poll_task = None;
                match res {
                    Ok(report) => {
                        let speed = if report.elapsed_secs > 0.05 {
                            format!(
                                " ({:.1} MiB/s)",
                                (report.bytes_pushed as f64 / (1024.0 * 1024.0))
                                    / report.elapsed_secs
                            )
                        } else {
                            String::new()
                        };
                        let msg = if report.cancelled {
                            format!(
                                "Transfer cancelled after {} file(s) ({}).",
                                report.files_pushed,
                                format_bytes_human(report.bytes_pushed)
                            )
                        } else {
                            format!(
                                "Pushed {} file(s) ({}) to phone internal storage in {:.1}s{}.",
                                report.files_pushed,
                                format_bytes_human(report.bytes_pushed),
                                report.elapsed_secs,
                                speed
                            )
                        };
                        this.push_status_banner = Some((report.cancelled, msg.clone()));
                        this.logs.info(LogSource::Adb, msg.clone());
                        if report.cancelled {
                            window.push_notification(
                                Notification::warning(msg).title("USB push cancelled"),
                                cx,
                            );
                        } else {
                            window.push_notification(
                                Notification::success(msg).title("Workspace pushed to Android"),
                                cx,
                            );
                        }
                        this.refresh(window, cx);
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        this.push_status_banner = Some((true, msg.clone()));
                        this.logs
                            .error(LogSource::Adb, format!("USB workspace push failed: {}", msg));
                        window.push_notification(
                            Notification::error(msg).title("USB workspace push failed"),
                            cx,
                        );
                        cx.notify();
                    }
                }
            });
        }));
        cx.notify();
    }

    fn cancel_workspace_push(&mut self, cx: &mut Context<Self>) {
        self.push_cancel.store(true, Ordering::Relaxed);
        cx.notify();
    }

    fn render_android_server_push_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let workspace_root = self
            .resolved_paths
            .as_ref()
            .map(|p| p.workspace_root.clone());
        let built_apk = workspace_root
            .as_deref()
            .and_then(find_built_server_apk);
        let built_apk_size = built_apk
            .as_ref()
            .and_then(|p| std::fs::metadata(p).ok())
            .map(|m| m.len());
        let local_tar = workspace_root
            .as_deref()
            .and_then(|root| find_local_cdn_tar(root, self.loaded_config.as_ref()));
        let local_tar_label = match &local_tar {
            Some(p) => {
                let name = p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("sifas-*.tar");
                let sz = std::fs::metadata(p)
                    .map(|m| format_bytes_human(m.len()))
                    .unwrap_or_else(|_| "unknown size".to_string());
                format!("Offline CDN .tar archive ({}, {})", name, sz)
            }
            None => "Offline CDN .tar archive (none found in workspace)".to_string(),
        };
        let has_jp = self
            .resolved_paths
            .as_ref()
            .and_then(|p| p.jp_db_dir.as_ref())
            .is_some();

        let progress_snap = self.push_progress.lock().map(|p| p.clone()).unwrap_or_default();

        v_flex()
            .min_w_0()
            .p_4()
            .gap_3()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .child(
                h_flex()
                    .min_w_0()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .font_semibold()
                            .text_color(theme.foreground)
                            .child("Push Workspace to Android Phone (USB / ADB)"),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_1p5()
                            .when(self.push_busy, |el| {
                                el.child(Pill::info().small().child("Streaming"))
                            })
                            .child(if built_apk.is_some() {
                                Pill::success().small().child("Server APK ready")
                            } else {
                                Pill::secondary().small().child("Server APK not built")
                            }),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Streams files directly into /data/data/io.idolfestive.server/files/ over adb forward (zero FUSE / SD card overhead, constant 256 KiB RAM even for 20+ GB archives)."),
            )
            // 1-tap Server APK Installer row
            .child(
                h_flex()
                    .min_w_0()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .p_2p5()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.group_box)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(theme.foreground)
                                    .child("Android Server APK (io.idolfestive.server)"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_family(theme.mono_font_family.clone())
                                    .text_color(theme.muted_foreground)
                                    .child(match (&built_apk, built_apk_size) {
                                        (Some(p), Some(sz)) => format!(
                                            "{} ({})",
                                            p.file_name()
                                                .and_then(|n| n.to_str())
                                                .unwrap_or("idolfestive-server.apk"),
                                            format_bytes_human(sz)
                                        ),
                                        (Some(p), None) => p.display().to_string(),
                                        (None, _) => "Build via: python3 scripts/idolfestive_build.py android-server-apk".to_string(),
                                    }),
                            ),
                    )
                    .child(
                        Button::new("adb-install-server-apk-btn")
                            .outline()
                            .small()
                            .icon(IconName::Smartphone)
                            .label("Install Server APK via ADB")
                            .disabled(self.busy || self.push_busy || built_apk.is_none())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.install_server_apk(window, cx);
                            })),
                    ),
            )
            // PIN + Port row
            .child(
                h_flex()
                    .min_w_0()
                    .flex_wrap()
                    .gap_3()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(180.))
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(theme.muted_foreground)
                                    .child("Phone 6-digit pairing PIN"),
                            )
                            .child(Input::new(&self.push_pin_input).small()),
                    )
                    .child(
                        v_flex()
                            .w(px(140.))
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(theme.muted_foreground)
                                    .child("Import port"),
                            )
                            .child(Input::new(&self.push_port_input).small()),
                    ),
            )
            // Category checkboxes
            .child(
                v_flex()
                    .gap_1p5()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(theme.muted_foreground)
                            .child("Workspace items to stream to phone"),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_3()
                            .child(
                                Checkbox::new("adb-push-gl-chk")
                                    .checked(self.push_selection.gl_masterdata)
                                    .label("GL masterdata (assets/db/gl)")
                                    .disabled(self.push_busy)
                                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                        this.push_selection.gl_masterdata = *checked;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Checkbox::new("adb-push-static-chk")
                                    .checked(self.push_selection.static_dbs)
                                    .label("Static DBs (static/)")
                                    .disabled(self.push_busy)
                                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                        this.push_selection.static_dbs = *checked;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Checkbox::new("adb-push-init-chk")
                                    .checked(self.push_selection.server_init_jsons)
                                    .label("Server init JSONs")
                                    .disabled(self.push_busy)
                                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                        this.push_selection.server_init_jsons = *checked;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Checkbox::new("adb-push-keys-chk")
                                    .checked(self.push_selection.rsa_keys)
                                    .label("RSA keys (private/public PEM)")
                                    .disabled(self.push_busy)
                                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                        this.push_selection.rsa_keys = *checked;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Checkbox::new("adb-push-stages-chk")
                                    .checked(self.push_selection.stages)
                                    .label("Stages (assets/stages)")
                                    .disabled(self.push_busy)
                                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                        this.push_selection.stages = *checked;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Checkbox::new("adb-push-jp-chk")
                                    .checked(self.push_selection.jp_masterdata && has_jp)
                                    .label(if has_jp {
                                        "JP masterdata (assets/db/jp)"
                                    } else {
                                        "JP masterdata (not present)"
                                    })
                                    .disabled(self.push_busy || !has_jp)
                                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                        this.push_selection.jp_masterdata = *checked;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Checkbox::new("adb-push-userdata-chk")
                                    .checked(self.push_selection.userdata_db)
                                    .label("User accounts DB (userdata.db)")
                                    .disabled(self.push_busy)
                                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                        this.push_selection.userdata_db = *checked;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Checkbox::new("adb-push-tar-chk")
                                    .checked(self.push_selection.offline_cdn_tar && local_tar.is_some())
                                    .label(local_tar_label)
                                    .disabled(self.push_busy || local_tar.is_none())
                                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                        this.push_selection.offline_cdn_tar = *checked;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            // Live progress bar while streaming
            .when(self.push_busy && progress_snap.active, |el| {
                let frac = progress_snap.fraction();
                let speed = progress_snap.speed_mib_per_sec();
                el.child(
                    v_flex()
                        .gap_1p5()
                        .p_3()
                        .rounded(theme.radius)
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.group_box)
                        .child(
                            h_flex()
                                .justify_between()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_semibold()
                                        .text_color(theme.foreground)
                                        .child(progress_snap.phase.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(theme.mono_font_family.clone())
                                        .text_color(theme.muted_foreground)
                                        .child(format!(
                                            "{} / {} ({:.1} MiB/s)",
                                            format_bytes_human(progress_snap.bytes_sent),
                                            format_bytes_human(progress_snap.bytes_total),
                                            speed
                                        )),
                                ),
                        )
                        .when(!progress_snap.current_file.is_empty(), |box_el| {
                            box_el.child(
                                div()
                                    .text_xs()
                                    .font_family(theme.mono_font_family.clone())
                                    .text_color(theme.muted_foreground)
                                    .truncate()
                                    .child(progress_snap.current_file.clone()),
                            )
                        })
                        .child(
                            div()
                                .w_full()
                                .h_2()
                                .rounded_full()
                                .bg(theme.muted)
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .rounded_full()
                                        .bg(theme.primary)
                                        .w(relative(frac)),
                                ),
                        ),
                )
            })
            // Result banner
            .when_some(self.push_status_banner.as_ref(), |el, (is_err, msg)| {
                let alert = if *is_err {
                    Alert::error("adb-push-result", msg.clone()).title("USB push notice")
                } else {
                    Alert::success("adb-push-result", msg.clone()).title("USB push ready")
                };
                el.child(alert)
            })
            // Action buttons
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("adb-push-start-btn")
                            .primary()
                            .small()
                            .icon(IconName::Usb)
                            .label("Push workspace over USB")
                            .disabled(self.busy || self.push_busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.start_workspace_push(window, cx);
                            })),
                    )
                    .child(
                        Button::new("adb-push-probe-btn")
                            .outline()
                            .small()
                            .icon(IconName::ShieldCheck)
                            .label("Forward & probe receiver")
                            .disabled(self.busy || self.push_busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.probe_phone_receiver(window, cx);
                            })),
                    )
                    .when(self.push_busy, |el| {
                        el.child(
                            Button::new("adb-push-cancel-btn")
                                .danger()
                                .small()
                                .icon(IconName::Ban)
                                .label("Cancel transfer")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.cancel_workspace_push(cx);
                                })),
                        )
                    }),
            )
            .into_any_element()
    }
}

impl Render for AdbPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let push_card = self.render_android_server_push_card(cx);
        let theme = cx.theme();
        let compact = window.viewport_size().width < window.rem_size() * 68.0;
        let form_cols: usize = if compact { 1 } else { 2 };
        let snap = self.snapshot.clone();
        let selected_serial = self.selected_serial.clone();

        let header_actions: AnyElement = if compact {
            let entity = cx.entity().downgrade();
            let busy = self.busy;
            Button::new("adb-actions-dropdown")
                .outline()
                .small()
                .icon(IconName::Ellipsis)
                .label("Actions")
                .disabled(busy)
                .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                    let e1 = entity.clone();
                    let e2 = entity.clone();
                    let e3 = entity.clone();
                    menu.item(
                        PopupMenuItem::new("Refresh devices & rules")
                            .icon(Icon::new(IconName::RefreshCw))
                            .on_click(move |_, window, cx| {
                                let _ = e1.update(cx, |p, cx| p.refresh(window, cx));
                            }),
                    )
                    .item(
                        PopupMenuItem::new("Save ADB config")
                            .icon(Icon::new(IconName::Check))
                            .on_click(move |_, window, cx| {
                                let _ = e2.update(cx, |p, cx| p.save_adb_config(window, cx));
                            }),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new("Clear all tunnels")
                            .icon(Icon::new(IconName::Unlink))
                            .on_click(move |_, window, cx| {
                                let _ = e3.update(cx, |p, cx| p.clear_all_tunnels(window, cx));
                            }),
                    )
                })
                .into_any_element()
        } else {
            h_flex()
                .gap_2()
                .flex_shrink_0()
                .child(
                    Button::new("adb-refresh-btn")
                        .outline()
                        .small()
                        .icon(IconName::RefreshCw)
                        .label("Refresh")
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.refresh(window, cx);
                        })),
                )
                .child(
                    Button::new("adb-save-cfg-btn")
                        .outline()
                        .small()
                        .icon(IconName::Check)
                        .label("Save config")
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.save_adb_config(window, cx);
                        })),
                )
                .child(
                    Button::new("adb-clear-all-btn")
                        .outline()
                        .small()
                        .icon(IconName::Unlink)
                        .label("Clear tunnels")
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.clear_all_tunnels(window, cx);
                        })),
                )
                .into_any_element()
        };

        let devices_section: AnyElement = match &snap {
            None => div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child("Querying adb devices...")
                .into_any_element(),
            Some(s) if !s.adb_available => Alert::error(
                "adb-missing-alert",
                "The `adb` binary was not found in PATH. Install android-tools to manage USB/wireless port forwarding.",
            )
            .title("ADB not installed")
            .into_any_element(),
            Some(s) if s.devices.is_empty() => Empty::new()
                .header(
                    EmptyHeader::new()
                        .media(
                            EmptyMedia::new()
                                .with_variant(EmptyMediaVariant::Icon)
                                .child(Icon::new(IconName::Smartphone)),
                        )
                        .title(EmptyTitle::new().child("No Android devices attached"))
                        .description(EmptyDescription::new().child(
                            "Connect a phone with USB debugging enabled or connect wirelessly below, then click Refresh.",
                        )),
                )
                .into_any_element(),
            Some(s) => v_flex()
                .min_w_0()
                .gap_2()
                .children(s.devices.iter().map(|dev| {
                    let serial = dev.serial.clone();
                    let serial_click = serial.clone();
                    let serial_pin = serial.clone();
                    let serial_excl = serial.clone();
                    let is_selected = selected_serial.as_deref() == Some(serial.as_str());
                    let is_pinned = self.pinned_serial.trim() == serial.as_str();
                    let is_excluded = self.excluded_serials.iter().any(|x| x.trim() == serial.as_str());
                    let state_tag = if dev.is_online() {
                        Pill::success().small().child("online")
                    } else {
                        Pill::warning().small().child(SharedString::from(dev.state.clone()))
                    };

                    h_flex()
                        .id(ElementId::Name(SharedString::from(format!("adb-dev-{}", serial))))
                        .min_w_0()
                        .flex_wrap()
                        .p_3()
                        .gap_3()
                        .justify_between()
                        .items_center()
                        .rounded(theme.radius)
                        .border_1()
                        .border_color(if is_selected { theme.primary } else { theme.border })
                        .bg(if is_selected { theme.list_active } else { theme.background })
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.selected_serial = Some(serial_click.clone());
                            this.refresh(window, cx);
                        }))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_0p5()
                                .child(
                                    h_flex()
                                        .min_w_0()
                                        .flex_wrap()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            div()
                                                .min_w_0()
                                                .text_sm()
                                                .font_semibold()
                                                .truncate()
                                                .child(dev.display_name()),
                                        )
                                        .child(state_tag)
                                        .when(is_pinned, |el| {
                                            el.child(Pill::primary().small().child("Pinned"))
                                        })
                                        .when(is_excluded, |el| {
                                            el.child(Pill::danger().small().child("Excluded"))
                                        })
                                        .when(is_selected, |el| {
                                            el.child(Pill::secondary().small().child("Selected"))
                                        }),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_xs()
                                        .font_family(theme.mono_font_family.clone())
                                        .text_color(theme.muted_foreground)
                                        .truncate()
                                        .child(format!(
                                            "serial: {} | usb: {} | product: {}",
                                            dev.serial,
                                            dev.usb.as_deref().unwrap_or("tcp"),
                                            dev.product.as_deref().unwrap_or("-")
                                        )),
                                ),
                        )
                        .child(
                            h_flex()
                                .flex_shrink_0()
                                .flex_wrap()
                                .gap_1p5()
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "adb-pin-{}",
                                        serial
                                    )))
                                    .outline()
                                    .xsmall()
                                    .label(if is_pinned { "Unpin" } else { "Pin" })
                                    .disabled(self.busy)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if is_pinned {
                                            this.unpin_serial(window, cx);
                                        } else {
                                            this.pin_serial(serial_pin.clone(), window, cx);
                                        }
                                    })),
                                )
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "adb-excl-{}",
                                        serial
                                    )))
                                    .outline()
                                    .xsmall()
                                    .label(if is_excluded { "Include" } else { "Exclude" })
                                    .disabled(self.busy)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if is_excluded {
                                            this.remove_excluded_serial(&serial_excl, window, cx);
                                        } else {
                                            this.exclude_serial(serial_excl.clone(), window, cx);
                                        }
                                    })),
                                ),
                        )
                }))
                .into_any_element(),
        };

        let mut all_rules = Vec::new();
        if let Some(s) = &snap {
            all_rules.extend(s.reverse_rules.iter().cloned());
            all_rules.extend(s.forward_rules.iter().cloned());
        }

        let saved_adb = self.loaded_config.as_ref().map(|c| c.adb.clone());
        let pinned_online = !self.pinned_serial.is_empty()
            && snap.as_ref().is_some_and(|s| {
                s.devices
                    .iter()
                    .any(|d| d.serial == self.pinned_serial && d.is_online())
            });
        let saved_policy_card = v_flex()
            .min_w_0()
            .p_4()
            .gap_3()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .child(
                h_flex()
                    .min_w_0()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .font_semibold()
                            .text_color(theme.foreground)
                            .child("Saved auto-tunnel policy (config.json)"),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_1p5()
                            .child(if saved_adb.as_ref().is_some_and(|a| a.auto_reverse_on_start) {
                                Pill::primary().small().child("Auto-reverse ON")
                            } else {
                                Pill::secondary().small().child("Auto-reverse OFF")
                            })
                            .when_some(saved_adb.as_ref(), |el, a| {
                                el.child(Pill::secondary().small().child(SharedString::from(
                                    format!("tcp:{} -> tcp:{}", a.device_port, a.host_port),
                                )))
                            }),
                    ),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .gap_2()
                    .child(
                        h_flex()
                            .min_w_0()
                            .flex_wrap()
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .p_2p5()
                            .rounded(theme.radius)
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.group_box)
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_semibold()
                                            .text_color(theme.muted_foreground)
                                            .child("Pinned auto-tunnel device (preferred_serial)"),
                                    )
                                    .child(if self.pinned_serial.is_empty() {
                                        div()
                                            .text_xs()
                                            .text_color(theme.foreground)
                                            .child("None pinned (auto-selects first online non-excluded device)")
                                            .into_any_element()
                                    } else {
                                        h_flex()
                                            .min_w_0()
                                            .flex_wrap()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_family(theme.mono_font_family.clone())
                                                    .font_semibold()
                                                    .text_color(theme.foreground)
                                                    .child(self.pinned_serial.clone()),
                                            )
                                            .child(if pinned_online {
                                                Pill::success().small().child("Online")
                                            } else {
                                                Pill::warning().small().child("Offline / Not attached")
                                            })
                                            .into_any_element()
                                    }),
                            )
                            .when(!self.pinned_serial.is_empty(), |el| {
                                let pinned_for_excl = self.pinned_serial.clone();
                                el.child(
                                    h_flex()
                                        .flex_shrink_0()
                                        .flex_wrap()
                                        .gap_1p5()
                                        .child(
                                            Button::new("adb-unpin-saved-btn")
                                                .outline()
                                                .small()
                                                .icon(IconName::Unlink)
                                                .label("Unpin")
                                                .disabled(self.busy)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.unpin_serial(window, cx);
                                                })),
                                        )
                                        .child(
                                            Button::new("adb-exclude-saved-btn")
                                                .outline()
                                                .small()
                                                .icon(IconName::Ban)
                                                .label("Move to excluded")
                                                .disabled(self.busy)
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.exclude_serial(
                                                        pinned_for_excl.clone(),
                                                        window,
                                                        cx,
                                                    );
                                                })),
                                        ),
                                )
                            }),
                    )
                    .when_some(
                        saved_adb
                            .as_ref()
                            .map(|a| a.wireless_target.trim().to_string())
                            .filter(|w| !w.is_empty()),
                        |el, wt| {
                            el.child(
                                h_flex()
                                    .min_w_0()
                                    .flex_wrap()
                                    .justify_between()
                                    .items_center()
                                    .gap_2()
                                    .px_2p5()
                                    .py_2()
                                    .rounded(theme.radius)
                                    .border_1()
                                    .border_color(theme.border)
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_xs()
                                            .font_family(theme.mono_font_family.clone())
                                            .text_color(theme.foreground)
                                            .truncate()
                                            .child(format!("Saved wireless target: {}", wt)),
                                    )
                                    .child(
                                        div().flex_shrink_0().child(
                                            Button::new("adb-clear-saved-wireless-btn")
                                                .outline()
                                                .xsmall()
                                                .label("Clear")
                                                .disabled(self.busy)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.clear_saved_wireless(window, cx);
                                                })),
                                        ),
                                    ),
                            )
                        },
                    )
                    .child(
                        v_flex()
                            .min_w_0()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(theme.muted_foreground)
                                    .child(format!(
                                        "Excluded devices ({} skipped during auto-tunnel)",
                                        self.excluded_serials.len()
                                    )),
                            )
                            .when(!self.excluded_serials.is_empty(), |el| {
                                el.child(v_flex().min_w_0().gap_1().children(
                                    self.excluded_serials.iter().enumerate().map(|(ix, serial)| {
                                        let serial_rm = serial.clone();
                                        h_flex()
                                            .id(("adb-excluded-row", ix))
                                            .min_w_0()
                                            .justify_between()
                                            .items_center()
                                            .gap_2()
                                            .px_2p5()
                                            .py_1p5()
                                            .rounded(theme.radius)
                                            .border_1()
                                            .border_color(theme.border)
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_xs()
                                                    .font_family(theme.mono_font_family.clone())
                                                    .text_color(theme.foreground)
                                                    .truncate()
                                                    .child(serial.clone()),
                                            )
                                            .child(
                                                div().flex_shrink_0().child(
                                                    Button::new(("adb-rm-excl-btn", ix))
                                                        .outline()
                                                        .xsmall()
                                                        .label("Remove")
                                                        .disabled(self.busy)
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.remove_excluded_serial(
                                                                    &serial_rm, window, cx,
                                                                );
                                                            },
                                                        )),
                                                ),
                                            )
                                    }),
                                ))
                            })
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_40()
                                            .child(Input::new(&self.exclude_input).small()),
                                    )
                                    .child(
                                        div().flex_shrink_0().child(
                                            Button::new("adb-add-exclude-btn")
                                                .outline()
                                                .small()
                                                .icon(IconName::Ban)
                                                .label("Exclude serial")
                                                .disabled(self.busy)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    let val = this
                                                        .exclude_input
                                                        .read(cx)
                                                        .value()
                                                        .trim()
                                                        .to_string();
                                                    this.exclude_input.update(cx, |s, cx| {
                                                        s.set_value(String::new(), window, cx)
                                                    });
                                                    this.exclude_serial(val, window, cx);
                                                })),
                                        ),
                                    ),
                            ),
                    ),
            );

        v_flex()
            .id("adb-scroll")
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
                            .child(div().text_xl().font_semibold().child("ADB & Port Forwarding"))
                            .child(
                                div()
                                    .min_w_0()
                                    .text_sm()
                                    .text_color(theme.muted_foreground)
                                    .truncate()
                                    .child(
                                        snap.as_ref()
                                            .and_then(|s| s.adb_version.clone())
                                            .unwrap_or_else(|| {
                                                "Manage USB/wireless ADB tunnels between phone and idolfestive".to_string()
                                            }),
                                    ),
                            ),
                    )
                    .child(div().flex_shrink_0().child(header_actions)),
            )
            .when_some(self.last_error.clone(), |el, err| {
                el.child(Alert::error("adb-err-alert", err).title("ADB command failed"))
            })
            .child(saved_policy_card)
            .child(
                v_flex()
                    .min_w_0()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(theme.foreground)
                            .child("Connected Android devices"),
                    )
                    .child(devices_section),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .p_4()
                    .gap_4()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(theme.foreground)
                            .child("Port tunnel & auto-reverse configuration"),
                    )
                    .child(
                        Form::new()
                            .label_layout(Axis::Vertical)
                            .columns(form_cols)
                            .child(
                                Field::new()
                                    .label("Tunnel direction")
                                    .description("Use Reverse so an APK targeting http://localhost:8080 talks to idolfestive on this PC over USB")
                                    .col_span(form_cols as u16)
                                    .child(
                                        if compact {
                                            RadioGroup::vertical("adb-direction-radio")
                                        } else {
                                            RadioGroup::horizontal("adb-direction-radio")
                                        }
                                            .children([
                                                "Reverse (Phone localhost -> PC host)",
                                                "Forward (PC localhost -> Phone device)",
                                            ])
                                            .selected_index(Some(self.direction_idx))
                                            .on_change(cx.listener(|this, ix: &usize, _, cx| {
                                                this.direction_idx = *ix;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(
                                Field::new()
                                    .label("Phone (device) TCP port")
                                    .child(Input::new(&self.device_port_input).small()),
                            )
                            .child(
                                Field::new()
                                    .label("PC (host) TCP port")
                                    .child(Input::new(&self.host_port_input).small()),
                            )
                            .child(
                                Field::new()
                                    .label("Auto-reverse on server start")
                                    .description("Automatically run `adb reverse tcp:<device> tcp:<host>` whenever Start server is clicked in Overview")
                                    .col_span(form_cols as u16)
                                    .child(
                                        Switch::new("adb-auto-reverse-switch")
                                            .checked(self.auto_reverse_on_start)
                                            .label(if self.auto_reverse_on_start {
                                                "Enabled (applies when idolfestive starts)"
                                            } else {
                                                "Manual only"
                                            })
                                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                                this.auto_reverse_on_start = *checked;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .footer(
                                h_flex()
                                    .flex_wrap()
                                    .gap_2()
                                    .child(
                                        Button::new("adb-apply-tunnel-btn")
                                            .primary()
                                            .small()
                                            .icon(IconName::ArrowLeftRight)
                                            .label("Apply tunnel")
                                            .disabled(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.apply_tunnel(window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("adb-save-inline-btn")
                                            .outline()
                                            .small()
                                            .icon(IconName::Check)
                                            .label("Save to config.json")
                                            .disabled(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.save_adb_config(window, cx);
                                            })),
                                    ),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(theme.foreground)
                                    .child("Active ADB port tunnels"),
                            )
                            .child(Pill::secondary().small().child(SharedString::from(format!(
                                "{} active",
                                all_rules.len()
                            )))),
                    )
                    .child(if all_rules.is_empty() {
                        div()
                            .p_4()
                            .rounded(theme.radius)
                            .border_1()
                            .border_color(theme.border)
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child("No active reverse or forward tunnels. Apply a Reverse 8080 -> 8080 rule above to route phone localhost traffic to your PC.")
                            .into_any_element()
                    } else {
                        v_flex()
                            .gap_1()
                            .children(all_rules.into_iter().enumerate().map(|(ix, rule)| {
                                let dir_tag = match rule.direction {
                                    AdbTunnelDirection::Reverse => Pill::primary().small().child("REVERSE"),
                                    AdbTunnelDirection::Forward => Pill::secondary().small().child("FORWARD"),
                                };
                                let desc = match rule.direction {
                                    AdbTunnelDirection::Reverse => format!(
                                        "phone {} -> PC {}",
                                        rule.local_spec, rule.remote_spec
                                    ),
                                    AdbTunnelDirection::Forward => format!(
                                        "PC {} -> phone {}",
                                        rule.local_spec, rule.remote_spec
                                    ),
                                };
                                let serial_rm = rule.serial.clone();
                                let spec_rm = rule.local_spec.clone();
                                let dir_rm = rule.direction;

                                h_flex()
                                    .id(ElementId::Name(SharedString::from(format!(
                                        "adb-rule-{}-{}-{}",
                                        rule.serial, rule.local_spec, ix
                                    ))))
                                    .p_3()
                                    .gap_3()
                                    .justify_between()
                                    .items_center()
                                    .rounded(theme.radius)
                                    .border_1()
                                    .border_color(theme.border)
                                    .bg(theme.background)
                                    .child(
                                        h_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .gap_2()
                                            .items_center()
                                            .child(dir_tag)
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_family(theme.mono_font_family.clone())
                                                    .truncate()
                                                    .child(desc),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .truncate()
                                                    .child(format!("({})", rule.serial)),
                                            ),
                                    )
                                    .child(
                                        div().flex_shrink_0().child(
                                            Button::new(SharedString::from(format!("adb-rm-{}", ix)))
                                                .outline()
                                                .small()
                                                .icon(IconName::Unlink)
                                                .label("Remove")
                                                .disabled(self.busy)
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.remove_tunnel(
                                                        dir_rm,
                                                        serial_rm.clone(),
                                                        spec_rm.clone(),
                                                        window,
                                                        cx,
                                                    );
                                                })),
                                        ),
                                    )
                            }))
                            .into_any_element()
                    }),
            )
            .child(push_card)
            .child(
                v_flex()
                    .min_w_0()
                    .p_4()
                    .gap_3()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(theme.foreground)
                            .child("Wireless ADB"),
                    )
                    .child(
                        v_flex()
                            .min_w_0()
                            .gap_2()
                            .child(div().min_w_0().child(Input::new(&self.wireless_input).small()))
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .flex_wrap()
                                    .gap_2()
                                    .child(
                                        Button::new("adb-connect-btn")
                                            .outline()
                                            .small()
                                            .icon(IconName::Wifi)
                                            .label("Connect")
                                            .disabled(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.connect_wireless(window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("adb-disconnect-btn")
                                            .outline()
                                            .small()
                                            .label("Disconnect")
                                            .disabled(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.disconnect_wireless(window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("adb-tcpip-btn")
                                            .outline()
                                            .small()
                                            .icon(IconName::Usb)
                                            .label("Enable TCP/IP 5555")
                                            .disabled(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.enable_tcpip(window, cx);
                                            })),
                                    ),
                            ),
                    ),
            )
    }
}
