mod daily_theater;

use crate::pill::Pill;
use crate::app_state::{LoadStatus, RuntimeSnapshot};
use daily_theater::DailyTheaterView;
use idolfestive_userdata::{
    DEFAULT_COMMUNITY_PLACEHOLDER, DEFAULT_GROUP_NAME, DEFAULT_RULES_PLACEHOLDER,
    InGameNoticeInput, InGameNoticeProfile, InGameNoticeRecord, NOTICE_CATEGORY_EVENT,
    NOTICE_CATEGORY_SCOUT, NOTICE_CATEGORY_SHOP, NOTICE_CATEGORY_TEAM, POWERED_BY_BADGE,
    RULES_COMMUNITY_NOTICE_ID, format_unix_utc, notice_category_label,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IndexPath, Sizable as _, StyledExt as _, WindowExt as _,
    alert::Alert,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    empty::{Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle},
    form::Field,
    h_flex,
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    menu::{DropdownMenu as _, PopupMenuItem},
    notification::Notification,
    scroll::ScrollableElement as _,
    select::{Select, SelectItem, SelectState},
    switch::Switch,
    tab::{Tab, TabBar},
    tag::Tag,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
struct NoticeCategoryOption {
    category: i32,
    label: SharedString,
}

impl SelectItem for NoticeCategoryOption {
    type Value = i32;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.category
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoticesTab {
    Published,
    Branding,
    DailyTheater,
}

impl NoticesTab {
    fn from_ix(ix: usize) -> Self {
        match ix {
            1 => Self::Branding,
            2 => Self::DailyTheater,
            _ => Self::Published,
        }
    }

    fn to_ix(self) -> usize {
        match self {
            Self::Published => 0,
            Self::Branding => 1,
            Self::DailyTheater => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CategoryFilter {
    All,
    Team,
    Scout,
    Event,
    Shop,
}

impl CategoryFilter {
    fn from_ix(ix: usize) -> Self {
        match ix {
            1 => Self::Team,
            2 => Self::Scout,
            3 => Self::Event,
            4 => Self::Shop,
            _ => Self::All,
        }
    }

    fn to_ix(self) -> usize {
        match self {
            Self::All => 0,
            Self::Team => 1,
            Self::Scout => 2,
            Self::Event => 3,
            Self::Shop => 4,
        }
    }

    fn matches(self, category: i32) -> bool {
        match self {
            Self::All => true,
            Self::Team => category == NOTICE_CATEGORY_TEAM,
            Self::Scout => category == NOTICE_CATEGORY_SCOUT,
            Self::Event => category == NOTICE_CATEGORY_EVENT,
            Self::Shop => category == NOTICE_CATEGORY_SHOP,
        }
    }
}

fn category_options() -> Vec<NoticeCategoryOption> {
    vec![
        NoticeCategoryOption {
            category: NOTICE_CATEGORY_TEAM,
            label: "From the Team".into(),
        },
        NoticeCategoryOption {
            category: NOTICE_CATEGORY_SCOUT,
            label: "Scout".into(),
        },
        NoticeCategoryOption {
            category: NOTICE_CATEGORY_EVENT,
            label: "Event".into(),
        },
        NoticeCategoryOption {
            category: NOTICE_CATEGORY_SHOP,
            label: "Shop".into(),
        },
    ]
}

fn category_index(category: i32) -> IndexPath {
    let row = match category {
        NOTICE_CATEGORY_TEAM => 0,
        NOTICE_CATEGORY_SCOUT => 1,
        NOTICE_CATEGORY_EVENT => 2,
        NOTICE_CATEGORY_SHOP => 3,
        _ => 0,
    };
    IndexPath::new(row)
}

fn category_tag(category: i32) -> Tag {
    Pill::secondary()
        .small()
        .child(SharedString::from(notice_category_label(category)))
}

pub struct NoticesPanel {
    snapshot: Option<Arc<RuntimeSnapshot>>,
    load_error: Option<String>,
    profile: InGameNoticeProfile,
    entries: Vec<InGameNoticeRecord>,
    active_tab: NoticesTab,
    composer_open: bool,
    editing_notice_id: Option<i32>,
    confirm_delete_id: Option<i32>,
    category_filter: CategoryFilter,
    query: String,
    search_input: Entity<InputState>,

    // Dedicated Group Branding, Rules & Community controls
    group_name_input: Entity<InputState>,
    rules_input: Entity<TextareaState>,
    community_input: Entity<TextareaState>,
    show_rules_notice: bool,

    // Add / Edit Notice controls
    notice_title_input: Entity<InputState>,
    notice_category_select: Entity<SelectState<Vec<NoticeCategoryOption>>>,
    notice_body_input: Entity<TextareaState>,
    notice_show_in_new: bool,
    notice_is_pinned: bool,
    notice_is_new: bool,

    daily_theater: Entity<DailyTheaterView>,

    _subscriptions: Vec<Subscription>,
}

impl NoticesPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search title, body, or ID...")
        });
        let search_sub = cx.subscribe_in(&search_input, window, |this, state, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.query = state.read(cx).value().trim().to_ascii_lowercase();
                cx.notify();
            }
        });

        let group_name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(DEFAULT_GROUP_NAME)
                .default_value(DEFAULT_GROUP_NAME)
        });
        let rules_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(DEFAULT_RULES_PLACEHOLDER)
                .default_value(DEFAULT_RULES_PLACEHOLDER)
        });
        let community_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(DEFAULT_COMMUNITY_PLACEHOLDER)
                .default_value(DEFAULT_COMMUNITY_PLACEHOLDER)
        });

        let notice_title_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("e.g. Weekend All-Stars Festival Scouting")
        });
        let notice_category_select = cx.new(|cx| {
            SelectState::new(category_options(), Some(IndexPath::new(0)), window, cx)
        });
        let notice_body_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Write the announcement shown when players open this notice in-game...")
        });
        let daily_theater = cx.new(|cx| DailyTheaterView::new(window, cx));

        Self {
            snapshot: None,
            load_error: None,
            profile: InGameNoticeProfile::default(),
            entries: Vec::new(),
            active_tab: NoticesTab::Published,
            composer_open: false,
            editing_notice_id: None,
            confirm_delete_id: None,
            category_filter: CategoryFilter::All,
            query: String::new(),
            search_input,
            group_name_input,
            rules_input,
            community_input,
            show_rules_notice: true,
            notice_title_input,
            notice_category_select,
            notice_body_input,
            notice_show_in_new: true,
            notice_is_pinned: false,
            notice_is_new: false,
            daily_theater,
            _subscriptions: vec![search_sub],
        }
    }

    pub fn set_status(
        &mut self,
        status: &LoadStatus,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match status {
            LoadStatus::Loading { .. } => {
                self.load_error = None;
            }
            LoadStatus::Loaded(snap) => {
                self.snapshot = Some(snap.clone());
                self.load_error = None;
                self.reload_from_store(true, window, cx);
                let snap_for_dt = snap.clone();
                self.daily_theater
                    .update(cx, |v, cx| v.set_snapshot(Some(snap_for_dt), window, cx));
            }
            LoadStatus::Failed { message, .. } => {
                self.daily_theater
                    .update(cx, |v, cx| v.set_snapshot(None, window, cx));
                self.snapshot = None;
                self.load_error = Some(message.clone());
                self.entries.clear();
            }
        }
        cx.notify();
    }

    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reload_from_store(true, window, cx);
        self.daily_theater
            .update(cx, |v, cx| v.reload(true, window, cx));
        cx.notify();
    }

    fn reload_from_store(
        &mut self,
        sync_profile_inputs: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(snap) = self.snapshot.as_ref() else {
            return;
        };
        if let Ok(profile) = snap.userdata.get_notice_profile() {
            self.profile = profile.clone();
            if sync_profile_inputs {
                self.show_rules_notice = profile.show_rules_notice;
                self.group_name_input.update(cx, |s, cx| {
                    s.set_value(profile.group_name.clone(), window, cx);
                });
                self.rules_input.update(cx, |s, cx| {
                    s.set_value(profile.rules_text.clone(), window, cx);
                });
                self.community_input.update(cx, |s, cx| {
                    s.set_value(profile.community_text.clone(), window, cx);
                });
            }
        }
        if let Ok(list) = snap.userdata.list_in_game_notices() {
            if let Some(edit_id) = self.editing_notice_id
                && !list.iter().any(|n| n.notice_id == edit_id)
            {
                self.editing_notice_id = None;
                self.composer_open = false;
            }
            if let Some(del_id) = self.confirm_delete_id
                && !list.iter().any(|n| n.notice_id == del_id)
            {
                self.confirm_delete_id = None;
            }
            self.entries = list;
        }
    }

    fn clear_editor_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_notice_id = None;
        self.notice_show_in_new = true;
        self.notice_is_pinned = false;
        self.notice_is_new = false;
        self.notice_title_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.notice_body_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.notice_category_select.update(cx, |s, cx| {
            s.set_selected_index(Some(IndexPath::new(0)), window, cx);
        });
    }

    fn open_new_notice(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_editor_fields(window, cx);
        self.active_tab = NoticesTab::Published;
        self.composer_open = true;
        self.confirm_delete_id = None;
        cx.notify();
    }

    fn close_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_editor_fields(window, cx);
        self.composer_open = false;
        cx.notify();
    }

    fn load_entry_into_editor(
        &mut self,
        entry: &InGameNoticeRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_tab = NoticesTab::Published;
        self.composer_open = true;
        self.editing_notice_id = Some(entry.notice_id);
        self.confirm_delete_id = None;
        self.notice_show_in_new = entry.show_in_new;
        self.notice_is_pinned = entry.is_pinned;
        self.notice_is_new = entry.is_new;
        self.notice_title_input
            .update(cx, |s, cx| s.set_value(entry.title.clone(), window, cx));
        self.notice_body_input.update(cx, |s, cx| {
            s.set_value(entry.detail_text.clone(), window, cx);
        });
        self.notice_category_select.update(cx, |s, cx| {
            s.set_selected_index(Some(category_index(entry.category)), window, cx);
        });
        cx.notify();
    }

    fn clear_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.category_filter = CategoryFilter::All;
        self.query.clear();
        self.search_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        cx.notify();
    }

    fn save_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.as_ref().cloned() else {
            return;
        };
        let group_name = self.group_name_input.read(cx).value().to_string();
        let rules_text = self.rules_input.read(cx).value().to_string();
        let community_text = self.community_input.read(cx).value().to_string();
        let show_rules = self.show_rules_notice;

        match snap
            .userdata
            .save_notice_profile(&group_name, &rules_text, &community_text, show_rules)
        {
            Ok(saved) => {
                self.profile = saved.clone();
                self.group_name_input.update(cx, |s, cx| {
                    s.set_value(saved.group_name.clone(), window, cx);
                });
                window.push_notification(
                    Notification::success(format!(
                        "Updated {} (Notice #{}) live.",
                        saved.effective_group_name(),
                        RULES_COMMUNITY_NOTICE_ID
                    ))
                    .title("Branding & rules saved"),
                    cx,
                );
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Could not save branding"),
                    cx,
                );
            }
        }
        cx.notify();
    }

    fn save_notice_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.as_ref().cloned() else {
            return;
        };
        let category = self
            .notice_category_select
            .read(cx)
            .selected_value()
            .copied()
            .unwrap_or(NOTICE_CATEGORY_TEAM);
        let input = InGameNoticeInput {
            category,
            show_in_new: self.notice_show_in_new,
            is_new: self.notice_is_new,
            is_pinned: self.notice_is_pinned,
            title: self.notice_title_input.read(cx).value().to_string(),
            detail_text: self.notice_body_input.read(cx).value().to_string(),
            published_at: None,
        };

        let result = if let Some(edit_id) = self.editing_notice_id {
            snap.userdata
                .update_in_game_notice(edit_id, &input)
                .map(|r| (r, true))
        } else {
            snap.userdata
                .create_in_game_notice(&input)
                .map(|r| (r, false))
        };

        match result {
            Ok((saved, was_update)) => {
                self.reload_from_store(false, window, cx);
                self.close_composer(window, cx);
                let title = if was_update {
                    "Notice updated"
                } else {
                    "Notice published"
                };
                window.push_notification(
                    Notification::success(format!(
                        "Notice #{} ({}) is now live in-game.",
                        saved.notice_id, saved.title
                    ))
                    .title(title),
                    cx,
                );
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Could not save notice"),
                    cx,
                );
            }
        }
        cx.notify();
    }

    fn delete_notice_entry(&mut self, notice_id: i32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.as_ref().cloned() else {
            return;
        };
        let removed_title = self
            .entries
            .iter()
            .find(|e| e.notice_id == notice_id)
            .map(|e| e.title.clone());
        match snap.userdata.delete_in_game_notice(notice_id) {
            Ok(true) => {
                if self.editing_notice_id == Some(notice_id) {
                    self.close_composer(window, cx);
                }
                self.confirm_delete_id = None;
                self.reload_from_store(false, window, cx);
                let msg = match removed_title {
                    Some(t) => format!("Deleted \"{}\" (#{}).", t, notice_id),
                    None => format!("Deleted notice #{notice_id}."),
                };
                window.push_notification(Notification::success(msg).title("Notice removed"), cx);
            }
            Ok(false) => {
                self.confirm_delete_id = None;
                self.reload_from_store(false, window, cx);
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Could not delete notice"),
                    cx,
                );
            }
        }
        cx.notify();
    }

    fn render_composer(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let editing_id = self.editing_notice_id;
        v_flex()
            .id("notices-composer-scroll")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .p_4()
                    .gap_4()
                    .rounded(theme.radius_lg)
                    .bg(theme.group_box)
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                v_flex()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_semibold()
                                            .text_color(theme.group_box_foreground)
                                            .child(match editing_id {
                                                Some(id) => format!("Edit Notice #{id}"),
                                                None => "New In-Game Notice".to_string(),
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child("Published Notices > Editor"),
                                    ),
                            )
                            .child(
                                Button::new("notices-close-composer-btn")
                                    .outline()
                                    .small()
                                    .label("Back to notices")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_composer(window, cx);
                                    })),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .flex_wrap()
                            .items_start()
                            .gap_4()
                            .child(
                                div().flex_1().min_w(px(240.)).child(
                                    Field::new()
                                        .label("Notice title")
                                        .description("Max 120 characters")
                                        .child(Input::new(&self.notice_title_input).small()),
                                ),
                            )
                            .child(
                                div().w(px(190.)).child(
                                    Field::new()
                                        .label("Category")
                                        .description("Notice tab in-game")
                                        .child(Select::new(&self.notice_category_select).small()),
                                ),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_4()
                            .child(
                                Checkbox::new("notice-show-in-new-chk")
                                    .checked(self.notice_show_in_new)
                                    .label("Show in New tab")
                                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                        this.notice_show_in_new = *checked;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Checkbox::new("notice-pinned-chk")
                                    .checked(self.notice_is_pinned)
                                    .label("Pin to top")
                                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                        this.notice_is_pinned = *checked;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Checkbox::new("notice-is-new-chk")
                                    .checked(self.notice_is_new)
                                    .label("Mark as NEW")
                                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                        this.notice_is_new = *checked;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        Field::new()
                            .label("Notice body")
                            .description(
                                "Plain text supported. Special characters are formatted automatically.",
                            )
                            .child(Textarea::new(&self.notice_body_input).h(px(160.))),
                    )
                    .child(
                        h_flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("notices-cancel-bottom-btn")
                                    .ghost()
                                    .small()
                                    .label("Cancel")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_composer(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("notices-submit-entry-btn")
                                    .primary()
                                    .small()
                                    .icon(if editing_id.is_some() {
                                        IconName::Check
                                    } else {
                                        IconName::Plus
                                    })
                                    .label(if editing_id.is_some() {
                                        "Save changes"
                                    } else {
                                        "Publish notice"
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_notice_entry(window, cx);
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_published_tab(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        if self.composer_open {
            return self.render_composer(cx);
        }
        let theme = cx.theme();
        let query = self.query.as_str();
        let editing_id = self.editing_notice_id;
        let confirm_delete_id = self.confirm_delete_id;
        let rules_preview = self.profile.to_in_game_notice();

        let filtered: Vec<&InGameNoticeRecord> = self
            .entries
            .iter()
            .filter(|e| self.category_filter.matches(e.category))
            .filter(|e| {
                if query.is_empty() {
                    true
                } else {
                    e.title.to_ascii_lowercase().contains(query)
                        || e.detail_text.to_ascii_lowercase().contains(query)
                        || e.notice_id.to_string().contains(query)
                        || notice_category_label(e.category)
                            .to_ascii_lowercase()
                            .contains(query)
                }
            })
            .collect();

        let show_rules_row = self.category_filter.matches(NOTICE_CATEGORY_TEAM)
            && (query.is_empty()
                || rules_preview.title.to_ascii_lowercase().contains(query)
                || RULES_COMMUNITY_NOTICE_ID.to_string().contains(query)
                || "rules".contains(query)
                || "community".contains(query));

        let has_filter = self.category_filter != CategoryFilter::All || !query.is_empty();
        let visible_total = filtered.len() + usize::from(show_rules_row);
        let overall_total = self.entries.len() + 1;
        let count_label = if has_filter {
            format!("Showing {} of {} notices", visible_total, overall_total)
        } else {
            format!("{} notices (ordered by pinned, then newest)", overall_total)
        };

        v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .gap_4()
            // Pinned Filter & Search Toolbar
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .gap_3()
                    .child(
                        TabBar::new("notices-cat-filter")
                            .segmented()
                            .selected_index(self.category_filter.to_ix())
                            .on_click(cx.listener(|this, ix, _, cx| {
                                this.category_filter = CategoryFilter::from_ix(*ix);
                                cx.notify();
                            }))
                            .child(Tab::new().label("All"))
                            .child(Tab::new().label("Team"))
                            .child(Tab::new().label("Scout"))
                            .child(Tab::new().label("Event"))
                            .child(Tab::new().label("Shop")),
                    )
                    .child(
                        div()
                            .when(compact, |d| d.w_full())
                            .when(!compact, |d| d.w(px(240.)))
                            .child(
                                Input::new(&self.search_input)
                                    .small()
                                    .prefix(Icon::new(IconName::Search))
                                    .cleanable(true),
                            ),
                    ),
            )
            // Region-owned Scrollable Notices List Card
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
                                    .child(count_label),
                            )
                            .when(has_filter, |bar| {
                                bar.child(
                                    Button::new("notices-clear-filter-btn")
                                        .ghost()
                                        .xsmall()
                                        .label("Clear filters")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.clear_filters(window, cx);
                                        })),
                                )
                            }),
                    )
                    .child(
                        v_flex()
                            .id("notices-published-scroll")
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .overflow_y_scrollbar()
                            .when(show_rules_row, |list| {
                        list.child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .px_4()
                                .py_3()
                                .justify_between()
                                .items_center()
                                .gap_3()
                                .hover(|s| s.bg(theme.list_hover))
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_1()
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .flex_wrap()
                                                .gap_1p5()
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .font_family(theme.mono_font_family.clone())
                                                        .text_color(theme.muted_foreground)
                                                        .child(format!(
                                                            "#{RULES_COMMUNITY_NOTICE_ID}"
                                                        )),
                                                )
                                                .child(category_tag(NOTICE_CATEGORY_TEAM))
                                                .child(if self.profile.show_rules_notice {
                                                    Pill::success().small().child("Live")
                                                } else {
                                                    Pill::secondary().small().child("Hidden")
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_medium()
                                                .text_color(theme.foreground)
                                                .truncate()
                                                .child(rules_preview.title.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .truncate()
                                                .child("Server rules, branding, and community links"),
                                        ),
                                )
                                .child(
                                    Button::new("notices-edit-branding-row-btn")
                                        .outline()
                                        .small()
                                        .label("Edit branding")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.active_tab = NoticesTab::Branding;
                                            cx.notify();
                                        })),
                                ),
                        )
                    })
                    .when(filtered.is_empty() && !show_rules_row, |list| {
                        list.child(
                            div().p_6().child(
                                Empty::new().header(
                                    EmptyHeader::new()
                                        .media(
                                            EmptyMedia::new()
                                                .with_variant(EmptyMediaVariant::Icon)
                                                .child(Icon::new(IconName::Bell)),
                                        )
                                        .title(EmptyTitle::new().child("No matching notices"))
                                        .description(EmptyDescription::new().child(
                                            "Adjust your search text or category filter.",
                                        )),
                                ),
                            ),
                        )
                    })
                    .when(self.entries.is_empty() && !has_filter, |list| {
                        list.child(
                            div()
                                .p_6()
                                .border_t_1()
                                .border_color(theme.border)
                                .child(
                                    Empty::new().header(
                                        EmptyHeader::new()
                                            .media(
                                                EmptyMedia::new()
                                                    .with_variant(EmptyMediaVariant::Icon)
                                                    .child(Icon::new(IconName::Bell)),
                                            )
                                            .title(
                                                EmptyTitle::new().child("No custom notices yet"),
                                            )
                                            .description(EmptyDescription::new().child(
                                                "Click New notice to publish Scouting, Event, Shop, or Team announcements.",
                                            )),
                                    ),
                                ),
                        )
                    })
                    .children(filtered.into_iter().enumerate().map(|(idx, entry)| {
                        let entry_clone = entry.clone();
                        let nid = entry.notice_id;
                        let is_editing = editing_id == Some(nid) && self.composer_open;
                        let confirming = confirm_delete_id == Some(nid);
                        let preview_line = entry
                            .detail_text
                            .lines()
                            .find(|l| !l.trim().is_empty())
                            .unwrap_or("")
                            .to_string();
                        let published_str = format_unix_utc(entry.published_at);
                        let mut flags: Vec<&str> = Vec::new();
                        if entry.is_pinned {
                            flags.push("Pinned");
                        }
                        if entry.show_in_new {
                            flags.push("New tab");
                        }
                        if entry.is_new {
                            flags.push("NEW badge");
                        }
                        let meta_meta = if flags.is_empty() {
                            published_str
                        } else {
                            format!("{}  ·  {}", flags.join(", "), published_str)
                        };

                        h_flex()
                            .w_full()
                            .min_w_0()
                            .px_4()
                            .py_3()
                            .justify_between()
                            .items_center()
                            .flex_wrap()
                            .gap_3()
                            .when(show_rules_row || idx > 0, |row| {
                                row.border_t_1().border_color(theme.border)
                            })
                            .when(is_editing, |row| row.bg(theme.list_active))
                            .when(!is_editing, |row| row.hover(|s| s.bg(theme.list_hover)))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w(px(220.))
                                    .gap_1()
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .flex_wrap()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_family(theme.mono_font_family.clone())
                                                    .text_color(theme.muted_foreground)
                                                    .child(format!("#{nid}")),
                                            )
                                            .child(category_tag(entry.category))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .child(meta_meta),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_medium()
                                            .text_color(theme.foreground)
                                            .truncate()
                                            .child(entry.title.clone()),
                                    )
                                    .when(!preview_line.is_empty(), |col| {
                                        col.child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .truncate()
                                                .child(preview_line),
                                        )
                                    }),
                            )
                            .child(if confirming {
                                h_flex()
                                    .flex_shrink_0()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.danger)
                                            .child(format!("Delete \"{}\"?", entry.title)),
                                    )
                                    .child(
                                        Button::new(("notice-cancel-del", nid as usize))
                                            .ghost()
                                            .xsmall()
                                            .label("Cancel")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.confirm_delete_id = None;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new(("notice-confirm-del", nid as usize))
                                            .danger()
                                            .xsmall()
                                            .label("Delete notice")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.delete_notice_entry(nid, window, cx);
                                            })),
                                    )
                            } else {
                                h_flex()
                                    .flex_shrink_0()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        Button::new(("notice-edit-btn", nid as usize))
                                            .outline()
                                            .small()
                                            .label(if is_editing { "Editing" } else { "Edit" })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.load_entry_into_editor(
                                                    &entry_clone,
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        Button::new(("notice-del-btn", nid as usize))
                                            .danger()
                                            .ghost()
                                            .small()
                                            .label("Delete")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.confirm_delete_id = Some(nid);
                                                cx.notify();
                                            })),
                                    )
                            })
                    })),
            )
            )
            .into_any_element()
    }

    fn render_branding_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let rules_preview = self.profile.to_in_game_notice();

        v_flex()
            .id("notices-branding-scroll")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .gap_4()
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .p_4()
                    .gap_4()
                    .rounded(theme.radius_lg)
                    .bg(theme.group_box)
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                v_flex()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_semibold()
                                            .text_color(theme.group_box_foreground)
                                            .child("Server Branding, Rules & Community"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(format!(
                                                "Reserved Notice #{RULES_COMMUNITY_NOTICE_ID} shown in the in-game notices list."
                                            )),
                                    ),
                            )
                            .child(
                                Pill::secondary()
                                    .small()
                                    .child(format!("Notice #{RULES_COMMUNITY_NOTICE_ID}")),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .flex_wrap()
                            .items_start()
                            .gap_4()
                            .child(
                                div().flex_1().min_w(px(240.)).child(
                                    Field::new()
                                        .label("Group / Server Name")
                                        .description(format!(
                                            "Shown alongside the \"{POWERED_BY_BADGE}\" credit"
                                        ))
                                        .child(Input::new(&self.group_name_input).small()),
                                ),
                            )
                            .child(
                                div().min_w(px(210.)).child(
                                    Field::new()
                                        .label("Visibility")
                                        .description("Pin Notice #1000 in New and From the Team")
                                        .child(
                                            Switch::new("notices-show-rules-switch")
                                                .checked(self.show_rules_notice)
                                                .label(if self.show_rules_notice {
                                                    "Published in-game"
                                                } else {
                                                    "Hidden"
                                                })
                                                .on_change(cx.listener(
                                                    |this, checked: &bool, _, cx| {
                                                        this.show_rules_notice = *checked;
                                                        cx.notify();
                                                    },
                                                )),
                                        ),
                                ),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .flex_wrap()
                            .items_start()
                            .gap_4()
                            .child(
                                div().flex_1().min_w(px(260.)).child(
                                    Field::new()
                                        .label("Server Rules")
                                        .description("Displayed under Server Rules in Notice #1000")
                                        .child(Textarea::new(&self.rules_input).h(px(140.))),
                                ),
                            )
                            .child(
                                div().flex_1().min_w(px(260.)).child(
                                    Field::new()
                                        .label("Community & Links")
                                        .description("Discord, website, or support contacts")
                                        .child(Textarea::new(&self.community_input).h(px(140.))),
                                ),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .flex_wrap()
                            .gap_3()
                            .pt_1()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(200.))
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .truncate()
                                    .child(format!("Preview: {}", rules_preview.title)),
                            )
                            .child(
                                Button::new("notices-save-profile-btn")
                                    .primary()
                                    .small()
                                    .icon(IconName::Check)
                                    .label("Save changes")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_profile(window, cx);
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}

impl Render for NoticesPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let compact = window.viewport_size().width < window.rem_size() * 68.0;
        let live_total = self.entries.len() + usize::from(self.profile.show_rules_notice);
        let group_display = self.profile.effective_group_name().to_string();
        let on_theater_tab = self.active_tab == NoticesTab::DailyTheater;
        let primary_in_header =
            (self.active_tab == NoticesTab::Published && !self.composer_open) || on_theater_tab;
        let create_label = if on_theater_tab {
            "New skit"
        } else {
            "New notice"
        };

        let header_actions: AnyElement = if compact {
            let entity = cx.entity().downgrade();
            Button::new("notices-actions-dropdown")
                .outline()
                .small()
                .icon(IconName::Ellipsis)
                .label("Actions")
                .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                    let e_new = entity.clone();
                    let e_ref = entity.clone();
                    menu.item(
                        PopupMenuItem::new(create_label)
                            .icon(Icon::new(IconName::Plus))
                            .on_click(move |_, window, cx| {
                                let _ = e_new.update(cx, |panel, cx| {
                                    if panel.active_tab == NoticesTab::DailyTheater {
                                        panel.daily_theater.update(cx, |dt, cx| {
                                            dt.open_new_skit(window, cx);
                                        });
                                    } else {
                                        panel.open_new_notice(window, cx);
                                    }
                                });
                            }),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new("Refresh")
                            .icon(Icon::new(IconName::RefreshCw))
                            .on_click(move |_, window, cx| {
                                let _ = e_ref.update(cx, |panel, cx| {
                                    panel.refresh(window, cx);
                                });
                            }),
                    )
                })
                .into_any_element()
        } else {
            let mut new_btn = Button::new("notices-new-btn")
                .small()
                .icon(IconName::Plus)
                .label(create_label)
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.active_tab == NoticesTab::DailyTheater {
                        this.daily_theater
                            .update(cx, |dt, cx| dt.open_new_skit(window, cx));
                    } else {
                        this.open_new_notice(window, cx);
                    }
                }));
            new_btn = if primary_in_header {
                new_btn.primary()
            } else {
                new_btn.outline()
            };
            h_flex()
                .flex_shrink_0()
                .items_center()
                .gap_2()
                .child(
                    Button::new("notices-refresh-btn")
                        .outline()
                        .small()
                        .icon(IconName::RefreshCw)
                        .label("Refresh")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.refresh(window, cx);
                        })),
                )
                .child(new_btn)
                .into_any_element()
        };

        let body: AnyElement = if self.snapshot.is_none() && self.load_error.is_none() {
            v_flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .items_center()
                .justify_center()
                .child(
                    Empty::new().header(
                        EmptyHeader::new()
                            .media(
                                EmptyMedia::new()
                                    .with_variant(EmptyMediaVariant::Icon)
                                    .child(Icon::new(IconName::Bell)),
                            )
                            .title(EmptyTitle::new().child("Loading workspace notices"))
                            .description(EmptyDescription::new().child(
                                "Waiting for userdata.db snapshot to finish loading.",
                            )),
                    ),
                )
                .into_any_element()
        } else if self.snapshot.is_none() {
            div().flex_1().into_any_element()
        } else {
            match self.active_tab {
                NoticesTab::Published => self.render_published_tab(compact, cx),
                NoticesTab::Branding => self.render_branding_tab(cx),
                NoticesTab::DailyTheater => self.daily_theater.clone().into_any_element(),
            }
        };
        let (dt_count, dt_official_count) = {
            let dt = self.daily_theater.read(cx);
            (dt.custom_skit_count(), dt.official_skit_count())
        };
        let (page_title, page_subtitle) = if on_theater_tab {
            (
                "Daily Theater",
                format!(
                    "{dt_count} custom skits  ·  {dt_official_count} official archive untouched  ·  daily_theater_custom.db"
                ),
            )
        } else {
            (
                "In-Game Notices",
                format!(
                    "{live_total} live notices  ·  {group_display}  ·  Syncs to SIFAS and Web Admin"
                ),
            )
        };
        let theme = cx.theme();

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
                                    .child(page_title),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme.muted_foreground)
                                    .truncate()
                                    .child(page_subtitle),
                            ),
                    )
                    .child(header_actions),
            )
            .when_some(self.load_error.clone(), |el, err| {
                el.child(
                    div().flex_shrink_0().child(
                        Alert::warning(
                            "notices-load-err",
                            format!(
                                "Server directories were not found. Open Settings -> Data Paths to point IdolFestive to where your server files are stored.\n\nDetails: {}",
                                err
                            ),
                        )
                        .title("Server directories not configured"),
                    ),
                )
            })
            // Pinned Section Tabs
            .when(self.snapshot.is_some(), |el| {
                el.child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            TabBar::new("notices-main-tabs")
                                .segmented()
                                .w_full()
                                .min_w_0()
                                .menu(true)
                                .selected_index(self.active_tab.to_ix())
                                .on_click(cx.listener(|this, ix, _, cx| {
                                    this.active_tab = NoticesTab::from_ix(*ix);
                                    cx.notify();
                                }))
                                .child(
                                    Tab::new()
                                        .label(format!("Published ({})", self.entries.len() + 1)),
                                )
                                .child(Tab::new().label("Branding & Rules (#1000)"))
                                .child(Tab::new().label(format!("Daily Theater ({})", dt_count))),
                        ),
                )
            })
            .child(body)
    }
}
