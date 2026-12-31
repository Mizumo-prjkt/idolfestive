use crate::pill::Pill;
use crate::app_state::LoadStatus;
use chrono::Utc;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, StyledExt as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    empty::{Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    notification::Notification,
    scroll::ScrollableElement as _,
    tab::{Tab, TabBar},

    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Task, Window, div,
};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MAX_LOG_ENTRIES: usize = 2_000;
const MAX_RENDERED_ROWS: usize = 250;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogSource {
    Server,
    Gui,
    Adb,
    System,
}

impl LogSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Server => "Server",
            Self::Gui => "GUI",
            Self::Adb => "ADB",
            Self::System => "System",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

impl LogLevel {
    pub fn label(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
}

#[derive(Debug, Clone)]
pub struct RuntimeLogEntry {
    pub id: u64,
    pub timestamp: String,
    pub source: LogSource,
    pub level: LogLevel,
    pub message: String,
}

pub struct RuntimeLogHub {
    entries: Mutex<VecDeque<RuntimeLogEntry>>,
    next_id: AtomicU64,
    revision: AtomicU64,
}

impl Default for RuntimeLogHub {
    fn default() -> Self {
        Self::new()
    }
}

impl RuntimeLogHub {
    pub fn new() -> Self {
        Self {
            entries: Mutex::new(VecDeque::with_capacity(256)),
            next_id: AtomicU64::new(1),
            revision: AtomicU64::new(0),
        }
    }

    pub fn push(&self, source: LogSource, level: LogLevel, message: impl Into<String>) {
        let msg = strip_ansi_codes(&message.into());
        let trimmed = msg.trim();
        if trimmed.is_empty() {
            return;
        }
        let entry = RuntimeLogEntry {
            id: self.next_id.fetch_add(1, Ordering::Relaxed),
            timestamp: Utc::now().format("%H:%M:%S").to_string(),
            source,
            level,
            message: trimmed.to_string(),
        };
        if let Ok(mut guard) = self.entries.lock() {
            if guard.len() >= MAX_LOG_ENTRIES {
                guard.pop_front();
            }
            guard.push_back(entry);
        }
        self.revision.fetch_add(1, Ordering::Release);
    }

    pub fn info(&self, source: LogSource, msg: impl Into<String>) {
        self.push(source, LogLevel::Info, msg);
    }

    pub fn warn(&self, source: LogSource, msg: impl Into<String>) {
        self.push(source, LogLevel::Warn, msg);
    }

    pub fn error(&self, source: LogSource, msg: impl Into<String>) {
        self.push(source, LogLevel::Error, msg);
    }

    pub fn ingest_server_line(&self, stream: &str, raw_line: &str) {
        let clean = strip_ansi_codes(raw_line);
        let trimmed = clean.trim();
        if trimmed.is_empty() {
            return;
        }
        let level = classify_server_line(stream, trimmed);
        let message = if stream == "stderr" && !trimmed.starts_with('[') {
            format!("[stderr] {}", trimmed)
        } else {
            trimmed.to_string()
        };
        self.push(LogSource::Server, level, message);
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    pub fn snapshot(&self) -> (u64, Vec<RuntimeLogEntry>) {
        let rev = self.revision();
        let list = self
            .entries
            .lock()
            .map(|g| g.iter().cloned().collect())
            .unwrap_or_default();
        (rev, list)
    }

    pub fn recent_error_or_tail(&self, source: LogSource, limit: usize) -> Vec<String> {
        let Ok(guard) = self.entries.lock() else {
            return Vec::new();
        };
        let errors: Vec<String> = guard
            .iter()
            .rev()
            .filter(|e| e.source == source && e.level == LogLevel::Error)
            .take(limit)
            .map(|e| e.message.clone())
            .collect();
        if !errors.is_empty() {
            return errors.into_iter().rev().collect();
        }
        let tail: Vec<String> = guard
            .iter()
            .rev()
            .filter(|e| e.source == source && !e.message.starts_with("Launching "))
            .take(limit)
            .map(|e| e.message.clone())
            .collect();
        tail.into_iter().rev().collect()
    }

    pub fn clear(&self, source: Option<LogSource>) {
        if let Ok(mut guard) = self.entries.lock() {
            match source {
                None => guard.clear(),
                Some(target) => guard.retain(|e| e.source != target),
            }
        }
        self.revision.fetch_add(1, Ordering::Release);
    }

    pub fn load_server_log_file(&self, path: &Path) -> anyhow::Result<usize> {
        let raw = std::fs::read_to_string(path)?;
        let lines: Vec<&str> = raw.lines().collect();
        let start = lines.len().saturating_sub(250);
        let mut count = 0;
        for line in &lines[start..] {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix("[stderr] ") {
                self.ingest_server_line("stderr", rest);
            } else if let Some(rest) = trimmed.strip_prefix("[stdout] ") {
                self.ingest_server_line("stdout", rest);
            } else {
                self.ingest_server_line("stdout", trimmed);
            }
            count += 1;
        }
        Ok(count)
    }
}

fn classify_server_line(stream: &str, line: &str) -> LogLevel {
    let upper = line.to_ascii_uppercase();
    if upper.contains(" ERROR ")
        || upper.starts_with("ERROR:")
        || upper.starts_with("ERROR ")
        || upper.contains("PANICKED AT")
        || upper.contains("FAILED TO BIND")
        || upper.contains("ADDRESS ALREADY IN USE")
        || upper.contains("CAUSED BY:")
        || (stream == "stderr" && !upper.contains(" INFO ") && !upper.contains(" WARN "))
    {
        LogLevel::Error
    } else if upper.contains(" WARN ") || upper.starts_with("WARN ") {
        LogLevel::Warn
    } else {
        LogLevel::Info
    }
}

pub fn strip_ansi_codes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogsTab {
    All,
    Server,
    Gui,
    Adb,
    System,
}

impl LogsTab {
    fn from_ix(ix: usize) -> Self {
        match ix {
            1 => Self::Server,
            2 => Self::Gui,
            3 => Self::Adb,
            4 => Self::System,
            _ => Self::All,
        }
    }

    fn to_ix(self) -> usize {
        match self {
            Self::All => 0,
            Self::Server => 1,
            Self::Gui => 2,
            Self::Adb => 3,
            Self::System => 4,
        }
    }

    fn source_filter(self) -> Option<LogSource> {
        match self {
            Self::All => None,
            Self::Server => Some(LogSource::Server),
            Self::Gui => Some(LogSource::Gui),
            Self::Adb => Some(LogSource::Adb),
            Self::System => Some(LogSource::System),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LevelFilter {
    All,
    WarnAndError,
    ErrorOnly,
}

pub struct RuntimeLogsPanel {
    hub: Arc<RuntimeLogHub>,
    workspace_root: PathBuf,
    active_tab: LogsTab,
    level_filter: LevelFilter,
    search_input: Entity<InputState>,
    query: String,
    last_seen_revision: u64,
    _poll_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl RuntimeLogsPanel {
    pub fn new(
        workspace_root: PathBuf,
        hub: Arc<RuntimeLogHub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Filter by text, error, PID, or source...")
        });
        let sub = cx.subscribe_in(&search_input, window, |this, state, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.query = state.read(cx).value().trim().to_ascii_lowercase();
                cx.notify();
            }
        });

        let hub_poll = hub.clone();
        let poll_task = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                let rev = hub_poll.revision();
                let updated = this.update(cx, |panel, cx| {
                    if panel.last_seen_revision != rev {
                        panel.last_seen_revision = rev;
                        cx.notify();
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        });

        let last_seen_revision = hub.revision();
        Self {
            hub,
            workspace_root,
            active_tab: LogsTab::All,
            level_filter: LevelFilter::All,
            search_input,
            query: String::new(),
            last_seen_revision,
            _poll_task: Some(poll_task),
            _subscriptions: vec![sub],
        }
    }

    pub fn set_status(&mut self, status: &LoadStatus, cx: &mut Context<Self>) {
        if let LoadStatus::Loaded(snap) = status {
            self.workspace_root = snap.paths.workspace_root.clone();
            cx.notify();
        }
    }

    pub fn open_tab(&mut self, tab: LogsTab, cx: &mut Context<Self>) {
        self.active_tab = tab;
        self.last_seen_revision = self.hub.revision();
        cx.notify();
    }

    fn reload_server_log_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let log_path = self.workspace_root.join("runtime_server.log");
        if !log_path.exists() {
            window.push_notification(
                Notification::info(format!(
                    "No {} file on disk yet. Start idolfestive from Overview to generate server logs.",
                    log_path.display()
                ))
                .title("No server log file"),
                cx,
            );
            return;
        }
        self.hub.clear(Some(LogSource::Server));
        match self.hub.load_server_log_file(&log_path) {
            Ok(n) => {
                self.active_tab = LogsTab::Server;
                self.last_seen_revision = self.hub.revision();
                window.push_notification(
                    Notification::success(format!("Loaded {} lines from {}", n, log_path.display()))
                        .title("Server log loaded"),
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Failed reading runtime_server.log"),
                    cx,
                );
            }
        }
    }

    fn clear_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let filter = self.active_tab.source_filter();
        self.hub.clear(filter);
        self.last_seen_revision = self.hub.revision();
        let label = match filter {
            Some(src) => format!("Cleared {} logs", src.label()),
            None => "Cleared all runtime logs".to_string(),
        };
        window.push_notification(Notification::info(label), cx);
        cx.notify();
    }
}

impl Render for RuntimeLogsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted_fg = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let bg = cx.theme().background;
        let radius = cx.theme().radius;
        let mono_font = cx.theme().mono_font_family.clone();
        let compact = window.viewport_size().width < window.rem_size() * 70.0;
        let (rev, all_entries) = self.hub.snapshot();
        self.last_seen_revision = rev;

        let mut server_count = 0usize;
        let mut gui_count = 0usize;
        let mut adb_count = 0usize;
        let mut system_count = 0usize;
        let mut error_count = 0usize;
        for entry in &all_entries {
            match entry.source {
                LogSource::Server => server_count += 1,
                LogSource::Gui => gui_count += 1,
                LogSource::Adb => adb_count += 1,
                LogSource::System => system_count += 1,
            }
            if entry.level == LogLevel::Error {
                error_count += 1;
            }
        }

        let source_filter = self.active_tab.source_filter();
        let q = &self.query;
        let filtered: Vec<&RuntimeLogEntry> = all_entries
            .iter()
            .rev()
            .filter(|e| {
                if let Some(src) = source_filter
                    && e.source != src
                {
                    return false;
                }
                match self.level_filter {
                    LevelFilter::All => {}
                    LevelFilter::WarnAndError => {
                        if e.level == LogLevel::Info {
                            return false;
                        }
                    }
                    LevelFilter::ErrorOnly => {
                        if e.level != LogLevel::Error {
                            return false;
                        }
                    }
                }
                if q.is_empty() {
                    return true;
                }
                e.message.to_ascii_lowercase().contains(q)
                    || e.source.label().to_ascii_lowercase().contains(q)
                    || e.level.label().to_ascii_lowercase().contains(q)
                    || e.timestamp.contains(q)
            })
            .collect();

        let total_matching = filtered.len();
        let server_log_path = self.workspace_root.join("runtime_server.log");

        let header_actions: AnyElement = if compact {
            let entity = cx.entity().downgrade();
            Button::new("logs-actions-dropdown")
                .outline()
                .small()
                .icon(IconName::Ellipsis)
                .label("Actions")
                .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                    let e1 = entity.clone();
                    let e2 = entity.clone();
                    menu.item(
                        PopupMenuItem::new("Load runtime_server.log")
                            .icon(Icon::new(IconName::RefreshCw))
                            .on_click(move |_, window, cx| {
                                let _ = e1.update(cx, |p, cx| p.reload_server_log_file(window, cx));
                            }),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new("Clear current tab")
                            .icon(Icon::new(IconName::ArchiveX))
                            .on_click(move |_, window, cx| {
                                let _ = e2.update(cx, |p, cx| p.clear_active_tab(window, cx));
                            }),
                    )
                })
                .into_any_element()
        } else {
            h_flex()
                .gap_2()
                .flex_shrink_0()
                .child(
                    Button::new("logs-load-file-btn")
                        .outline()
                        .small()
                        .icon(IconName::RefreshCw)
                        .label("Load server log")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.reload_server_log_file(window, cx);
                        })),
                )
                .child(
                    Button::new("logs-clear-btn")
                        .outline()
                        .small()
                        .icon(IconName::ArchiveX)
                        .label("Clear")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.clear_active_tab(window, cx);
                        })),
                )
                .into_any_element()
        };

        let level_btn = |id: &'static str,
                         label: &'static str,
                         target: LevelFilter,
                         active: LevelFilter,
                         cx: &mut Context<Self>| {
            let btn = Button::new(id).small().label(label).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.level_filter = target;
                    cx.notify();
                },
            ));
            if active == target {
                btn.primary()
            } else {
                btn.outline()
            }
        };

        v_flex()
            .id("runtime-logs-scroll")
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
                                h_flex()
                                    .min_w_0()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_xl()
                                            .font_semibold()
                                            .text_color(fg)
                                            .child("Runtime Logs"),
                                    )
                                    .when(error_count > 0, |el| {
                                        el.child(Pill::danger().small().child(SharedString::from(
                                            format!("{} errors", error_count),
                                        )))
                                    }),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .text_sm()
                                    .text_color(muted_fg)
                                    .child(format!(
                                        "Live output from idolfestive, Desktop GUI, ADB, and system tools. Server file: {}",
                                        server_log_path.display()
                                    )),
                            ),
                    )
                    .child(div().flex_shrink_0().child(header_actions)),
            )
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
                                TabBar::new("runtime-logs-tabs")
                                    .segmented()
                                    .selected_index(self.active_tab.to_ix())
                                    .on_click(cx.listener(|this, ix: &usize, _, cx| {
                                        this.active_tab = LogsTab::from_ix(*ix);
                                        cx.notify();
                                    }))
                                    .child(
                                        Tab::new()
                                            .label(format!("All ({})", all_entries.len())),
                                    )
                                    .child(
                                        Tab::new()
                                            .label(format!("Server ({})", server_count)),
                                    )
                                    .child(Tab::new().label(format!("GUI ({})", gui_count)))
                                    .child(Tab::new().label(format!("ADB ({})", adb_count)))
                                    .child(
                                        Tab::new()
                                            .label(format!("System ({})", system_count)),
                                    ),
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
                    .child(
                        h_flex()
                            .min_w_0()
                            .flex_wrap()
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .gap_1p5()
                                    .child(level_btn(
                                        "log-lvl-all",
                                        "All levels",
                                        LevelFilter::All,
                                        self.level_filter,
                                        cx,
                                    ))
                                    .child(level_btn(
                                        "log-lvl-warn",
                                        "Warnings & Errors",
                                        LevelFilter::WarnAndError,
                                        self.level_filter,
                                        cx,
                                    ))
                                    .child(level_btn(
                                        "log-lvl-err",
                                        "Errors only",
                                        LevelFilter::ErrorOnly,
                                        self.level_filter,
                                        cx,
                                    )),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted_fg)
                                    .child(format!(
                                        "Showing {} of {} matching entries (newest first)",
                                        total_matching.min(MAX_RENDERED_ROWS),
                                        total_matching
                                    )),
                            ),
                    ),
            )
            .child(if filtered.is_empty() {
                div()
                    .p_6()
                    .child(
                        Empty::new().header(
                            EmptyHeader::new()
                                .media(
                                    EmptyMedia::new()
                                        .with_variant(EmptyMediaVariant::Icon)
                                        .child(Icon::new(IconName::Activity)),
                                )
                                .title(EmptyTitle::new().child("No runtime log entries yet"))
                                .description(EmptyDescription::new().child(
                                    "Start idolfestive from Overview, run ADB actions, or load runtime_server.log to inspect live stdout/stderr and diagnostic events.",
                                )),
                        ),
                    )
                    .into_any_element()
            } else {
                v_flex()
                    .min_w_0()
                    .gap_1()
                    .children(filtered.into_iter().take(MAX_RENDERED_ROWS).map(|entry| {
                        let level_tag = match entry.level {
                            LogLevel::Info => Pill::secondary().small().child("INFO"),
                            LogLevel::Warn => Pill::warning().small().child("WARN"),
                            LogLevel::Error => Pill::danger().small().child("ERROR"),
                        };
                        let source_tag = Pill::secondary()
                            .small()
                            .child(SharedString::from(entry.source.label()));

                        v_flex()
                            .id(("runtime-log-row", entry.id as usize))
                            .min_w_0()
                            .p_2p5()
                            .gap_1()
                            .rounded(radius)
                            .border_1()
                            .border_color(border)
                            .bg(bg)
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_xs()
                                            .font_family(mono_font.clone())
                                            .text_color(muted_fg)
                                            .child(entry.timestamp.clone()),
                                    )
                                    .child(div().flex_shrink_0().child(source_tag))
                                    .child(div().flex_shrink_0().child(level_tag)),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .text_xs()
                                    .font_family(mono_font.clone())
                                    .text_color(fg)
                                    .child(entry.message.clone()),
                            )
                    }))
                    .into_any_element()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{LogLevel, LogSource, RuntimeLogHub, strip_ansi_codes};

    #[test]
    fn strips_ansi_and_classifies_server_log_levels() {
        assert_eq!(strip_ansi_codes("\x1b[32mINFO\x1b[0m ready"), "INFO ready");
        let hub = RuntimeLogHub::new();
        hub.ingest_server_line("stdout", "2026-11-26T01:15:28Z  INFO Listening on http://0.0.0.0:8080");
        hub.ingest_server_line("stdout", "2026-11-26T01:15:28Z  WARN JP masterdata absent");
        hub.ingest_server_line("stderr", "Error: failed to bind 0.0.0.0:8080: Address already in use");
        let (_, entries) = hub.snapshot();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].level, LogLevel::Info);
        assert_eq!(entries[1].level, LogLevel::Warn);
        assert_eq!(entries[2].level, LogLevel::Error);
        let tail = hub.recent_error_or_tail(LogSource::Server, 2);
        assert_eq!(tail.len(), 1);
        assert!(tail[0].contains("Address already in use"));
    }

    #[test]
    fn clears_individual_sources_without_touching_others() {
        let hub = RuntimeLogHub::new();
        hub.info(LogSource::Gui, "gui start");
        hub.warn(LogSource::Adb, "adb warning");
        hub.clear(Some(LogSource::Adb));
        let (_, entries) = hub.snapshot();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].source, LogSource::Gui);
    }
}
