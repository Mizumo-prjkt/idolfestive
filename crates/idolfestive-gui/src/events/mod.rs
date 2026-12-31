use crate::pill::Pill;
use crate::app_state::{LoadStatus, RuntimeSnapshot};
use crate::help_resources::format_commas;
use chrono::Utc;
use idolfestive_core::enums::{EVENT_TYPE1_MARATHON, EVENT_TYPE1_MINING};
use idolfestive_gamedata::EventSummary;
use idolfestive_userdata::{
    ActiveEventConfig, CustomGachaBannerConfig, CustomGachaPreset, EventLeaderboardEntry,
    EventPhase, custom_gacha_presets, format_unix_utc,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IndexPath, Sizable as _, StyledExt as _, WindowExt as _,
    alert::Alert,
    button::{Button, ButtonVariants as _},
    empty::{Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    notification::Notification,
    scroll::ScrollableElement as _,
    select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState},
    tab::{Tab, TabBar},
    tag::Tag,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
struct DurationPreset {
    key: &'static str,
    label: SharedString,
    detail: &'static str,
    live_secs: i64,
    result_secs: i64,
}

impl SelectItem for DurationPreset {
    type Value = &'static str;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.key
    }
}

fn duration_presets() -> Vec<DurationPreset> {
    idolfestive_userdata::events::EVENT_DURATIONS
        .iter()
        .map(|p| DurationPreset {
            key: p.key,
            label: p.label.into(),
            detail: p.detail,
            live_secs: p.live_secs,
            result_secs: p.result_secs,
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct BannerArtChoice {
    asset_key: &'static str,
    banner_kind: &'static str,
    label: SharedString,
}

impl SelectItem for BannerArtChoice {
    type Value = &'static str;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.asset_key
    }
}

fn banner_art_choices() -> Vec<BannerArtChoice> {
    vec![
        BannerArtChoice {
            asset_key: "@_c",
            banner_kind: "pickup",
            label: "Pick-Up Scouting".into(),
        },
        BannerArtChoice {
            asset_key: ">!G",
            banner_kind: "fes",
            label: "All-Stars Festival".into(),
        },
        BannerArtChoice {
            asset_key: "<1F",
            banner_kind: "party",
            label: "UR Rate-Up Party".into(),
        },
        BannerArtChoice {
            asset_key: "lc?",
            banner_kind: "custom",
            label: "Classic Scouting".into(),
        },
    ]
}

#[derive(Debug, Clone)]
struct CardOption {
    card_id: i32,
    rarity_label: &'static str,
    member_name: String,
    card_name: String,
    search_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LeaderboardEventOption {
    event_id: i32,
    label: SharedString,
    search_blob: String,
}

impl SelectItem for LeaderboardEventOption {
    type Value = i32;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.event_id
    }

    fn matches(&self, query: &str) -> bool {
        let q = query.trim().to_ascii_lowercase();
        q.is_empty() || self.search_blob.contains(&q)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EventsViewTab {
    Events,
    Leaderboard,
    Scouting,
}

impl EventsViewTab {
    fn from_ix(ix: usize) -> Self {
        match ix {
            1 => Self::Leaderboard,
            2 => Self::Scouting,
            _ => Self::Events,
        }
    }

    fn to_ix(self) -> usize {
        match self {
            Self::Events => 0,
            Self::Leaderboard => 1,
            Self::Scouting => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EventTypeFilter {
    All,
    Story,
    Exchange,
}

impl EventTypeFilter {
    fn from_ix(ix: usize) -> Self {
        match ix {
            1 => Self::Story,
            2 => Self::Exchange,
            _ => Self::All,
        }
    }

    fn to_ix(self) -> usize {
        match self {
            Self::All => 0,
            Self::Story => 1,
            Self::Exchange => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveConfirmAction {
    ResetProgress(i32),
    DistributeRewards(i32),
}

pub struct EventsPanel {
    snapshot: Option<Arc<RuntimeSnapshot>>,
    load_error: Option<String>,
    active_tab: EventsViewTab,
    active_event: Option<ActiveEventConfig>,
    /// Tracks the previous active-event state so Undo works both when switching between events
    /// (`Some(Some(prev))`) and when starting an event from Idle (`Some(None)` -> stop event).
    undo_state: Option<Option<ActiveEventConfig>>,
    active_participants: usize,
    active_scored_players: usize,
    event_counts_map: HashMap<i32, (usize, usize)>,
    leaderboard_event_id: Option<i32>,
    leaderboard_sort_voltage: bool,
    leaderboard_rows: Vec<EventLeaderboardEntry>,
    leaderboard_event_select: Entity<SelectState<SearchableVec<LeaderboardEventOption>>>,
    confirm_action: Option<ActiveConfirmAction>,
    catalog: Vec<EventSummary>,
    type_filter: EventTypeFilter,
    query: String,
    search_input: Entity<InputState>,
    duration_select: Entity<SelectState<Vec<DurationPreset>>>,
    // Limited Scouting Banner state
    custom_banners: Vec<CustomGachaBannerConfig>,
    card_options: Vec<CardOption>,
    banner_title_input: Entity<InputState>,
    banner_card_search_input: Entity<InputState>,
    banner_card_query: String,
    selected_banner_cards: Vec<i32>,
    banner_art_select: Entity<SelectState<Vec<BannerArtChoice>>>,
    banner_duration_select: Entity<SelectState<Vec<DurationPreset>>>,
    _subscriptions: Vec<Subscription>,
}

impl EventsPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search title, idol, or ID...")
        });
        let search_sub = cx.subscribe_in(&search_input, window, |this, state, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.query = state.read(cx).value().trim().to_ascii_lowercase();
                cx.notify();
            }
        });
        let duration_select = cx.new(|cx| {
            SelectState::new(duration_presets(), Some(IndexPath::new(0)), window, cx)
        });

        let banner_title_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("e.g. Weekend UR Pick-Up Scouting")
        });
        let banner_card_search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search UR/SR card name, idol, or ID...")
        });
        let card_search_sub =
            cx.subscribe_in(&banner_card_search_input, window, |this, state, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.banner_card_query = state.read(cx).value().trim().to_ascii_lowercase();
                    cx.notify();
                }
            });
        let banner_art_select = cx.new(|cx| {
            SelectState::new(banner_art_choices(), Some(IndexPath::new(0)), window, cx)
        });
        let banner_duration_select = cx.new(|cx| {
            SelectState::new(duration_presets(), Some(IndexPath::new(0)), window, cx)
        });
        let leaderboard_event_select = cx.new(|cx| {
            SelectState::new(SearchableVec::new(Vec::new()), None, window, cx).searchable(true)
        });
        let lb_sub = cx.subscribe_in(
            &leaderboard_event_select,
            window,
            |this, _, event: &SelectEvent<SearchableVec<LeaderboardEventOption>>, _window, cx| {
                if let SelectEvent::Confirm(Some(eid)) = event {
                    this.leaderboard_event_id = Some(*eid);
                    this.refresh_leaderboard(cx);
                    cx.notify();
                }
            },
        );

        Self {
            snapshot: None,
            load_error: None,
            active_tab: EventsViewTab::Events,
            active_event: None,
            undo_state: None,
            active_participants: 0,
            active_scored_players: 0,
            event_counts_map: HashMap::new(),
            leaderboard_event_id: None,
            leaderboard_sort_voltage: false,
            leaderboard_rows: Vec::new(),
            leaderboard_event_select,
            confirm_action: None,
            catalog: Vec::new(),
            type_filter: EventTypeFilter::All,
            query: String::new(),
            search_input,
            duration_select,
            custom_banners: Vec::new(),
            card_options: Vec::new(),
            banner_title_input,
            banner_card_search_input,
            banner_card_query: String::new(),
            selected_banner_cards: Vec::new(),
            banner_art_select,
            banner_duration_select,
            _subscriptions: vec![search_sub, card_search_sub, lb_sub],
        }
    }

    pub fn set_status(&mut self, status: &LoadStatus, window: &mut Window, cx: &mut Context<Self>) {
        match status {
            LoadStatus::Loaded(snap) => {
                self.snapshot = Some(snap.clone());
                self.load_error = None;
                self.reload_state(window, cx);
            }
            LoadStatus::Failed { message, .. } => {
                self.load_error = Some(message.clone());
                cx.notify();
            }
            LoadStatus::Loading { .. } => {
                cx.notify();
            }
        }
    }

    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reload_state(window, cx);
    }

    fn refresh_leaderboard(&mut self, _cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.as_ref() else {
            self.leaderboard_rows.clear();
            return;
        };
        let Some(eid) = self.leaderboard_event_id else {
            self.leaderboard_rows.clear();
            return;
        };
        self.leaderboard_rows = snap
            .userdata
            .list_event_leaderboard(eid, self.leaderboard_sort_voltage, 200)
            .unwrap_or_default();
    }

    fn open_event_leaderboard(
        &mut self,
        event_id: i32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.leaderboard_event_id = Some(event_id);
        self.leaderboard_event_select
            .update(cx, |sel, cx| sel.set_selected_value(&event_id, window, cx));
        self.refresh_leaderboard(cx);
        self.active_tab = EventsViewTab::Leaderboard;
        cx.notify();
    }

    fn reload_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.as_ref() else {
            return;
        };
        let locale = snap.locales.get(Some("en"));
        self.catalog = locale.serverdata.events.ordered_summaries(
            &locale.language,
            &locale.dictionary,
            &locale.masterdata,
        );
        self.active_event = snap.userdata.get_active_event().ok().flatten();
        if let Some(action) = self.confirm_action {
            let target_id = match action {
                ActiveConfirmAction::ResetProgress(id)
                | ActiveConfirmAction::DistributeRewards(id) => id,
            };
            if self.active_event.as_ref().map(|e| e.event_id) != Some(target_id) {
                self.confirm_action = None;
            }
        }
        self.event_counts_map = snap
            .userdata
            .list_event_participant_counts_map()
            .unwrap_or_default();
        self.active_participants = self
            .active_event
            .as_ref()
            .and_then(|ev| snap.userdata.count_event_participants(ev.event_id).ok())
            .unwrap_or(0);
        self.active_scored_players = self
            .active_event
            .as_ref()
            .and_then(|ev| {
                snap.userdata
                    .list_event_point_rankings(ev.event_id, 10_000)
                    .ok()
                    .map(|v| v.len())
            })
            .unwrap_or(0);
        let default_lb_id = self
            .active_event
            .as_ref()
            .map(|e| e.event_id)
            .or_else(|| {
                self.catalog
                    .iter()
                    .find(|s| self.event_counts_map.contains_key(&s.event_id))
                    .map(|s| s.event_id)
            })
            .or_else(|| self.catalog.first().map(|s| s.event_id));
        if self.leaderboard_event_id.is_none() {
            self.leaderboard_event_id = default_lb_id;
        }
        let lb_options: Vec<LeaderboardEventOption> = self
            .catalog
            .iter()
            .map(|s| {
                let is_act = self
                    .active_event
                    .as_ref()
                    .is_some_and(|e| e.event_id == s.event_id);
                let (part, scored) = self
                    .event_counts_map
                    .get(&s.event_id)
                    .copied()
                    .unwrap_or((0, 0));
                let prefix = if is_act { "[Live] " } else { "" };
                let suffix = if scored > 0 {
                    format!(" ({} scored)", scored)
                } else if part > 0 {
                    format!(" ({} entered)", part)
                } else {
                    String::new()
                };
                let label = format!("{prefix}#{} {}{suffix}", s.event_id, s.name);
                let search_blob = format!(
                    "{} {} {} {}",
                    s.event_id,
                    s.name,
                    s.type_label(),
                    s.featured_members.join(" ")
                )
                .to_ascii_lowercase();
                LeaderboardEventOption {
                    event_id: s.event_id,
                    label: label.into(),
                    search_blob,
                }
            })
            .collect();
        let selected_lb_id = self.leaderboard_event_id;
        self.leaderboard_event_select.update(cx, |sel, cx| {
            sel.set_items(SearchableVec::new(lb_options), window, cx);
            if let Some(eid) = selected_lb_id {
                sel.set_selected_value(&eid, window, cx);
            }
        });
        self.custom_banners = snap
            .userdata
            .list_custom_gacha_banners()
            .unwrap_or_default();

        if self.card_options.is_empty() {
            let mut opts: Vec<CardOption> = locale
                .masterdata
                .cards
                .values()
                .filter(|c| c.card_rarity_type >= 20)
                .map(|c| {
                    let rarity_label = if c.card_rarity_type >= 30 { "UR" } else { "SR" };
                    let member_name = locale
                        .masterdata
                        .members
                        .get(&c.member_m_id)
                        .map(|m| locale.dictionary.resolve(&m.name_key))
                        .unwrap_or_else(|| format!("Member #{}", c.member_m_id));
                    let raw_key = c.name_key(true);
                    let card_name = if raw_key.is_empty() {
                        format!("Card #{}", c.id)
                    } else {
                        locale.dictionary.resolve(raw_key)
                    };
                    let search_key = format!(
                        "{} {} {} {}",
                        c.id, rarity_label, member_name, card_name
                    )
                    .to_ascii_lowercase();
                    CardOption {
                        card_id: c.id,
                        rarity_label,
                        member_name,
                        card_name,
                        search_key,
                    }
                })
                .collect();
            opts.sort_by(|a, b| {
                let ra = if a.rarity_label == "UR" { 0 } else { 1 };
                let rb = if b.rarity_label == "UR" { 0 } else { 1 };
                ra.cmp(&rb).then_with(|| b.card_id.cmp(&a.card_id))
            });
            self.card_options = opts;
        }
        self.refresh_leaderboard(cx);
        cx.notify();
    }

    fn event_title(&self, event_id: i32) -> String {
        self.catalog
            .iter()
            .find(|s| s.event_id == event_id)
            .map(|s| s.name.clone())
            .unwrap_or_else(|| format!("Event #{}", event_id))
    }

    fn card_short_label(&self, card_id: i32) -> String {
        if let Some(opt) = self.card_options.iter().find(|c| c.card_id == card_id) {
            format!("{} {} ({})", opt.rarity_label, opt.member_name, opt.card_name)
        } else {
            format!("Card #{}", card_id)
        }
    }

    fn active_event_gacha_cards(&self, ev: &ActiveEventConfig) -> Vec<i32> {
        let Some(snap) = self.snapshot.as_ref() else {
            return Vec::new();
        };
        let locale = snap.locales.get(Some("en"));
        match ev.event_type {
            EVENT_TYPE1_MARATHON => locale
                .serverdata
                .events
                .marathons
                .get(&ev.event_id)
                .map(|m| {
                    m.bonus_popup_order_cards
                        .iter()
                        .filter(|b| b.is_gacha)
                        .map(|b| b.card_matser_id)
                        .collect()
                })
                .unwrap_or_default(),
            EVENT_TYPE1_MINING => locale
                .serverdata
                .events
                .minings
                .get(&ev.event_id)
                .map(|m| {
                    m.bonus_popup_order_cards
                        .iter()
                        .filter(|b| b.is_gacha)
                        .map(|b| b.card_matser_id)
                        .collect()
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    fn selected_duration(&self, cx: &Context<Self>) -> DurationPreset {
        let key = self
            .duration_select
            .read(cx)
            .selected_value()
            .copied()
            .unwrap_or("7d");
        duration_presets()
            .into_iter()
            .find(|p| p.key == key)
            .unwrap_or_else(|| duration_presets().remove(0))
    }

    fn selected_banner_duration(&self, cx: &Context<Self>) -> DurationPreset {
        let key = self
            .banner_duration_select
            .read(cx)
            .selected_value()
            .copied()
            .unwrap_or("7d");
        duration_presets()
            .into_iter()
            .find(|p| p.key == key)
            .unwrap_or_else(|| duration_presets().remove(0))
    }

    fn selected_banner_art(&self, cx: &Context<Self>) -> BannerArtChoice {
        let key = self
            .banner_art_select
            .read(cx)
            .selected_value()
            .copied()
            .unwrap_or("@_c");
        banner_art_choices()
            .into_iter()
            .find(|c| c.asset_key == key)
            .unwrap_or_else(|| banner_art_choices().remove(0))
    }

    fn start_event(&mut self, summary: EventSummary, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.clone() else {
            return;
        };
        let prev = self.active_event.clone();
        let preset = self.selected_duration(cx);
        let cfg = ActiveEventConfig::start_now(
            summary.event_id,
            summary.event_type,
            preset.live_secs,
            preset.result_secs,
        );
        match snap.userdata.set_active_event(&cfg) {
            Ok(()) => {
                let was_different = prev.as_ref().map(|p| p.event_id) != Some(summary.event_id);
                if was_different {
                    self.undo_state = Some(prev.clone());
                }
                self.confirm_action = None;
                self.reload_state(window, cx);
                let verb = if prev.is_some() { "Switched to" } else { "Started" };
                window.push_notification(
                    Notification::success(format!(
                        "{} \"{}\" ({}, {}) with Event Scouting Banner ON. Re-open Home in SIFAS to load it.",
                        verb, summary.name, preset.label, preset.detail
                    ))
                    .title("Live Event Updated"),
                    cx,
                );
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(format!("Could not start event: {}", err))
                        .title("Event Error"),
                    cx,
                );
            }
        }
    }

    fn toggle_active_event_gacha(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.clone() else {
            return;
        };
        let Some(mut ev) = self.active_event.clone() else {
            return;
        };
        ev.enable_event_gacha = !ev.enable_event_gacha;
        let enabled = ev.enable_event_gacha;
        match snap.userdata.set_active_event(&ev) {
            Ok(()) => {
                self.reload_state(window, cx);
                window.push_notification(
                    Notification::success(if enabled {
                        "Enabled automatic Event Pick-Up Scouting banner in /gacha/fetchGachaMenu."
                    } else {
                        "Disabled automatic Event Pick-Up Scouting banner for this event."
                    })
                    .title("Event Scouting Banner Updated"),
                    cx,
                );
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(format!("Could not update event banner setting: {}", err))
                        .title("Event Error"),
                    cx,
                );
            }
        }
    }

    fn distribute_active_rewards(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.clone() else {
            return;
        };
        let locale = snap.locales.get(Some("en"));
        match snap.userdata.distribute_active_event_ranking_rewards(&locale, true) {
            Ok(Some(summary)) => {
                self.confirm_action = None;
                self.reload_state(window, cx);
                let msg = if summary.already_distributed {
                    format!("Ranking rewards for \"{}\" were already distributed.", summary.event_name)
                } else if summary.rewarded_users == 0 {
                    format!(
                        "No scored players (> 0 EP) found for \"{}\". Clear a Live Show first to earn ranking rewards.",
                        summary.event_name
                    )
                } else {
                    format!(
                        "Delivered {} present(s) to {} ranked player(s) for \"{}\". Check Present Box in SIFAS.",
                        summary.total_presents_sent, summary.rewarded_users, summary.event_name
                    )
                };
                window.push_notification(
                    Notification::success(msg).title("Ranking Rewards Paid Out"),
                    cx,
                );
            }
            Ok(None) => {
                self.confirm_action = None;
                cx.notify();
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(format!("Could not distribute ranking rewards: {}", err))
                        .title("Payout Error"),
                    cx,
                );
            }
        }
    }

    fn undo_last_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.clone() else {
            return;
        };
        let Some(target) = self.undo_state.clone() else {
            return;
        };
        match target {
            Some(prev) => {
                let prev_title = self.event_title(prev.event_id);
                match snap.userdata.set_active_event(&prev) {
                    Ok(()) => {
                        self.undo_state = None;
                        self.confirm_action = None;
                        self.reload_state(window, cx);
                        window.push_notification(
                            Notification::success(format!(
                                "Restored \"{}\" (#{}).",
                                prev_title, prev.event_id
                            ))
                            .title("Previous Event Restored"),
                            cx,
                        );
                    }
                    Err(err) => {
                        window.push_notification(
                            Notification::error(format!(
                                "Could not restore previous event: {}",
                                err
                            ))
                            .title("Event Error"),
                            cx,
                        );
                    }
                }
            }
            None => {
                let stopped = self.active_event.clone();
                let stopped_title = stopped.as_ref().map(|e| self.event_title(e.event_id));
                match snap.userdata.clear_active_event() {
                    Ok(()) => {
                        self.undo_state = None;
                        self.confirm_action = None;
                        self.reload_state(window, cx);
                        let msg = match stopped_title {
                            Some(t) => format!("Undid start and stopped \"{}\".", t),
                            None => "Stopped active event.".to_string(),
                        };
                        window.push_notification(
                            Notification::success(msg).title("Event Undone"),
                            cx,
                        );
                    }
                    Err(err) => {
                        window.push_notification(
                            Notification::error(format!("Could not undo event: {}", err))
                                .title("Event Error"),
                            cx,
                        );
                    }
                }
            }
        }
    }

    fn stop_active_event(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.clone() else {
            return;
        };
        let prev = self.active_event.clone();
        let stopped_title = prev.as_ref().map(|e| self.event_title(e.event_id));
        match snap.userdata.clear_active_event() {
            Ok(()) => {
                self.undo_state = prev.map(Some);
                self.confirm_action = None;
                self.reload_state(window, cx);
                let msg = match stopped_title {
                    Some(t) => format!(
                        "Stopped \"{}\". Clients will clear the event banner on next Home reload.",
                        t
                    ),
                    None => "Stopped active event.".to_string(),
                };
                window.push_notification(
                    Notification::success(msg).title("Event Stopped"),
                    cx,
                );
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(format!("Could not stop event: {}", err))
                        .title("Event Error"),
                    cx,
                );
            }
        }
    }

    fn reset_active_progress(&mut self, event_id: i32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.clone() else {
            return;
        };
        let title = self.event_title(event_id);
        match snap.userdata.reset_event_progress(event_id) {
            Ok(cleared) => {
                self.confirm_action = None;
                self.reload_state(window, cx);
                window.push_notification(
                    Notification::success(format!(
                        "Cleared progress for {} participant(s) on \"{}\".",
                        cleared, title
                    ))
                    .title("Event Progress Reset"),
                    cx,
                );
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(format!("Could not reset event progress: {}", err))
                        .title("Reset Error"),
                    cx,
                );
            }
        }
    }

    fn launch_preset_banner(
        &mut self,
        preset: CustomGachaPreset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(snap) = self.snapshot.clone() else {
            return;
        };
        let dur = self.selected_banner_duration(cx);
        let now = Utc::now().timestamp();
        let banner = CustomGachaBannerConfig {
            gacha_master_id: 0,
            title: preset.title.to_string(),
            banner_kind: preset.banner_kind.to_string(),
            banner_image_asset: preset.banner_image_asset.to_string(),
            featured_card_ids: preset.featured_card_ids.to_vec(),
            start_at: now - 60,
            end_at: now + dur.live_secs,
            enabled: true,
        };
        match snap.userdata.upsert_custom_gacha_banner(banner) {
            Ok(saved) => {
                self.reload_state(window, cx);
                window.push_notification(
                    Notification::success(format!(
                        "Launched \"{}\" (#{}) for {}. Re-open Scouting in SIFAS to pull.",
                        saved.title, saved.gacha_master_id, dur.label
                    ))
                    .title("Limited Banner Live"),
                    cx,
                );
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(format!("Could not launch banner: {}", err))
                        .title("Banner Error"),
                    cx,
                );
            }
        }
    }

    fn create_custom_banner(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.clone() else {
            return;
        };
        let title = self.banner_title_input.read(cx).value().trim().to_string();
        if title.is_empty() {
            window.push_notification(
                Notification::warning("Enter a title for the custom Scouting banner first.")
                    .title("Title Required"),
                cx,
            );
            return;
        }
        if self.selected_banner_cards.is_empty() {
            window.push_notification(
                Notification::warning("Add at least 1 featured UR or SR card to rate-up.")
                    .title("Featured Card Required"),
                cx,
            );
            return;
        }
        let art = self.selected_banner_art(cx);
        let dur = self.selected_banner_duration(cx);
        let now = Utc::now().timestamp();
        let banner = CustomGachaBannerConfig {
            gacha_master_id: 0,
            title,
            banner_kind: art.banner_kind.to_string(),
            banner_image_asset: art.asset_key.to_string(),
            featured_card_ids: self.selected_banner_cards.clone(),
            start_at: now - 60,
            end_at: now + dur.live_secs,
            enabled: true,
        };
        match snap.userdata.upsert_custom_gacha_banner(banner) {
            Ok(saved) => {
                self.selected_banner_cards.clear();
                self.banner_card_query.clear();
                self.banner_title_input.update(cx, |s, cx| s.set_value("", window, cx));
                self.banner_card_search_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
                self.reload_state(window, cx);
                window.push_notification(
                    Notification::success(format!(
                        "Launched \"{}\" (#{}) for {}. Re-open Scouting in SIFAS.",
                        saved.title, saved.gacha_master_id, dur.label
                    ))
                    .title("Custom Banner Live"),
                    cx,
                );
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(format!("Could not save custom banner: {}", err))
                        .title("Banner Error"),
                    cx,
                );
            }
        }
    }

    fn toggle_custom_banner(
        &mut self,
        gacha_master_id: i32,
        next_enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(snap) = self.snapshot.clone() else {
            return;
        };
        if let Err(err) = snap
            .userdata
            .toggle_custom_gacha_banner(gacha_master_id, next_enabled)
        {
            window.push_notification(
                Notification::error(format!("Could not update banner: {}", err))
                    .title("Banner Error"),
                cx,
            );
            return;
        }
        self.reload_state(window, cx);
    }

    fn delete_custom_banner(
        &mut self,
        gacha_master_id: i32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(snap) = self.snapshot.clone() else {
            return;
        };
        if let Err(err) = snap.userdata.delete_custom_gacha_banner(gacha_master_id) {
            window.push_notification(
                Notification::error(format!("Could not remove banner: {}", err))
                    .title("Banner Error"),
                cx,
            );
            return;
        }
        self.reload_state(window, cx);
        window.push_notification(
            Notification::success(format!("Removed limited banner #{}.", gacha_master_id))
                .title("Banner Removed"),
            cx,
        );
    }

    fn clear_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.type_filter = EventTypeFilter::All;
        self.query.clear();
        self.search_input.update(cx, |state, cx| {
            state.set_value("", window, cx);
        });
        cx.notify();
    }
}

fn event_type_short_label(event_type: i32) -> &'static str {
    match event_type {
        EVENT_TYPE1_MARATHON => "Story",
        EVENT_TYPE1_MINING => "Exchange",
        _ => "Event",
    }
}

fn event_phase_tag(phase: EventPhase) -> Tag {
    match phase {
        EventPhase::Live => Pill::success().small().child(phase.label()),
        EventPhase::Result => Pill::info().small().child(phase.label()),
        EventPhase::Tally | EventPhase::Scheduled => Pill::warning().small().child(phase.label()),
        EventPhase::Ended => Pill::secondary().small().child(phase.label()),
    }
}

fn format_event_meta(item: &EventSummary) -> String {
    let stats = if item.event_type == EVENT_TYPE1_MARATHON {
        format!("{} point rewards", item.reward_count)
    } else {
        format!(
            "{} voltage songs, {} shop items",
            item.competition_songs, item.trade_product_count
        )
    };
    if item.featured_members.is_empty() {
        stats
    } else {
        format!("{}  ·  {}", item.featured_members.join(", "), stats)
    }
}

impl Render for EventsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let compact = window.viewport_size().width < window.rem_size() * 68.0;
        let now = Utc::now().timestamp();
        let query = self.query.as_str();

        let active_detail = self.active_event.as_ref().map(|ev| {
            let summary = self.catalog.iter().find(|s| s.event_id == ev.event_id).cloned();
            let title = summary
                .as_ref()
                .map(|s| s.name.clone())
                .unwrap_or_else(|| format!("Event #{}", ev.event_id));
            let featured = summary
                .as_ref()
                .map(|s| s.featured_members.clone())
                .unwrap_or_default();
            (ev.clone(), title, featured)
        });
        let has_active = active_detail.is_some();

        let active_auto_banner_count = self
            .active_event
            .as_ref()
            .filter(|ev| ev.enable_event_gacha && ev.is_playable_at(now))
            .map(|_| 1)
            .unwrap_or(0);
        let active_custom_banner_count = self
            .custom_banners
            .iter()
            .filter(|b| b.is_active_at(now))
            .count();
        let total_live_banners = active_auto_banner_count + active_custom_banner_count;

        let header_actions: AnyElement = if compact {
            let entity = cx.entity().downgrade();
            Button::new("events-actions-dropdown")
                .outline()
                .small()
                .icon(IconName::Ellipsis)
                .label("Actions")
                .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                    let e_ref = entity.clone();
                    menu = menu.item(
                        PopupMenuItem::new("Refresh")
                            .icon(Icon::new(IconName::RefreshCw))
                            .on_click(move |_, window, cx| {
                                let _ = e_ref.update(cx, |panel, cx| {
                                    panel.refresh(window, cx);
                                });
                            }),
                    );
                    if has_active {
                        let e_stop = entity.clone();
                        menu = menu.separator().item(
                            PopupMenuItem::new("Stop Event")
                                .icon(Icon::new(IconName::Square))
                                .on_click(move |_, window, cx| {
                                    let _ = e_stop.update(cx, |panel, cx| {
                                        panel.stop_active_event(window, cx);
                                    });
                                }),
                        );
                    }
                    menu
                })
                .into_any_element()
        } else {
            h_flex()
                .flex_shrink_0()
                .gap_2()
                .items_center()
                .child(
                    Button::new("events-refresh-btn")
                        .outline()
                        .small()
                        .icon(IconName::RefreshCw)
                        .label("Refresh")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.refresh(window, cx);
                        })),
                )
                .when(has_active, |row| {
                    row.child(
                        Button::new("events-stop-btn")
                            .danger()
                            .small()
                            .icon(IconName::Square)
                            .label("Stop Event")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.stop_active_event(window, cx);
                            })),
                    )
                })
                .into_any_element()
        };

        let body: AnyElement = match self.active_tab {
            EventsViewTab::Events => {
                let story_count = self
                    .catalog
                    .iter()
                    .filter(|e| e.event_type == EVENT_TYPE1_MARATHON)
                    .count();
                let exchange_count = self
                    .catalog
                    .iter()
                    .filter(|e| e.event_type == EVENT_TYPE1_MINING)
                    .count();

                let filtered: Vec<EventSummary> = self
                    .catalog
                    .iter()
                    .filter(|e| match self.type_filter {
                        EventTypeFilter::All => true,
                        EventTypeFilter::Story => e.event_type == EVENT_TYPE1_MARATHON,
                        EventTypeFilter::Exchange => e.event_type == EVENT_TYPE1_MINING,
                    })
                    .filter(|e| {
                        if query.is_empty() {
                            true
                        } else {
                            e.name.to_ascii_lowercase().contains(query)
                                || e.event_id.to_string().contains(query)
                                || e.type_label().to_ascii_lowercase().contains(query)
                                || e.featured_members
                                    .iter()
                                    .any(|m| m.to_ascii_lowercase().contains(query))
                        }
                    })
                    .cloned()
                    .collect();

                let has_filter = self.type_filter != EventTypeFilter::All || !query.is_empty();
                let undo_action_label: Option<String> = match self.undo_state.as_ref() {
                    Some(Some(prev)) => {
                        let name = self.event_title(prev.event_id);
                        Some(if has_active {
                            format!("Switch back to {}", name)
                        } else {
                            format!("Restore {}", name)
                        })
                    }
                    _ => None,
                };

                let status_strip = match active_detail {
                    Some((ev, title, featured)) => {
                        let phase = ev.phase_at(now);
                        let eid = ev.event_id;
                        let remaining = ev.remaining_label_at(now);
                        let title_for_confirm = title.clone();
                        let gacha_enabled = ev.enable_event_gacha;
                        let rewards_paid = ev.rewards_distributed;

                        let action_footer: AnyElement = match self.confirm_action {
                            Some(ActiveConfirmAction::ResetProgress(cid)) if cid == eid => h_flex()
                                .w_full()
                                .min_w_0()
                                .flex_wrap()
                                .justify_between()
                                .items_center()
                                .gap_2()
                                .pt_2()
                                .border_t_1()
                                .border_color(theme.border)
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.foreground)
                                        .child(format!(
                                            "Reset all player progress for \"{}\"? Scores and reward claims will be cleared.",
                                            title_for_confirm
                                        )),
                                )
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            Button::new("events-reset-cancel-btn")
                                                .ghost()
                                                .small()
                                                .label("Cancel")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.confirm_action = None;
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new("events-reset-confirm-btn")
                                                .danger()
                                                .small()
                                                .icon(IconName::RotateCcw)
                                                .label("Reset Progress")
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.reset_active_progress(eid, window, cx);
                                                })),
                                        ),
                                )
                                .into_any_element(),
                            Some(ActiveConfirmAction::DistributeRewards(cid)) if cid == eid => {
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .flex_wrap()
                                    .justify_between()
                                    .items_center()
                                    .gap_2()
                                    .pt_2()
                                    .border_t_1()
                                    .border_color(theme.border)
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.foreground)
                                            .child(format!(
                                                "Deliver ranking rewards (Event UR & rank prizes) to {} scored player(s) for \"{}\"?",
                                                self.active_scored_players, title_for_confirm
                                            )),
                                    )
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .items_center()
                                            .child(
                                                Button::new("events-payout-cancel-btn")
                                                    .ghost()
                                                    .small()
                                                    .label("Cancel")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.confirm_action = None;
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                Button::new("events-payout-confirm-btn")
                                                    .primary()
                                                    .small()
                                                    .icon(IconName::Gift)
                                                    .label("Confirm Payout")
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.distribute_active_rewards(window, cx);
                                                    })),
                                            ),
                                    )
                                    .into_any_element()
                            }
                            _ => h_flex()
                                .w_full()
                                .min_w_0()
                                .flex_wrap()
                                .justify_between()
                                .items_center()
                                .gap_2()
                                .pt_1()
                                .child(
                                    h_flex()
                                        .flex_wrap()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            Button::new("events-card-stop-btn")
                                                .danger()
                                                .small()
                                                .icon(IconName::Square)
                                                .label("Stop Event")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.stop_active_event(window, cx);
                                                })),
                                        )
                                        .child(
                                            Button::new("events-view-lb-btn")
                                                .outline()
                                                .small()
                                                .icon(IconName::Activity)
                                                .label("Leaderboard")
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.open_event_leaderboard(eid, window, cx);
                                                })),
                                        )
                                        .child(
                                            Button::new("events-toggle-gacha-btn")
                                                .outline()
                                                .small()
                                                .icon(IconName::Zap)
                                                .label(if gacha_enabled {
                                                    "Event Banner: On"
                                                } else {
                                                    "Event Banner: Off"
                                                })
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.toggle_active_event_gacha(window, cx);
                                                })),
                                        )
                                        .when(!rewards_paid, |row| {
                                            row.child(
                                                Button::new("events-payout-btn")
                                                    .outline()
                                                    .small()
                                                    .icon(IconName::Gift)
                                                    .label("Pay Out Rewards")
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.confirm_action = Some(
                                                            ActiveConfirmAction::DistributeRewards(
                                                                eid,
                                                            ),
                                                        );
                                                        cx.notify();
                                                    })),
                                            )
                                        })
                                        .child(
                                            Button::new("events-reset-progress-btn")
                                                .outline()
                                                .small()
                                                .icon(IconName::RotateCcw)
                                                .label("Reset Progress")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.confirm_action = Some(
                                                        ActiveConfirmAction::ResetProgress(eid),
                                                    );
                                                    cx.notify();
                                                })),
                                        )
                                        .when_some(undo_action_label.clone(), |row, undo_lbl| {
                                            row.child(
                                                Button::new("events-undo-switch-btn")
                                                    .outline()
                                                    .small()
                                                    .icon(IconName::Undo)
                                                    .label(undo_lbl)
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.undo_last_change(window, cx);
                                                    })),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("Applies on next Home or Scouting reload"),
                                )
                                .into_any_element(),
                        };

                        v_flex()
                            .w_full()
                            .min_w_0()
                            .flex_shrink_0()
                            .p_4()
                            .gap_2p5()
                            .rounded(theme.radius_lg)
                            .bg(theme.group_box)
                            .border_1()
                            .border_color(theme.border)
                            .child(
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .flex_wrap()
                                    .justify_between()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        h_flex()
                                            .min_w_0()
                                            .flex_wrap()
                                            .items_center()
                                            .gap_2()
                                            .child(event_phase_tag(phase))
                                            .child(
                                                div()
                                                    .text_base()
                                                    .font_semibold()
                                                    .text_color(theme.foreground)
                                                    .child(title),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_family(theme.mono_font_family.clone())
                                                    .text_color(theme.muted_foreground)
                                                    .child(format!("#{}", ev.event_id)),
                                            )
                                            .child(
                                                Pill::secondary()
                                                    .small()
                                                    .child(event_type_short_label(ev.event_type)),
                                            )
                                            .when(rewards_paid, |row| {
                                                row.child(Pill::info().small().child("Rewards Paid"))
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_family(theme.mono_font_family.clone())
                                            .font_medium()
                                            .text_color(theme.foreground)
                                            .child(remaining),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .flex_wrap()
                                    .gap_x_5()
                                    .gap_y_1()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .when(!featured.is_empty(), |row| {
                                        row.child(format!("Featured: {}", featured.join(", ")))
                                    })
                                    .child(format!(
                                        "Participants: {} ({} scored)",
                                        self.active_participants, self.active_scored_players
                                    ))
                                    .child(format!(
                                        "Points close: {}",
                                        format_unix_utc(ev.expired_at)
                                    ))
                                    .child(format!("Ends: {}", format_unix_utc(ev.end_at))),
                            )
                            .child(action_footer)
                            .into_any_element()
                    }
                    None => h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .flex_wrap()
                        .justify_between()
                        .items_center()
                        .gap_3()
                        .px_4()
                        .py_3()
                        .rounded(theme.radius_lg)
                        .bg(theme.group_box)
                        .border_1()
                        .border_color(theme.border)
                        .child(
                            h_flex()
                                .min_w_0()
                                .flex_wrap()
                                .items_center()
                                .gap_2p5()
                                .child(Pill::secondary().small().child("Idle"))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_medium()
                                        .text_color(theme.foreground)
                                        .child("No event running"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("Start any Story or Exchange event below to activate it with its matching Event Scouting banner."),
                                ),
                        )
                        .when_some(undo_action_label, |row, restore_lbl| {
                            row.child(
                                Button::new("events-restore-stopped-btn")
                                    .outline()
                                    .small()
                                    .icon(IconName::Undo)
                                    .label(restore_lbl)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.undo_last_change(window, cx);
                                    })),
                            )
                        })
                        .into_any_element(),
                };

                let catalog_count_label = if has_filter {
                    format!("Showing {} of {} events", filtered.len(), self.catalog.len())
                } else {
                    format!("{} official events", self.catalog.len())
                };

                let catalog_body = if filtered.is_empty() {
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .items_center()
                        .justify_center()
                        .p_6()
                        .child(
                            Empty::new().header(
                                EmptyHeader::new()
                                    .media(
                                        EmptyMedia::new()
                                            .with_variant(EmptyMediaVariant::Icon)
                                            .child(Icon::new(IconName::Gift)),
                                    )
                                    .title(EmptyTitle::new().child("No matching events"))
                                    .description(EmptyDescription::new().child(
                                        if self.catalog.is_empty() {
                                            "Could not find event definition files in your configured assets/event directory."
                                        } else {
                                            "Try a different event title, idol name, ID, or clear the active filter."
                                        },
                                    )),
                            ),
                        )
                        .into_any_element()
                } else {
                    let active_id = self.active_event.as_ref().map(|e| e.event_id);
                    let action_verb = if has_active { "Switch" } else { "Start" };
                    v_flex()
                        .id("events-catalog-scroll")
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .children(filtered.into_iter().enumerate().map(|(idx, item)| {
                            let is_active = active_id == Some(item.event_id);
                            let meta_line = format_event_meta(&item);
                            let item_for_click = item.clone();
                            let lb_eid = item.event_id;
                            let (ev_part, ev_scored) = self
                                .event_counts_map
                                .get(&item.event_id)
                                .copied()
                                .unwrap_or((0, 0));
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .px_4()
                                .py_2p5()
                                .justify_between()
                                .items_center()
                                .gap_3()
                                .when(idx > 0, |row| row.border_t_1().border_color(theme.border))
                                .when(is_active, |row| row.bg(theme.list_active))
                                .when(!is_active, |row| row.hover(|s| s.bg(theme.list_hover)))
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_3()
                                        .min_w_0()
                                        .flex_1()
                                        .child(
                                            div()
                                                .w(px(54.))
                                                .flex_shrink_0()
                                                .text_xs()
                                                .font_family(theme.mono_font_family.clone())
                                                .text_color(theme.muted_foreground)
                                                .child(format!("#{}", item.event_id)),
                                        )
                                        .child(
                                            v_flex()
                                                .flex_1()
                                                .min_w_0()
                                                .gap_0p5()
                                                .child(
                                                    div()
                                                        .min_w_0()
                                                        .text_sm()
                                                        .font_medium()
                                                        .text_color(theme.foreground)
                                                        .truncate()
                                                        .child(item.name.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .min_w_0()
                                                        .text_xs()
                                                        .text_color(theme.muted_foreground)
                                                        .truncate()
                                                        .child(meta_line),
                                                ),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .flex_shrink_0()
                                        .items_center()
                                        .gap_2()
                                        .when(ev_scored > 0 || ev_part > 0, |row| {
                                            row.child(Pill::info().small().child(if ev_scored > 0 {
                                                format!("{} scored", ev_scored)
                                            } else {
                                                format!("{} entered", ev_part)
                                            }))
                                        })
                                        .child(
                                            Button::new(("lb-event-row", item.event_id as usize))
                                                .ghost()
                                                .xsmall()
                                                .icon(IconName::Activity)
                                                .label("Scores")
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.open_event_leaderboard(lb_eid, window, cx);
                                                })),
                                        )
                                        .child(
                                            Pill::secondary()
                                                .small()
                                                .child(event_type_short_label(item.event_type)),
                                        )
                                        .child(if is_active {
                                            Pill::success()
                                                .small()
                                                .child("Active")
                                                .into_any_element()
                                        } else {
                                            Button::new(("start-event", item.event_id as usize))
                                                .outline()
                                                .small()
                                                .icon(IconName::Play)
                                                .label(action_verb)
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.start_event(
                                                            item_for_click.clone(),
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                ))
                                                .into_any_element()
                                        }),
                                )
                        }))
                        .into_any_element()
                };

                v_flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .gap_4()
                    .child(status_strip)
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .flex_shrink_0()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                TabBar::new("events-type-tabs")
                                    .segmented()
                                    .selected_index(self.type_filter.to_ix())
                                    .on_click(cx.listener(|this, ix, _, cx| {
                                        this.type_filter = EventTypeFilter::from_ix(*ix);
                                        cx.notify();
                                    }))
                                    .child(Tab::new().label(format!("All ({})", self.catalog.len())))
                                    .child(Tab::new().label(format!("Story ({})", story_count)))
                                    .child(
                                        Tab::new().label(format!("Exchange ({})", exchange_count)),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_3()
                                    .when(compact, |row| row.w_full())
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_medium()
                                                    .text_color(theme.muted_foreground)
                                                    .child("Run length"),
                                            )
                                            .child(
                                                div()
                                                    .w(px(140.))
                                                    .child(Select::new(&self.duration_select).small()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .when(compact, |d| d.flex_1().min_w(px(180.)))
                                            .when(!compact, |d| d.w(px(230.)))
                                            .child(
                                                Input::new(&self.search_input)
                                                    .small()
                                                    .prefix(Icon::new(IconName::Search))
                                                    .cleanable(true),
                                            ),
                                    ),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .rounded(theme.radius_lg)
                            .bg(theme.group_box)
                            .border_1()
                            .border_color(theme.border)
                            .child(
                                h_flex()
                                    .w_full()
                                    .flex_shrink_0()
                                    .px_4()
                                    .py_2()
                                    .justify_between()
                                    .items_center()
                                    .border_b_1()
                                    .border_color(theme.border)
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_medium()
                                            .text_color(theme.muted_foreground)
                                            .child(catalog_count_label),
                                    )
                                    .when(has_filter, |bar| {
                                        bar.child(
                                            Button::new("events-clear-filter-btn")
                                                .ghost()
                                                .xsmall()
                                                .label("Clear filters")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.clear_filters(window, cx);
                                                })),
                                        )
                                    }),
                            )
                            .child(catalog_body),
                    )
                    .into_any_element()
            }
            EventsViewTab::Leaderboard => {
                let selected_id = self.leaderboard_event_id.unwrap_or(0);
                let selected_summary = self
                    .catalog
                    .iter()
                    .find(|s| s.event_id == selected_id)
                    .cloned();
                let selected_title = selected_summary
                    .as_ref()
                    .map(|s| s.name.clone())
                    .unwrap_or_else(|| format!("Event #{}", selected_id));
                let is_selected_active = self
                    .active_event
                    .as_ref()
                    .is_some_and(|ev| ev.event_id == selected_id);
                let (part_count, scored_count) = self
                    .event_counts_map
                    .get(&selected_id)
                    .copied()
                    .unwrap_or((self.leaderboard_rows.len(), 0));
                let top_points = self
                    .leaderboard_rows
                    .iter()
                    .map(|r| r.event_point)
                    .max()
                    .unwrap_or(0);
                let top_voltage = self
                    .leaderboard_rows
                    .iter()
                    .map(|r| r.voltage_point)
                    .max()
                    .unwrap_or(0);

                let table_body: AnyElement = if self.leaderboard_rows.is_empty() {
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .items_center()
                        .justify_center()
                        .p_8()
                        .child(
                            Empty::new().header(
                                EmptyHeader::new()
                                    .media(
                                        EmptyMedia::new()
                                            .with_variant(EmptyMediaVariant::Icon)
                                            .child(Icon::new(IconName::Activity)),
                                    )
                                    .title(EmptyTitle::new().child("No scores recorded yet"))
                                    .description(EmptyDescription::new().child(
                                        "No players have participated in this event yet. Activate the event and clear any Live Show in SIFAS to record event points.",
                                    )),
                            ),
                        )
                        .into_any_element()
                } else {
                    let mut prev_metric: Option<i32> = None;
                    let mut current_rank = 0i32;
                    let rows: Vec<AnyElement> = self
                        .leaderboard_rows
                        .iter()
                        .enumerate()
                        .map(|(ix, entry)| {
                            let metric = if self.leaderboard_sort_voltage {
                                entry.voltage_point
                            } else {
                                entry.event_point
                            };
                            if prev_metric != Some(metric) {
                                current_rank = (ix + 1) as i32;
                                prev_metric = Some(metric);
                            }
                            let rank_tag = match current_rank {
                                1 => Pill::success().small().child("#1"),
                                2 | 3 => Pill::info().small().child(format!("#{current_rank}")),
                                _ => Pill::secondary().small().child(format!("#{current_rank}")),
                            };
                            h_flex()
                                .id(("event-lb-row", ix))
                                .w_full()
                                .min_w_0()
                                .px_4()
                                .py_2p5()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .when(ix > 0, |r| r.border_t_1().border_color(theme.border))
                                .hover(|s| s.bg(theme.list_hover))
                                .child(
                                    h_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .items_center()
                                        .gap_3()
                                        .child(div().w(px(54.)).flex_shrink_0().child(rank_tag))
                                        .child(
                                            v_flex()
                                                .flex_1()
                                                .min_w_0()
                                                .gap_0p5()
                                                .child(
                                                    h_flex()
                                                        .min_w_0()
                                                        .items_center()
                                                        .gap_2()
                                                        .child(
                                                            div()
                                                                .min_w_0()
                                                                .text_sm()
                                                                .font_semibold()
                                                                .text_color(theme.foreground)
                                                                .truncate()
                                                                .child(entry.player_name.clone()),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_shrink_0()
                                                                .text_xs()
                                                                .font_family(
                                                                    theme.mono_font_family.clone(),
                                                                )
                                                                .text_color(theme.muted_foreground)
                                                                .child(format!(
                                                                    "#{} · Rank {}",
                                                                    entry.user_id, entry.player_rank
                                                                )),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(theme.muted_foreground)
                                                        .child(format!(
                                                            "Story Ch. {}  ·  Updated {}",
                                                            entry.read_story_number,
                                                            format_unix_utc(entry.updated_at)
                                                        )),
                                                ),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .flex_shrink_0()
                                        .items_center()
                                        .gap_4()
                                        .child(
                                            v_flex()
                                                .items_end()
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_semibold()
                                                        .font_family(
                                                            theme.mono_font_family.clone(),
                                                        )
                                                        .text_color(theme.foreground)
                                                        .child(format!(
                                                            "{} pts",
                                                            format_commas(entry.event_point)
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(theme.muted_foreground)
                                                        .child("Event Points"),
                                                ),
                                        )
                                        .child(
                                            v_flex()
                                                .items_end()
                                                .w(px(110.))
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_medium()
                                                        .font_family(
                                                            theme.mono_font_family.clone(),
                                                        )
                                                        .text_color(theme.foreground)
                                                        .child(if entry.voltage_point > 0 {
                                                            format_commas(entry.voltage_point)
                                                        } else {
                                                            "-".to_string()
                                                        }),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(theme.muted_foreground)
                                                        .child("Voltage"),
                                                ),
                                        ),
                                )
                                .into_any_element()
                        })
                        .collect();

                    v_flex()
                        .id("events-leaderboard-scroll")
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .children(rows)
                        .into_any_element()
                };

                v_flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .gap_4()
                    .child(
                        v_flex()
                            .w_full()
                            .min_w_0()
                            .flex_shrink_0()
                            .p_4()
                            .gap_3()
                            .rounded(theme.radius_lg)
                            .bg(theme.group_box)
                            .border_1()
                            .border_color(theme.border)
                            .child(
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .flex_wrap()
                                    .justify_between()
                                    .items_center()
                                    .gap_3()
                                    .child(
                                        h_flex()
                                            .flex_1()
                                            .min_w(px(240.))
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_semibold()
                                                    .text_color(theme.foreground)
                                                    .child("Event"),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .max_w(px(460.))
                                                    .child(
                                                        Select::new(&self.leaderboard_event_select)
                                                            .id("events-lb-select")
                                                            .small()
                                                            .highlight_matches(true)
                                                            .search_placeholder(
                                                                "Search event title, idol, or ID...",
                                                            )
                                                            .placeholder("Choose an event..."),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        TabBar::new("events-lb-sort-tabs")
                                            .segmented()
                                            .small()
                                            .selected_index(usize::from(self.leaderboard_sort_voltage))
                                            .on_click(cx.listener(|this, ix, _, cx| {
                                                this.leaderboard_sort_voltage = *ix == 1;
                                                this.refresh_leaderboard(cx);
                                                cx.notify();
                                            }))
                                            .child(Tab::new().label("Event Points"))
                                            .child(Tab::new().label("Voltage Score")),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_x_5()
                                    .gap_y_1()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap_1p5()
                                            .when(is_selected_active, |r| {
                                                r.child(Pill::success().small().child("Live"))
                                            })
                                            .child(
                                                div()
                                                    .font_semibold()
                                                    .text_color(theme.foreground)
                                                    .child(selected_title),
                                            ),
                                    )
                                    .child(format!(
                                        "Participants: {} ({} scored)",
                                        part_count, scored_count
                                    ))
                                    .when(top_points > 0, |r| {
                                        r.child(format!("Top Points: {}", format_commas(top_points)))
                                    })
                                    .when(top_voltage > 0, |r| {
                                        r.child(format!(
                                            "Top Voltage: {}",
                                            format_commas(top_voltage)
                                        ))
                                    }),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .rounded(theme.radius_lg)
                            .bg(theme.group_box)
                            .border_1()
                            .border_color(theme.border)
                            .child(
                                h_flex()
                                    .w_full()
                                    .flex_shrink_0()
                                    .px_4()
                                    .py_2()
                                    .justify_between()
                                    .items_center()
                                    .border_b_1()
                                    .border_color(theme.border)
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_medium()
                                            .text_color(theme.muted_foreground)
                                            .child(format!(
                                                "Showing {} ranked player(s)",
                                                self.leaderboard_rows.len()
                                            )),
                                    ),
                            )
                            .child(table_body),
                    )
                    .into_any_element()
            }
            EventsViewTab::Scouting => {
                // 1. Auto Event Banner Card
                let auto_banner_card = match active_detail {
                    Some((ev, ev_title, _)) => {
                        let gacha_cards = self.active_event_gacha_cards(&ev);
                        let card_names: Vec<String> = gacha_cards
                            .iter()
                            .map(|&cid| self.card_short_label(cid))
                            .collect();
                        let is_live = ev.enable_event_gacha && ev.is_playable_at(now);
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .flex_wrap()
                            .justify_between()
                            .items_center()
                            .gap_3()
                            .p_4()
                            .rounded(theme.radius_lg)
                            .bg(theme.group_box)
                            .border_1()
                            .border_color(theme.border)
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_1()
                                    .child(
                                        h_flex()
                                            .flex_wrap()
                                            .items_center()
                                            .gap_2()
                                            .child(if is_live {
                                                Pill::success().small().child("Auto Event Banner Live")
                                            } else {
                                                Pill::secondary().small().child("Auto Event Banner Off")
                                            })
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_semibold()
                                                    .text_color(theme.foreground)
                                                    .child(format!("{} Scouting", ev_title)),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_family(theme.mono_font_family.clone())
                                                    .text_color(theme.muted_foreground)
                                                    .child(ev.remaining_label_at(now)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(if card_names.is_empty() {
                                                "No event gacha cards listed for this event.".to_string()
                                            } else {
                                                format!("Featured rate-up: {}", card_names.join(" · "))
                                            }),
                                    ),
                            )
                            .child(
                                Button::new("scouting-toggle-event-gacha")
                                    .outline()
                                    .small()
                                    .icon(IconName::Zap)
                                    .label(if ev.enable_event_gacha {
                                        "Disable Auto Banner"
                                    } else {
                                        "Enable Auto Banner"
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_active_event_gacha(window, cx);
                                    })),
                            )
                            .into_any_element()
                    }
                    None => h_flex()
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .gap_2p5()
                        .px_4()
                        .py_3()
                        .rounded(theme.radius_lg)
                        .bg(theme.group_box)
                        .border_1()
                        .border_color(theme.border)
                        .child(Pill::secondary().small().child("No Live Event"))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("Start any Live Event to automatically spawn its Event Pick-Up Scouting banner, or launch a standalone limited banner below."),
                        )
                        .into_any_element(),
                };

                // 2. Active & Saved Custom Banners
                let saved_banners_list: AnyElement = if self.custom_banners.is_empty() {
                    div()
                        .px_4()
                        .py_3()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("No standalone Pick-Up or Festival banners added yet. Launch an official preset or create one below.")
                        .into_any_element()
                } else {
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .children(self.custom_banners.clone().into_iter().enumerate().map(
                            |(idx, b)| {
                                let bid = b.gacha_master_id;
                                let active_now = b.is_active_at(now);
                                let next_enabled = !b.enabled;
                                let featured_desc: Vec<String> = b
                                    .featured_card_ids
                                    .iter()
                                    .map(|&cid| self.card_short_label(cid))
                                    .collect();
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .flex_wrap()
                                    .px_4()
                                    .py_2p5()
                                    .justify_between()
                                    .items_center()
                                    .gap_3()
                                    .when(idx > 0, |row| {
                                        row.border_t_1().border_color(theme.border)
                                    })
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .gap_0p5()
                                            .child(
                                                h_flex()
                                                    .flex_wrap()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(if active_now {
                                                        Pill::success().small().child("Live")
                                                    } else {
                                                        Pill::secondary()
                                                            .small()
                                                            .child(b.remaining_label_at(now))
                                                    })
                                                    .child(
                                                        Pill::secondary()
                                                            .small()
                                                            .child(b.kind_label()),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .font_medium()
                                                            .text_color(theme.foreground)
                                                            .child(b.title.clone()),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .font_family(
                                                                theme.mono_font_family.clone(),
                                                            )
                                                            .text_color(theme.muted_foreground)
                                                            .child(format!(
                                                                "#{} · {}",
                                                                bid,
                                                                b.remaining_label_at(now)
                                                            )),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .truncate()
                                                    .child(featured_desc.join(" · ")),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .flex_shrink_0()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                Button::new(("toggle-custom-banner", bid as usize))
                                                    .outline()
                                                    .small()
                                                    .label(if b.enabled {
                                                        "Pause"
                                                    } else {
                                                        "Enable"
                                                    })
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.toggle_custom_banner(
                                                                bid,
                                                                next_enabled,
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    )),
                                            )
                                            .child(
                                                Button::new(("delete-custom-banner", bid as usize))
                                                    .ghost()
                                                    .small()
                                                    .icon(IconName::ArchiveX)
                                                    .label("Remove")
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.delete_custom_banner(
                                                                bid, window, cx,
                                                            );
                                                        },
                                                    )),
                                            ),
                                    )
                            },
                        ))
                        .into_any_element()
                };

                // 3. Official Presets
                let presets = custom_gacha_presets();
                let preset_rows = presets.into_iter().enumerate().map(|(idx, preset)| {
                    let preset_for_click = preset.clone();
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .px_4()
                        .py_2p5()
                        .justify_between()
                        .items_center()
                        .gap_3()
                        .when(idx > 0, |row| row.border_t_1().border_color(theme.border))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_0p5()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_medium()
                                        .text_color(theme.foreground)
                                        .child(preset.title),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .truncate()
                                        .child(preset.subtitle),
                                ),
                        )
                        .child(
                            Button::new(("launch-preset", idx))
                                .outline()
                                .small()
                                .icon(IconName::Play)
                                .label("Launch")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.launch_preset_banner(
                                        preset_for_click.clone(),
                                        window,
                                        cx,
                                    );
                                })),
                        )
                });

                // 4. Custom Card Picker matches
                let card_q = self.banner_card_query.as_str();
                let matched_cards: Vec<CardOption> = self
                    .card_options
                    .iter()
                    .filter(|c| !self.selected_banner_cards.contains(&c.card_id))
                    .filter(|c| card_q.is_empty() || c.search_key.contains(card_q))
                    .take(6)
                    .cloned()
                    .collect();

                v_flex()
                    .id("events-scouting-scroll")
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .gap_4()
                    .child(auto_banner_card)
                    // Saved / Active Standalone Banners
                    .child(
                        v_flex()
                            .w_full()
                            .min_w_0()
                            .rounded(theme.radius_lg)
                            .bg(theme.group_box)
                            .border_1()
                            .border_color(theme.border)
                            .child(
                                h_flex()
                                    .w_full()
                                    .px_4()
                                    .py_2()
                                    .justify_between()
                                    .items_center()
                                    .border_b_1()
                                    .border_color(theme.border)
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_semibold()
                                            .text_color(theme.foreground)
                                            .child(format!(
                                                "Standalone Limited Banners ({})",
                                                self.custom_banners.len()
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child("Shown above the 3 default EOS banners in Scouting"),
                                    ),
                            )
                            .child(saved_banners_list),
                    )
                    // Quick Official Presets
                    .child(
                        v_flex()
                            .w_full()
                            .min_w_0()
                            .rounded(theme.radius_lg)
                            .bg(theme.group_box)
                            .border_1()
                            .border_color(theme.border)
                            .child(
                                h_flex()
                                    .w_full()
                                    .px_4()
                                    .py_2()
                                    .flex_wrap()
                                    .justify_between()
                                    .items_center()
                                    .gap_2()
                                    .border_b_1()
                                    .border_color(theme.border)
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_semibold()
                                            .text_color(theme.foreground)
                                            .child("One-Click Official Presets"),
                                    )
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .child("Duration"),
                                            )
                                            .child(
                                                div().w(px(140.)).child(
                                                    Select::new(&self.banner_duration_select)
                                                        .small(),
                                                ),
                                            ),
                                    ),
                            )
                            .children(preset_rows),
                    )
                    // Custom Banner Builder
                    .child(
                        v_flex()
                            .w_full()
                            .min_w_0()
                            .p_4()
                            .gap_3()
                            .rounded(theme.radius_lg)
                            .bg(theme.group_box)
                            .border_1()
                            .border_color(theme.border)
                            .child(
                                h_flex()
                                    .w_full()
                                    .justify_between()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_semibold()
                                            .text_color(theme.foreground)
                                            .child("Create Custom Limited Banner"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child("Pick any UR or SR cards for 50% featured rate-up"),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .flex_wrap()
                                    .gap_3()
                                    .items_center()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(220.))
                                            .child(Input::new(&self.banner_title_input).small()),
                                    )
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .child("Style"),
                                            )
                                            .child(
                                                div()
                                                    .w(px(160.))
                                                    .child(Select::new(&self.banner_art_select).small()),
                                            ),
                                    ),
                            )
                            .when(!self.selected_banner_cards.is_empty(), |box_el| {
                                box_el.child(
                                    h_flex()
                                        .w_full()
                                        .flex_wrap()
                                        .gap_2()
                                        .items_center()
                                        .children(self.selected_banner_cards.clone().into_iter().map(
                                            |cid| {
                                                let lbl = self.card_short_label(cid);
                                                Button::new(("remove-card-chip", cid as usize))
                                                    .outline()
                                                    .xsmall()
                                                    .label(format!("{}  x", lbl))
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.selected_banner_cards
                                                                .retain(|&id| id != cid);
                                                            cx.notify();
                                                        },
                                                    ))
                                            },
                                        )),
                                )
                            })
                            .child(
                                Input::new(&self.banner_card_search_input)
                                    .small()
                                    .prefix(Icon::new(IconName::Search))
                                    .cleanable(true),
                            )
                            .child(
                                v_flex()
                                    .w_full()
                                    .min_w_0()
                                    .rounded(theme.radius)
                                    .border_1()
                                    .border_color(theme.border)
                                    .children(matched_cards.into_iter().enumerate().map(
                                        |(idx, opt)| {
                                            let cid = opt.card_id;
                                            h_flex()
                                                .w_full()
                                                .min_w_0()
                                                .px_3()
                                                .py_1p5()
                                                .justify_between()
                                                .items_center()
                                                .gap_2()
                                                .when(idx > 0, |row| {
                                                    row.border_t_1().border_color(theme.border)
                                                })
                                                .child(
                                                    h_flex()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .items_center()
                                                        .gap_2()
                                                        .child(
                                                            Pill::secondary()
                                                                .small()
                                                                .child(opt.rarity_label),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .font_medium()
                                                                .text_color(theme.foreground)
                                                                .truncate()
                                                                .child(format!(
                                                                    "{} ({})",
                                                                    opt.member_name, opt.card_name
                                                                )),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .font_family(
                                                                    theme.mono_font_family.clone(),
                                                                )
                                                                .text_color(theme.muted_foreground)
                                                                .child(format!("#{}", cid)),
                                                        ),
                                                )
                                                .child(
                                                    Button::new(("add-card-opt", cid as usize))
                                                        .ghost()
                                                        .xsmall()
                                                        .icon(IconName::Plus)
                                                        .label("Add")
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                if !this
                                                                    .selected_banner_cards
                                                                    .contains(&cid)
                                                                {
                                                                    this.selected_banner_cards
                                                                        .push(cid);
                                                                    cx.notify();
                                                                }
                                                            },
                                                        )),
                                                )
                                        },
                                    )),
                            )
                            .child(
                                h_flex().w_full().justify_end().child(
                                    Button::new("create-custom-banner-btn")
                                        .primary()
                                        .small()
                                        .icon(IconName::Plus)
                                        .label("Launch Custom Banner")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.create_custom_banner(window, cx);
                                        })),
                                ),
                            ),
                    )
                    .into_any_element()
            }
        };

        v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .p_6()
            .gap_4()
            // Uniform Pinned Page Header
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .justify_between()
                    .items_center()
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
                                    .text_color(theme.foreground)
                                    .child("Live Events & Scouting"),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme.muted_foreground)
                                    .truncate()
                                    .child("Run official SIFAS events, pay out ranking rewards, and launch time-limited Scouting banners live."),
                            ),
                    )
                    .child(header_actions),
            )
            .when_some(self.load_error.as_ref(), |el, err| {
                el.child(
                    div().flex_shrink_0().child(
                        Alert::warning(
                            "events-load-err",
                            format!(
                                "Server directories were not found. Open Settings -> Data Paths to point IdolFestive to where your server files are stored.\n\nDetails: {}",
                                err
                            ),
                        )
                        .title("Server directories not configured"),
                    ),
                )
            })
            // Primary View Switcher (Live Events vs Limited Scouting)
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .justify_between()
                    .items_center()
                    .gap_3()
                    .child(
                        TabBar::new("events-main-view-tabs")
                            .segmented()
                            .w_full()
                            .min_w_0()
                            .menu(true)
                            .selected_index(self.active_tab.to_ix())
                            .on_click(cx.listener(|this, ix, _, cx| {
                                this.active_tab = EventsViewTab::from_ix(*ix);
                                cx.notify();
                            }))
                            .child(Tab::new().label(format!("Live Events ({})", self.catalog.len())))
                            .child(Tab::new().label(format!(
                                "Leaderboard ({})",
                                self.active_scored_players
                            )))
                            .child(Tab::new().label(format!(
                                "Limited Scouting ({} live)",
                                total_live_banners
                            ))),
                    ),
            )
            .child(body)
    }
}
