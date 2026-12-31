use crate::pill::Pill;
use crate::app_state::RuntimeSnapshot;
use chrono::{Datelike as _, Utc};
use idolfestive_gamedata::{
    CUSTOM_DAILY_THEATER_ID_START, CustomDailyTheaterInput, CustomDailyTheaterSkit,
    DAILY_THEATER_SPEAKERS, DailyTheaterCustomSettings, DailyTheaterDialogueLine,
    DailyTheaterDisplayMode, parse_daily_theater_lines, serialize_daily_theater_lines,
    speaker_name_for_member,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IndexPath, Sizable as _, StyledExt as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    form::{Field, Form},
    h_flex,
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    notification::Notification,
    radio::RadioGroup,
    scroll::ScrollableElement as _,
    select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState},
    switch::Switch,

    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
struct LangOption {
    code: &'static str,
    label: SharedString,
}

impl SelectItem for LangOption {
    type Value = &'static str;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.code
    }
}

fn lang_options() -> Vec<LangOption> {
    vec![
        LangOption {
            code: "all",
            label: "All languages".into(),
        },
        LangOption {
            code: "en",
            label: "English (en)".into(),
        },
        LangOption {
            code: "ja",
            label: "Japanese (ja)".into(),
        },
    ]
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SpeakerOption {
    member_id: Option<i32>,
    label: SharedString,
}

impl SelectItem for SpeakerOption {
    type Value = Option<i32>;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.member_id
    }

    fn matches(&self, query: &str) -> bool {
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return true;
        }
        self.label.to_ascii_lowercase().contains(&q)
    }
}

fn speaker_options() -> Vec<SpeakerOption> {
    let mut out = Vec::with_capacity(DAILY_THEATER_SPEAKERS.len() + 1);
    out.push(SpeakerOption {
        member_id: None,
        label: "Narration (no speaker)".into(),
    });
    for &(id, name, _) in DAILY_THEATER_SPEAKERS {
        out.push(SpeakerOption {
            member_id: Some(id),
            label: format!("{} (#{:03})", name, id).into(),
        });
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SkitPickerOption {
    id: i32,
    label: SharedString,
    search_blob: String,
}

impl SelectItem for SkitPickerOption {
    type Value = i32;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.id
    }

    fn matches(&self, query: &str) -> bool {
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return true;
        }
        self.search_blob.contains(&q)
    }
}

fn parse_ymd(raw: &str) -> Option<(i32, i32, i32)> {
    let parts: Vec<&str> = raw.trim().split('-').collect();
    if parts.len() != 3 {
        return None;
    }
    let y = parts[0].parse::<i32>().ok()?;
    let m = parts[1].parse::<i32>().ok()?;
    let d = parts[2].parse::<i32>().ok()?;
    if !(2019..=2100).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some((y, m, d))
}

fn today_ymd_string() -> String {
    let now = Utc::now();
    format!("{:04}-{:02}-{:02}", now.year(), now.month(), now.day())
}

pub struct DailyTheaterView {
    snapshot: Option<Arc<RuntimeSnapshot>>,
    settings: DailyTheaterCustomSettings,
    skits: Vec<CustomDailyTheaterSkit>,
    editing_id: Option<i32>,

    // Schedule controls
    mode_idx: usize,
    pinned_select: Entity<SelectState<SearchableVec<SkitPickerOption>>>,
    selected_pinned_id: Option<i32>,
    include_official: bool,

    // Visual composer controls
    title_input: Entity<InputState>,
    date_input: Entity<InputState>,
    lang_select: Entity<SelectState<Vec<LangOption>>>,
    skit_enabled: bool,
    speaker_select: Entity<SelectState<SearchableVec<SpeakerOption>>>,
    line_input: Entity<InputState>,
    lines: Vec<DailyTheaterDialogueLine>,
    editing_line_ix: Option<usize>,
    line_edit_speaker: Entity<SelectState<SearchableVec<SpeakerOption>>>,
    line_edit_input: Entity<InputState>,
    show_raw_markup: bool,
    raw_markup_input: Entity<TextareaState>,
    _subscriptions: Vec<Subscription>,
}

impl DailyTheaterView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let pinned_select = cx.new(|cx| {
            SelectState::new(SearchableVec::new(Vec::new()), None, window, cx).searchable(true)
        });
        let pin_sub = cx.subscribe_in(
            &pinned_select,
            window,
            |this, _, event: &SelectEvent<SearchableVec<SkitPickerOption>>, _, cx| {
                if let SelectEvent::Confirm(Some(id)) = event {
                    this.selected_pinned_id = Some(*id);
                    cx.notify();
                }
            },
        );
        let title_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("e.g. Welcome to Our Private Server!")
        });
        let date_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("YYYY-MM-DD")
                .default_value(today_ymd_string())
        });
        let lang_select = cx.new(|cx| {
            SelectState::new(lang_options(), Some(IndexPath::new(0)), window, cx)
        });
        let speaker_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(speaker_options()),
                Some(IndexPath::new(1)),
                window,
                cx,
            )
            .searchable(true)
        });
        let line_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Type what the idol says, then press Enter or click Add line...")
        });
        let line_add_sub = cx.subscribe_in(
            &line_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.add_dialogue_line(window, cx);
                }
            },
        );
        let line_edit_speaker = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(speaker_options()),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
            .searchable(true)
        });
        let line_edit_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Edit dialogue line text...")
        });
        let line_edit_sub = cx.subscribe_in(
            &line_edit_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.save_edit_line(window, cx);
                }
            },
        );
        let raw_markup_input = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder(
                "Optional raw SIFAS markup (<:th_ch0202/>Hello!<:dt_line_end/>)...",
            )
        });

        Self {
            snapshot: None,
            settings: DailyTheaterCustomSettings::default(),
            skits: Vec::new(),
            editing_id: None,
            mode_idx: 0,
            pinned_select,
            selected_pinned_id: None,
            include_official: true,
            title_input,
            date_input,
            lang_select,
            skit_enabled: true,
            speaker_select,
            line_input,
            lines: Vec::new(),
            editing_line_ix: None,
            line_edit_speaker,
            line_edit_input,
            show_raw_markup: false,
            raw_markup_input,
            _subscriptions: vec![pin_sub, line_add_sub, line_edit_sub],
        }
    }

    pub fn custom_skit_count(&self) -> usize {
        self.skits.len()
    }

    pub fn official_skit_count(&self) -> usize {
        self.snapshot
            .as_ref()
            .and_then(|s| s.locales.serverdata.daily_theaters.get("en"))
            .map(std::collections::HashMap::len)
            .unwrap_or(0)
    }

    pub fn open_new_skit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reset_composer(window, cx);
    }

    pub fn set_snapshot(
        &mut self,
        snap: Option<Arc<RuntimeSnapshot>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.snapshot = snap;
        self.reload(true, window, cx);
    }

    fn rebuild_pin_picker_options(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.as_ref() else {
            return;
        };
        let mut choices: Vec<SkitPickerOption> = Vec::new();
        // Custom skits first so they're effortless to find.
        for s in &self.skits {
            let label = format!(
                "[Custom] #{} - {} ({:04}-{:02}-{:02})",
                s.daily_theater_id, s.title, s.year, s.month, s.day
            );
            let search_blob = label.to_ascii_lowercase();
            choices.push(SkitPickerOption {
                id: s.daily_theater_id,
                label: label.into(),
                search_blob,
            });
        }
        // Official skits sorted newest first.
        if let Some(official) = snap.locales.serverdata.daily_theaters.get("en") {
            let mut list: Vec<_> = official.values().collect();
            list.sort_by(|a, b| b.daily_theater_id.cmp(&a.daily_theater_id));
            for d in list {
                let label = format!(
                    "#{} - {} ({:04}-{:02}-{:02})",
                    d.daily_theater_id, d.title, d.year, d.month, d.day
                );
                let search_blob = label.to_ascii_lowercase();
                choices.push(SkitPickerOption {
                    id: d.daily_theater_id,
                    label: label.into(),
                    search_blob,
                });
            }
        }
        let target_id = self.selected_pinned_id;
        self.pinned_select.update(cx, |state, cx| {
            state.set_items(SearchableVec::new(choices), window, cx);
            if let Some(id) = target_id {
                state.set_selected_value(&id, window, cx);
            }
        });
    }

    pub fn reload(&mut self, sync_schedule_inputs: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.as_ref().cloned() else {
            self.skits.clear();
            return;
        };
        let store = &snap.locales.custom_daily_theater;
        if let Ok(settings) = store.get_settings() {
            self.settings = settings.clone();
            if sync_schedule_inputs {
                self.mode_idx = match settings.mode {
                    DailyTheaterDisplayMode::Latest => 0,
                    DailyTheaterDisplayMode::RotateDaily => 1,
                    DailyTheaterDisplayMode::Pinned => 2,
                };
                self.include_official = settings.include_official;
                self.selected_pinned_id = settings.pinned_id;
            }
        }
        if let Ok(skits) = store.list_skits() {
            self.skits = skits;
        }
        self.rebuild_pin_picker_options(window, cx);
        cx.notify();
    }

    fn save_schedule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.as_ref().cloned() else {
            return;
        };
        let mode = match self.mode_idx {
            1 => DailyTheaterDisplayMode::RotateDaily,
            2 => DailyTheaterDisplayMode::Pinned,
            _ => DailyTheaterDisplayMode::Latest,
        };
        let pinned_id = self
            .pinned_select
            .read(cx)
            .selected_value()
            .copied()
            .or(self.selected_pinned_id);

        match snap.locales.custom_daily_theater.save_settings(
            mode,
            pinned_id,
            true,
            self.include_official,
        ) {
            Ok(saved) => {
                self.selected_pinned_id = saved.pinned_id;
                self.settings = saved;
                window.push_notification(
                    Notification::success(format!(
                        "Home Daily Theater mode saved ({}).",
                        mode.label()
                    ))
                    .title("Schedule updated"),
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                window.push_notification(
                    Notification::warning(err.to_string()).title("Schedule update failed"),
                    cx,
                );
            }
        }
    }

    fn pin_skit(&mut self, id: i32, window: &mut Window, cx: &mut Context<Self>) {
        self.mode_idx = 2;
        self.selected_pinned_id = Some(id);
        self.pinned_select
            .update(cx, |s, cx| s.set_selected_value(&id, window, cx));
        self.save_schedule(window, cx);
    }

    fn sync_raw_from_lines(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let serialized = serialize_daily_theater_lines(&self.lines);
        self.raw_markup_input
            .update(cx, |s, cx| s.set_value(serialized, window, cx));
    }

    fn toggle_raw_markup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.show_raw_markup {
            // Leaving raw mode -> parse edited raw markup back into structured lines.
            let raw = self.raw_markup_input.read(cx).value().to_string();
            self.lines = parse_daily_theater_lines(&raw);
            self.editing_line_ix = None;
            self.show_raw_markup = false;
        } else {
            // Entering raw mode -> commit any open inline edit first, then sync textarea.
            if self.editing_line_ix.is_some() {
                let _ = self.save_edit_line(window, cx);
            }
            self.editing_line_ix = None;
            self.sync_raw_from_lines(window, cx);
            self.show_raw_markup = true;
        }
        cx.notify();
    }

    fn load_sample_skit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_id = None;
        self.editing_line_ix = None;
        self.skit_enabled = true;
        self.title_input.update(cx, |s, cx| {
            s.set_value("Welcome to the Clubroom!".to_string(), window, cx)
        });
        self.date_input
            .update(cx, |s, cx| s.set_value(today_ymd_string(), window, cx));
        self.lines = vec![
            DailyTheaterDialogueLine {
                speaker_id: Some(202),
                text: "Hehe, everyone made it to our private server clubroom!".to_string(),
            },
            DailyTheaterDialogueLine {
                speaker_id: Some(210),
                text: "All 1,244 original skits are safe in serverdata.db while custom skits live separately.".to_string(),
            },
            DailyTheaterDialogueLine {
                speaker_id: Some(209),
                text: "Rina-chan Board says, 'Happy Live Show!'".to_string(),
            },
        ];
        self.sync_raw_from_lines(window, cx);
        cx.notify();
    }

    fn reset_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_id = None;
        self.editing_line_ix = None;
        self.skit_enabled = true;
        self.lines.clear();
        self.show_raw_markup = false;
        self.title_input
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));
        self.date_input
            .update(cx, |s, cx| s.set_value(today_ymd_string(), window, cx));
        self.lang_select
            .update(cx, |s, cx| s.set_selected_value(&"all", window, cx));
        self.line_input
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));
        self.line_edit_input
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));
        self.raw_markup_input
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));
        cx.notify();
    }

    fn load_skit_for_edit(
        &mut self,
        skit: &CustomDailyTheaterSkit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editing_id = Some(skit.daily_theater_id);
        self.editing_line_ix = None;
        self.skit_enabled = skit.enabled;
        self.title_input
            .update(cx, |s, cx| s.set_value(skit.title.clone(), window, cx));
        self.date_input.update(cx, |s, cx| {
            s.set_value(
                format!("{:04}-{:02}-{:02}", skit.year, skit.month, skit.day),
                window,
                cx,
            )
        });
        let lang_code: &'static str = match skit.lang.as_str() {
            "en" => "en",
            "ja" => "ja",
            _ => "all",
        };
        self.lang_select
            .update(cx, |s, cx| s.set_selected_value(&lang_code, window, cx));
        self.lines = parse_daily_theater_lines(&skit.detail_text);
        self.raw_markup_input
            .update(cx, |s, cx| s.set_value(skit.detail_text.clone(), window, cx));
        cx.notify();
    }

    fn add_dialogue_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.line_input.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        let speaker_id = self
            .speaker_select
            .read(cx)
            .selected_value()
            .copied()
            .flatten();
        self.lines.push(DailyTheaterDialogueLine { speaker_id, text });
        self.sync_raw_from_lines(window, cx);
        self.line_input
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));
        cx.notify();
    }

    fn start_edit_line(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(line) = self.lines.get(ix).cloned() else {
            return;
        };
        self.editing_line_ix = Some(ix);
        self.line_edit_speaker.update(cx, |s, cx| {
            s.set_selected_value(&line.speaker_id, window, cx);
        });
        self.line_edit_input.update(cx, |s, cx| {
            s.set_value(line.text, window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    fn save_edit_line(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(ix) = self.editing_line_ix else {
            return false;
        };
        let text = self.line_edit_input.read(cx).value().trim().to_string();
        if text.is_empty() {
            window.push_notification(
                Notification::warning("Dialogue line cannot be empty. Click Remove to delete the line.")
                    .title("Empty dialogue line"),
                cx,
            );
            return false;
        }
        let speaker_id = self
            .line_edit_speaker
            .read(cx)
            .selected_value()
            .copied()
            .flatten();
        if let Some(target) = self.lines.get_mut(ix) {
            target.speaker_id = speaker_id;
            target.text = text;
        }
        self.editing_line_ix = None;
        self.sync_raw_from_lines(window, cx);
        cx.notify();
        true
    }

    fn cancel_edit_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_line_ix = None;
        self.line_edit_input
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));
        cx.notify();
    }

    fn move_line_up(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix > 0 && ix < self.lines.len() {
            self.lines.swap(ix - 1, ix);
            self.editing_line_ix = match self.editing_line_ix {
                Some(e) if e == ix => Some(ix - 1),
                Some(e) if e == ix - 1 => Some(ix),
                other => other,
            };
            self.sync_raw_from_lines(window, cx);
            cx.notify();
        }
    }

    fn move_line_down(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix + 1 < self.lines.len() {
            self.lines.swap(ix, ix + 1);
            self.editing_line_ix = match self.editing_line_ix {
                Some(e) if e == ix => Some(ix + 1),
                Some(e) if e == ix + 1 => Some(ix),
                other => other,
            };
            self.sync_raw_from_lines(window, cx);
            cx.notify();
        }
    }

    fn remove_line(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix < self.lines.len() {
            self.lines.remove(ix);
            self.editing_line_ix = match self.editing_line_ix {
                Some(e) if e == ix => None,
                Some(e) if e > ix => Some(e - 1),
                other => other,
            };
            self.sync_raw_from_lines(window, cx);
            cx.notify();
        }
    }

    fn save_skit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.as_ref().cloned() else {
            return;
        };
        if self.editing_line_ix.is_some()
            && !self.show_raw_markup
            && !self.save_edit_line(window, cx)
        {
            return;
        }
        // If user typed a line in the quick input without clicking Add line, include it gracefully.
        let pending_line = self.line_input.read(cx).value().trim().to_string();
        if !pending_line.is_empty() && !self.show_raw_markup {
            self.add_dialogue_line(window, cx);
        }

        let title = self.title_input.read(cx).value().to_string();
        let raw_date = self.date_input.read(cx).value().to_string();
        let Some((year, month, day)) = parse_ymd(&raw_date) else {
            window.push_notification(
                Notification::warning("Date must use YYYY-MM-DD format (for example 2026-12-02).")
                    .title("Invalid date"),
                cx,
            );
            return;
        };
        let lang = self
            .lang_select
            .read(cx)
            .selected_value()
            .copied()
            .unwrap_or("all")
            .to_string();
        let detail_text = if self.show_raw_markup {
            self.raw_markup_input.read(cx).value().to_string()
        } else {
            serialize_daily_theater_lines(&self.lines)
        };
        let input = CustomDailyTheaterInput {
            lang,
            year,
            month,
            day,
            title,
            detail_text,
            enabled: self.skit_enabled,
        };

        let res = match self.editing_id {
            Some(id) => snap.locales.custom_daily_theater.update_skit(id, &input),
            None => snap.locales.custom_daily_theater.create_skit(&input),
        };
        match res {
            Ok(saved) => {
                let verb = if self.editing_id.is_some() {
                    "Updated"
                } else {
                    "Created"
                };
                self.reset_composer(window, cx);
                self.reload(false, window, cx);
                window.push_notification(
                    Notification::success(format!(
                        "{} custom skit #{} ({}) in daily_theater_custom.db.",
                        verb, saved.daily_theater_id, saved.title
                    ))
                    .title("Custom skit saved"),
                    cx,
                );
            }
            Err(err) => {
                window.push_notification(
                    Notification::warning(err.to_string()).title("Skit save failed"),
                    cx,
                );
            }
        }
    }

    fn delete_skit(&mut self, id: i32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.as_ref().cloned() else {
            return;
        };
        match snap.locales.custom_daily_theater.delete_skit(id) {
            Ok(_) => {
                if self.editing_id == Some(id) {
                    self.reset_composer(window, cx);
                }
                self.reload(true, window, cx);
                window.push_notification(
                    Notification::info(format!(
                        "Deleted custom skit #{} from daily_theater_custom.db.",
                        id
                    ))
                    .title("Custom skit deleted"),
                    cx,
                );
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Delete failed"),
                    cx,
                );
            }
        }
    }
}

impl Render for DailyTheaterView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let compact = window.viewport_size().width < window.rem_size() * 76.0;
        let form_cols = if compact { 1 } else { 2 };

        let Some(snap) = self.snapshot.as_ref() else {
            return div().flex_1().into_any_element();
        };

        let today_skit = snap.locales.custom_daily_theater.resolve_today_skit(
            &snap.locales.serverdata,
            "en",
            Utc::now().timestamp(),
        );

        let schedule_card = v_flex()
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
                            .text_sm()
                            .font_semibold()
                            .text_color(theme.foreground)
                            .child("Home skit schedule"),
                    )
                    .when_some(today_skit, |el, today| {
                        let is_custom = today.daily_theater_id >= CUSTOM_DAILY_THEATER_ID_START;
                        el.child(
                            h_flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(theme.mono_font_family.clone())
                                        .text_color(theme.muted_foreground)
                                        .child(format!(
                                            "Today: #{} {}",
                                            today.daily_theater_id, today.title
                                        )),
                                )
                                .child(if is_custom {
                                    Pill::primary().small().child("Custom")
                                } else {
                                    Pill::secondary().small().child("Official")
                                }),
                        )
                    }),
            )
            .child(
                h_flex()
                    .min_w_0()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .gap_3()
                    .child(
                        if compact {
                            RadioGroup::vertical("dt-display-mode-radio")
                        } else {
                            RadioGroup::horizontal("dt-display-mode-radio")
                        }
                            .children(["Latest skit", "Rotate daily (JST)", "Pinned skit"])
                            .selected_index(Some(self.mode_idx))
                            .on_change(cx.listener(|this, ix: &usize, _, cx| {
                                this.mode_idx = *ix;
                                cx.notify();
                            })),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .items_center()
                            .gap_3()
                            .child(
                                Switch::new("dt-include-official-switch")
                                    .checked(self.include_official)
                                    .label("Include official archive")
                                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                        this.include_official = *checked;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("dt-save-schedule-btn")
                                    .outline()
                                    .small()
                                    .icon(IconName::Check)
                                    .label("Save schedule")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_schedule(window, cx);
                                    })),
                            ),
                    ),
            )
            .when(self.mode_idx == 2, |el| {
                el.child(
                    v_flex()
                        .min_w_0()
                        .pt_2()
                        .gap_1p5()
                        .border_t_1()
                        .border_color(theme.border)
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .text_color(theme.foreground)
                                .child("Pinned skit (search by title, date, or ID)"),
                        )
                        .child(
                            Select::new(&self.pinned_select)
                                .id("dt-pinned-skit-select")
                                .small()
                                .highlight_matches(true)
                                .search_placeholder("Search official or custom skits (e.g. Off We Go, 2023-06, 2000001)...")
                                .placeholder("Choose a skit to pin on Home..."),
                        ),
                )
            });

        let composer_card = v_flex()
            .min_w_0()
            .p_4()
            .gap_3p5()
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
                            .text_sm()
                            .font_semibold()
                            .text_color(theme.foreground)
                            .child(match self.editing_id {
                                Some(id) => format!("Edit custom skit #{}", id),
                                None => "Skit composer".to_string(),
                            }),
                    )
                    .child(
                        h_flex()
                            .gap_1p5()
                            .child(
                                Button::new("dt-load-sample-btn")
                                    .ghost()
                                    .xsmall()
                                    .label("Load sample")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.load_sample_skit(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("dt-toggle-raw-btn")
                                    .outline()
                                    .xsmall()
                                    .label(if self.show_raw_markup {
                                        "Visual editor"
                                    } else {
                                        "Raw markup"
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_raw_markup(window, cx);
                                    })),
                            )
                            .when(self.editing_id.is_some(), |el| {
                                el.child(
                                    Button::new("dt-cancel-edit-btn")
                                        .outline()
                                        .xsmall()
                                        .label("Cancel edit")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.reset_composer(window, cx);
                                        })),
                                )
                            }),
                    ),
            )
            .child(
                Form::new()
                    .label_layout(Axis::Vertical)
                    .columns(form_cols)
                    .child(
                        Field::new()
                            .label("Skit title")
                            .child(Input::new(&self.title_input).small()),
                    )
                    .child(
                        Field::new()
                            .label("Display date (YYYY-MM-DD)")
                            .child(Input::new(&self.date_input).small()),
                    )
                    .child(
                        Field::new().label("Language").child(
                            Select::new(&self.lang_select)
                                .id("dt-lang-select")
                                .small(),
                        ),
                    )
                    .child(
                        Field::new().label("Visibility").child(
                            Switch::new("dt-skit-enabled-switch")
                                .checked(self.skit_enabled)
                                .label(if self.skit_enabled {
                                    "Enabled in-game"
                                } else {
                                    "Hidden (draft)"
                                })
                                .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                    this.skit_enabled = *checked;
                                    cx.notify();
                                })),
                        ),
                    ),
            )
            .child(if self.show_raw_markup {
                v_flex()
                    .min_w_0()
                    .gap_1p5()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(theme.foreground)
                            .child("Raw SIFAS markup"),
                    )
                    .child(Textarea::new(&self.raw_markup_input).h_32())
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Format: <:th_ch0202/>Hello!<:dt_line_end/> (switch back to Visual editor to preview lines)."),
                    )
                    .into_any_element()
            } else {
                v_flex()
                    .min_w_0()
                    .gap_2p5()
                    .pt_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(theme.foreground)
                            .child(format!("Dialogue script ({} line(s))", self.lines.len())),
                    )
                    .child(
                        h_flex()
                            .min_w_0()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                div().w_56().child(
                                    Select::new(&self.speaker_select)
                                        .id("dt-speaker-select")
                                        .small()
                                        .highlight_matches(true)
                                        .search_placeholder("Filter idol name...")
                                        .placeholder("Choose speaker..."),
                                ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_48()
                                    .child(Input::new(&self.line_input).small()),
                            )
                            .child(
                                Button::new("dt-add-line-btn")
                                    .outline()
                                    .small()
                                    .icon(IconName::Plus)
                                    .label("Add line")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.add_dialogue_line(window, cx);
                                    })),
                            ),
                    )
                    .child(if self.lines.is_empty() {
                        div()
                            .px_3()
                            .py_3()
                            .rounded(theme.radius)
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.secondary)
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("No dialogue lines yet. Pick an idol above, type a line, and click Add line (or click Load sample).")
                            .into_any_element()
                    } else {
                        let line_count = self.lines.len();
                        let editing_line_ix = self.editing_line_ix;
                        v_flex()
                            .min_w_0()
                            .rounded(theme.radius)
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.secondary)
                            .children(self.lines.iter().enumerate().map(|(ix, line)| {
                                if editing_line_ix == Some(ix) {
                                    return v_flex()
                                        .id(("dt-script-line", ix))
                                        .min_w_0()
                                        .gap_2()
                                        .px_3()
                                        .py_2p5()
                                        .bg(theme.background)
                                        .when(ix + 1 < line_count, |el| {
                                            el.border_b_1().border_color(theme.border)
                                        })
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_semibold()
                                                .text_color(theme.foreground)
                                                .child(format!("Editing line {}", ix + 1)),
                                        )
                                        .child(
                                            h_flex()
                                                .min_w_0()
                                                .flex_wrap()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    div().w_56().child(
                                                        Select::new(&self.line_edit_speaker)
                                                            .id(("dt-line-edit-spk", ix))
                                                            .small()
                                                            .highlight_matches(true)
                                                            .search_placeholder("Filter idol name...")
                                                            .placeholder("Speaker..."),
                                                    ),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_48()
                                                        .child(
                                                            Input::new(&self.line_edit_input)
                                                                .small(),
                                                        ),
                                                )
                                                .child(
                                                    Button::new(("dt-line-save", ix))
                                                        .primary()
                                                        .xsmall()
                                                        .icon(IconName::Check)
                                                        .label("Save")
                                                        .on_click(cx.listener(
                                                            |this, _, window, cx| {
                                                                this.save_edit_line(window, cx);
                                                            },
                                                        )),
                                                )
                                                .child(
                                                    Button::new(("dt-line-cancel", ix))
                                                        .outline()
                                                        .xsmall()
                                                        .label("Cancel")
                                                        .on_click(cx.listener(
                                                            |this, _, window, cx| {
                                                                this.cancel_edit_line(window, cx);
                                                            },
                                                        )),
                                                ),
                                        )
                                        .into_any_element();
                                }

                                let speaker_label = match line.speaker_id {
                                    Some(mid) => speaker_name_for_member(mid).to_string(),
                                    None => "Narration".to_string(),
                                };
                                h_flex()
                                    .id(("dt-script-line", ix))
                                    .min_w_0()
                                    .justify_between()
                                    .items_center()
                                    .gap_2()
                                    .px_3()
                                    .py_2()
                                    .when(ix + 1 < line_count, |el| {
                                        el.border_b_1().border_color(theme.border)
                                    })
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
                                                    .child(speaker_label),
                                            )
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .text_color(theme.foreground)
                                                    .child(line.text.clone()),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .flex_shrink_0()
                                            .gap_1()
                                            .child(
                                                Button::new(("dt-line-edit", ix))
                                                    .outline()
                                                    .xsmall()
                                                    .label("Edit")
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.start_edit_line(ix, window, cx);
                                                        },
                                                    )),
                                            )
                                            .child(
                                                Button::new(("dt-line-up", ix))
                                                    .ghost()
                                                    .xsmall()
                                                    .disabled(ix == 0)
                                                    .label("Up")
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.move_line_up(ix, window, cx);
                                                        },
                                                    )),
                                            )
                                            .child(
                                                Button::new(("dt-line-down", ix))
                                                    .ghost()
                                                    .xsmall()
                                                    .disabled(ix + 1 >= line_count)
                                                    .label("Down")
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.move_line_down(ix, window, cx);
                                                        },
                                                    )),
                                            )
                                            .child(
                                                Button::new(("dt-line-rm", ix))
                                                    .ghost()
                                                    .xsmall()
                                                    .label("Remove")
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.remove_line(ix, window, cx);
                                                        },
                                                    )),
                                            ),
                                    )
                                    .into_any_element()
                            }))
                            .into_any_element()
                    })
                    .into_any_element()
            })
            .child(
                h_flex()
                    .pt_2()
                    .gap_2()
                    .child(
                        Button::new("dt-save-skit-btn")
                            .primary()
                            .small()
                            .icon(IconName::Check)
                            .label(match self.editing_id {
                                Some(id) => format!("Update skit #{}", id),
                                None => "Create custom skit".to_string(),
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_skit(window, cx);
                            })),
                    ),
            );

        let library_card = v_flex()
            .min_w_0()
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
                            .child("Saved custom skits"),
                    )
                    .child(
                        Pill::secondary()
                            .small()
                            .child(format!("{} in custom DB", self.skits.len())),
                    ),
            )
            .child(if self.skits.is_empty() {
                div()
                    .p_4()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("No custom skits stored in daily_theater_custom.db yet. Create one in the composer above.")
                    .into_any_element()
            } else {
                v_flex()
                    .min_w_0()
                    .gap_1p5()
                    .children(self.skits.iter().map(|skit| {
                        let id = skit.daily_theater_id;
                        let skit_clone = skit.clone();
                        let is_pinned = self.settings.mode == DailyTheaterDisplayMode::Pinned
                            && self.settings.pinned_id == Some(id);
                        h_flex()
                            .id(("dt-custom-row", id as usize))
                            .min_w_0()
                            .flex_wrap()
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .py_2()
                            .rounded(theme.radius)
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.background)
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_48()
                                    .gap_0p5()
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_medium()
                                                    .text_color(theme.foreground)
                                                    .truncate()
                                                    .child(skit.title.clone()),
                                            )
                                            .when(is_pinned, |el| {
                                                el.child(Pill::primary().small().child("Pinned"))
                                            })
                                            .child(if skit.enabled {
                                                Pill::success().small().child("Live")
                                            } else {
                                                Pill::secondary().small().child("Hidden")
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_family(theme.mono_font_family.clone())
                                            .text_color(theme.muted_foreground)
                                            .child(format!(
                                                "#{} | {:04}-{:02}-{:02} | {} | {} member(s)",
                                                id,
                                                skit.year,
                                                skit.month,
                                                skit.day,
                                                skit.lang,
                                                skit.members.len()
                                            )),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .flex_shrink_0()
                                    .gap_1p5()
                                    .child(
                                        Button::new(("dt-pin-btn", id as usize))
                                            .outline()
                                            .xsmall()
                                            .disabled(!skit.enabled || is_pinned)
                                            .label("Pin")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.pin_skit(id, window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new(("dt-edit-btn", id as usize))
                                            .outline()
                                            .xsmall()
                                            .label("Edit")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.load_skit_for_edit(&skit_clone, window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new(("dt-del-btn", id as usize))
                                            .danger()
                                            .xsmall()
                                            .label("Delete")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.delete_skit(id, window, cx);
                                            })),
                                    ),
                            )
                    }))
                    .into_any_element()
            });

        div()
            .id("daily-theater-scroll")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .min_w_0()
                    .gap_4()
                    .pb_6()
                    .child(schedule_card)
                    .child(composer_card)
                    .child(library_card),
            )
            .into_any_element()
    }
}
