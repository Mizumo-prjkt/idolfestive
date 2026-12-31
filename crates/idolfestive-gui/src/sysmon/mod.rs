use crate::pill::Pill;
use idolfestive_core::{
    IrqRateRow, IrqSnapshot, ProcessInfo, ProcessSnapshot, read_irq_snapshot, read_processes,
    send_process_signal,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, StyledExt as _, WindowExt as _,
    alert::Alert,
    button::{Button, ButtonVariant, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    notification::Notification,
    scroll::ScrollableElement as _,
    switch::Switch,
    tab::{Tab, TabBar},

    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SysmonTab {
    Processes,
    IrqRequests,
}

impl SysmonTab {
    fn from_ix(ix: usize) -> Self {
        match ix {
            1 => Self::IrqRequests,
            _ => Self::Processes,
        }
    }

    fn to_ix(self) -> usize {
        match self {
            Self::Processes => 0,
            Self::IrqRequests => 1,
        }
    }
}

pub struct SysmonPanel {
    active_tab: SysmonTab,
    idolfestive_only: bool,
    search_input: Entity<InputState>,
    query: String,
    proc_snapshot: Option<ProcessSnapshot>,
    prev_irq_snapshot: Option<IrqSnapshot>,
    curr_irq_snapshot: Option<IrqSnapshot>,
    irq_rates: Vec<IrqRateRow>,
    last_error: Option<String>,
    refresh_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl SysmonPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Filter by PID, process name, IRQ ID, or device")
        });
        let sub = cx.subscribe_in(&search_input, window, |this, state, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.query = state.read(cx).value().trim().to_ascii_lowercase();
                cx.notify();
            }
        });

        let mut panel = Self {
            active_tab: SysmonTab::Processes,
            idolfestive_only: false,
            search_input,
            query: String::new(),
            proc_snapshot: None,
            prev_irq_snapshot: None,
            curr_irq_snapshot: None,
            irq_rates: Vec::new(),
            last_error: None,
            refresh_task: None,
            _subscriptions: vec![sub],
        };
        panel.refresh(window, cx);
        panel
    }

    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let idolfestive_only = self.idolfestive_only;
        self.refresh_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let procs = read_processes(idolfestive_only, 100)?;
                    let irqs = read_irq_snapshot()?;
                    Ok::<(ProcessSnapshot, IrqSnapshot), anyhow::Error>((procs, irqs))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok((procs, irqs)) => {
                        this.proc_snapshot = Some(procs);
                        this.prev_irq_snapshot = this.curr_irq_snapshot.take();
                        let rates = irqs.compute_rates(this.prev_irq_snapshot.as_ref());
                        this.curr_irq_snapshot = Some(irqs);
                        this.irq_rates = rates;
                        this.last_error = None;
                    }
                    Err(err) => {
                        this.last_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn confirm_signal(
        &mut self,
        proc_info: ProcessInfo,
        force_kill: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sig_label = if force_kill { "SIGKILL" } else { "SIGTERM" };
        let entity = cx.entity().downgrade();
        let pid = proc_info.pid;
        let name = proc_info.name.clone();

        window.open_alert_dialog(cx, move |dialog, _, _| {
            let entity = entity.clone();
            let name_inner = name.clone();
            dialog
                .confirm()
                .title(format!("Send {} to PID {}?", sig_label, pid))
                .description(format!(
                    "Signal process '{}' (PID {}). Only processes owned by your current Linux user can be signaled.",
                    name_inner, pid
                ))
                .ok_text(sig_label)
                .ok_variant(ButtonVariant::Danger)
                .cancel_text("Cancel")
                .on_ok(move |_, window, cx| {
                    let _ = entity.update(cx, |panel, cx| {
                        match send_process_signal(pid, force_kill) {
                            Ok(()) => {
                                window.push_notification(
                                    Notification::success(format!(
                                        "Sent {} to PID {} ({})",
                                        sig_label, pid, name_inner
                                    )),
                                    cx,
                                );
                                panel.refresh(window, cx);
                            }
                            Err(err) => {
                                window.push_notification(
                                    Notification::error(err.to_string())
                                        .title("Process signal failed"),
                                    cx,
                                );
                            }
                        }
                    });
                    true
                })
        });
    }

    fn render_processes(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let Some(snap) = self.proc_snapshot.as_ref() else {
            return div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child("Scanning /proc...")
                .into_any_element();
        };

        let q = &self.query;
        let filtered: Vec<&ProcessInfo> = snap
            .processes
            .iter()
            .filter(|p| {
                if q.is_empty() {
                    return true;
                }
                p.name.to_ascii_lowercase().contains(q)
                    || p.cmdline.to_ascii_lowercase().contains(q)
                    || p.pid.to_string().contains(q)
            })
            .collect();

        v_flex()
            .min_w_0()
            .gap_3()
            .child(
                h_flex()
                    .min_w_0()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(
                        Switch::new("sysmon-idolfestive-only")
                            .checked(self.idolfestive_only)
                            .label("Show IdolFestive processes only")
                            .on_change(cx.listener(|this, checked: &bool, window, cx| {
                                this.idolfestive_only = *checked;
                                this.refresh(window, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!(
                                "Scanned {} /proc entries | Showing {} | UID {}",
                                snap.total_scanned,
                                filtered.len(),
                                snap.current_uid
                            )),
                    ),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .gap_1()
                    .children(filtered.into_iter().take(80).map(|p| {
                        let p_term = p.clone();
                        let p_kill = p.clone();
                        let can_signal = p.is_owned_by_current_user && !p.is_self && p.pid > 1;
                        let rss_mib = p.rss_kib as f64 / 1024.0;

                        h_flex()
                            .id(("proc-row", p.pid as usize))
                            .min_w_0()
                            .p_2()
                            .gap_3()
                            .justify_between()
                            .items_center()
                            .rounded(theme.radius)
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.background)
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(
                                        h_flex()
                                            .min_w_0()
                                            .gap_2()
                                            .items_center()
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .text_xs()
                                                    .font_family(theme.mono_font_family.clone())
                                                    .text_color(theme.muted_foreground)
                                                    .child(format!("PID {}", p.pid)),
                                            )
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .text_sm()
                                                    .font_medium()
                                                    .truncate()
                                                    .child(p.name.clone()),
                                            )
                                            .when(p.is_idolfestive, |el| {
                                                el.child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .child(Pill::primary().small().child("IdolFestive")),
                                                )
                                            })
                                            .when(p.is_self, |el| {
                                                el.child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .child(Pill::success().small().child("GUI self")),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .text_xs()
                                            .font_family(theme.mono_font_family.clone())
                                            .text_color(theme.muted_foreground)
                                            .truncate()
                                            .child(p.cmdline.clone()),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .flex_shrink_0()
                                    .child(
                                        Pill::secondary().small().child(SharedString::from(format!(
                                            "{:.1} MiB | {} thr",
                                            rss_mib, p.threads
                                        ))),
                                    )
                                    .when(can_signal, |el| {
                                        el.child(
                                            Button::new(("proc-term", p.pid as usize))
                                                .outline()
                                                .small()
                                                .label("TERM")
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.confirm_signal(
                                                        p_term.clone(),
                                                        false,
                                                        window,
                                                        cx,
                                                    );
                                                })),
                                        )
                                        .child(
                                            Button::new(("proc-kill", p.pid as usize))
                                                .danger()
                                                .small()
                                                .label("KILL")
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.confirm_signal(
                                                        p_kill.clone(),
                                                        true,
                                                        window,
                                                        cx,
                                                    );
                                                })),
                                        )
                                    }),
                            )
                    })),
            )
            .into_any_element()
    }

    fn render_irqs(&self, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let Some(snap) = self.curr_irq_snapshot.as_ref() else {
            return div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child("Reading /proc/interrupts...")
                .into_any_element();
        };

        let q = &self.query;
        let filtered: Vec<&IrqRateRow> = self
            .irq_rates
            .iter()
            .filter(|r| {
                if q.is_empty() {
                    return true;
                }
                r.irq_id.to_ascii_lowercase().contains(q)
                    || r.controller.to_ascii_lowercase().contains(q)
                    || r.devices.to_ascii_lowercase().contains(q)
            })
            .collect();

        let has_delta = self.prev_irq_snapshot.is_some();

        v_flex()
            .min_w_0()
            .gap_3()
            .child(
                h_flex()
                    .min_w_0()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!(
                                "Source: /proc/interrupts | {} CPUs | {} total interrupts across {} IRQ lines",
                                snap.cpu_columns.len(),
                                snap.total_interrupts,
                                snap.entries.len()
                            )),
                    )
                    .child(
                        div().flex_shrink_0().child(Pill::secondary().small().child(if has_delta {
                            "Delta IRQ/s active"
                        } else {
                            "Click Sample now for IRQ/s rate"
                        })),
                    ),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .gap_1()
                    .children(filtered.into_iter().take(100).map(|row| {
                        let per_cpu_str = row
                            .per_cpu
                            .iter()
                            .enumerate()
                            .map(|(i, v)| format!("C{}:{}", i, v))
                            .collect::<Vec<_>>()
                            .join(" ");

                        h_flex()
                            .id(ElementId::Name(SharedString::from(format!(
                                "irq-{}",
                                row.irq_id
                            ))))
                            .min_w_0()
                            .p_2()
                            .gap_3()
                            .justify_between()
                            .items_center()
                            .rounded(theme.radius)
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.background)
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(
                                        h_flex()
                                            .min_w_0()
                                            .gap_2()
                                            .items_center()
                                            .child(
                                                div().flex_shrink_0().child(
                                                    Pill::secondary().small().child(
                                                        SharedString::from(format!(
                                                            "IRQ {}",
                                                            row.irq_id
                                                        )),
                                                    ),
                                                ),
                                            )
                                            .when(!row.controller.is_empty(), |el| {
                                                el.child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .text_xs()
                                                        .font_family(theme.mono_font_family.clone())
                                                        .text_color(theme.muted_foreground)
                                                        .child(row.controller.clone()),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_sm()
                                                    .font_medium()
                                                    .truncate()
                                                    .child(row.devices.clone()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .text_xs()
                                            .font_family(theme.mono_font_family.clone())
                                            .text_color(theme.muted_foreground)
                                            .truncate()
                                            .child(per_cpu_str),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .flex_shrink_0()
                                    .when(has_delta && row.delta > 0, |el| {
                                        el.child(Pill::primary().small().child(SharedString::from(
                                            format!("+{} ({:.1}/s)", row.delta, row.rate_per_sec),
                                        )))
                                    })
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_family(theme.mono_font_family.clone())
                                            .text_color(theme.foreground)
                                            .child(row.total.to_string()),
                                    ),
                            )
                    })),
            )
            .into_any_element()
    }
}

impl Render for SysmonPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let compact = window.viewport_size().width < window.rem_size() * 70.0;
        let muted_fg = cx.theme().muted_foreground;
        let body = match self.active_tab {
            SysmonTab::Processes => self.render_processes(cx),
            SysmonTab::IrqRequests => self.render_irqs(cx),
        };

        v_flex()
            .id("sysmon-scroll")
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
                            .child(
                                div()
                                    .text_xl()
                                    .font_semibold()
                                    .child("Process Manager & IRQ Requests"),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .text_sm()
                                    .text_color(muted_fg)
                                    .child("Live Linux /proc process inspection, safe user-owned signaling, and /proc/interrupts IRQ rates."),
                            ),
                    )
                    .child(
                        div().flex_shrink_0().child(
                            Button::new("sysmon-refresh")
                                .outline()
                                .small()
                                .icon(IconName::RefreshCw)
                                .label("Sample now")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.refresh(window, cx);
                                })),
                        ),
                    ),
            )
            .when_some(self.last_error.clone(), |el, err| {
                el.child(Alert::error("sysmon-error", err).title("System monitor read failed"))
            })
            .child(
                h_flex()
                    .min_w_0()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .gap_3()
                    .child(
                        TabBar::new("sysmon-tabs")
                            .segmented()
                            .selected_index(self.active_tab.to_ix())
                            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                                this.active_tab = SysmonTab::from_ix(*ix);
                                cx.notify();
                            }))
                            .child(Tab::new().label("Processes"))
                            .child(Tab::new().label("IRQ Requests")),
                    )
                    .child(
                        div()
                            .when(compact, |d| d.w_full())
                            .when(!compact, |d| d.w_72())
                            .child(
                                Input::new(&self.search_input)
                                    .small()
                                    .prefix(Icon::new(IconName::Search))
                                    .cleanable(true),
                            ),
                    ),
            )
            .child(body)
    }
}
