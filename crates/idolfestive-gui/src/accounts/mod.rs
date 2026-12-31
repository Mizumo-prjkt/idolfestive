use crate::pill::Pill;
use crate::app_state::{LoadStatus, RuntimeSnapshot};
use crate::help_resources::{
    ContentTypeOption, DELIVERABLE_ITEM_BUNDLES, DELIVERABLE_ITEM_PRESETS, DeliverableItemBundle,
    DeliverableItemPreset, content_type_doc, content_type_label, content_type_options,
    format_commas,
};
use chrono::Utc;
use idolfestive_core::{SubscriptionMode, subscription_tier_name};
use idolfestive_core::enums::*;
use idolfestive_protocol::{Content, LocalizedText};
use idolfestive_userdata::{
    AccountBanRecord, BAN_KIND_FULL, BAN_KIND_WARNING, BillingReceiptRecord, CAUTION_SCENE_HOME,
    CAUTION_TYPE_RESTRICTION, CAUTION_TYPE_WARNING, IDENTIFIER_TYPE_IP, ModerationAuditEntry,
    SubscriptionSummary, UserDeviceRecord, UserPresentItem, UserSummary, format_unix_utc,
    is_loopback_target, parse_duration_spec,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IndexPath, Sizable as _, StyledExt as _,
    WindowExt as _,
    alert::Alert,
    button::{Button, ButtonVariant, ButtonVariants as _},
    empty::{Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle},
    form::{Field, Form},
    h_flex,
    input::{Input, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    notification::Notification,
    scroll::ScrollableElement as _,
    select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState},
    spinner::Spinner,
    tab::{Tab, TabBar},

    v_flex,
};
use gpui_kit::{
    Anchor, AnyElement, AppContext as _, Axis, ClipboardItem, Context, Entity, EventEmitter,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _,
};
use std::sync::Arc;

#[derive(Debug, Clone, Copy)]
pub enum AccountsEvent {
    AccountsChanged,
    OpenHelpResourcesItems,
}

const QUICK_PRESENT_PRESETS: [(&str, i32, i32, i32); 7] = [
    ("+5,000 Star Gems (Free)", CONTENT_TYPE_SNS_COIN, 0, 5000),
    ("+10,000,000 Gold", CONTENT_TYPE_GAME_MONEY, 0, 10_000_000),
    ("+100,000 Card EXP", CONTENT_TYPE_CARD_EXP, 0, 100_000),
    ("+20 Show Candy (100 LP)", CONTENT_TYPE_RECOVERY_LP, 1301, 20),
    ("+50 Skip Tickets", CONTENT_TYPE_LIVE_SKIP_TICKET, 16001, 50),
    ("+50 School Idol Wishes", CONTENT_TYPE_GRADE_UPPER, 1805, 50),
    ("+10 UR Scouting Tickets", CONTENT_TYPE_GACHA_TICKET, 9015, 10),
];

const SUBSCRIPTION_TIER_PRESETS: [(&str, i32); 7] = [
    ("1m Bronze", 1),
    ("2m Silver", 2),
    ("6m Gold", 6),
    ("12m Platinum", 12),
    ("18m Diamond", 18),
    ("24m Star", 24),
    ("30m Rainbow", 30),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AccountDetailTab {
    OverviewPass,
    ProfileCurrencies,
    PresentBox,
    Transactions,
    ModerationAccess,
}

impl AccountDetailTab {
    fn to_ix(self) -> usize {
        match self {
            Self::OverviewPass => 0,
            Self::ProfileCurrencies => 1,
            Self::PresentBox => 2,
            Self::Transactions => 3,
            Self::ModerationAccess => 4,
        }
    }

    fn from_ix(ix: usize) -> Self {
        match ix {
            1 => Self::ProfileCurrencies,
            2 => Self::PresentBox,
            3 => Self::Transactions,
            4 => Self::ModerationAccess,
            _ => Self::OverviewPass,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct DeliverablePresetOption {
    index: usize,
    preset: &'static DeliverableItemPreset,
}

impl SelectItem for DeliverablePresetOption {
    type Value = usize;

    fn title(&self) -> SharedString {
        SharedString::from(format!(
            "[{}] {} (x{})",
            self.preset.group,
            self.preset.name,
            format_commas(self.preset.suggested_amount)
        ))
    }

    fn value(&self) -> &Self::Value {
        &self.index
    }

    fn matches(&self, query: &str) -> bool {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return true;
        }
        self.preset.name.to_lowercase().contains(&q)
            || self.preset.group.to_lowercase().contains(&q)
            || self.preset.note.to_lowercase().contains(&q)
            || self.preset.content_id.to_string().contains(&q)
    }
}

fn deliverable_preset_options() -> Vec<DeliverablePresetOption> {
    DELIVERABLE_ITEM_PRESETS
        .iter()
        .enumerate()
        .map(|(index, preset)| DeliverablePresetOption { index, preset })
        .collect()
}

#[derive(Debug, Clone, Copy)]
struct BanDurationOption {
    spec: &'static str,
    label: &'static str,
}

impl SelectItem for BanDurationOption {
    type Value = &'static str;

    fn title(&self) -> SharedString {
        SharedString::from(self.label)
    }

    fn value(&self) -> &Self::Value {
        &self.spec
    }
}

const BAN_DURATION_OPTIONS: [BanDurationOption; 6] = [
    BanDurationOption { spec: "permanent", label: "Permanent" },
    BanDurationOption { spec: "30m", label: "30 minutes" },
    BanDurationOption { spec: "1h", label: "1 hour" },
    BanDurationOption { spec: "24h", label: "24 hours" },
    BanDurationOption { spec: "7d", label: "7 days" },
    BanDurationOption { spec: "30d", label: "30 days" },
];

#[derive(Debug, Clone, Copy)]
struct BanKindOption {
    kind: &'static str,
    label: &'static str,
}

impl SelectItem for BanKindOption {
    type Value = &'static str;

    fn title(&self) -> SharedString {
        SharedString::from(self.label)
    }

    fn value(&self) -> &Self::Value {
        &self.kind
    }
}

const BAN_KIND_OPTIONS: [BanKindOption; 2] = [
    BanKindOption {
        kind: BAN_KIND_FULL,
        label: "Full suspension (HTTP 403 Caution popup)",
    },
    BanKindOption {
        kind: BAN_KIND_WARNING,
        label: "In-game warning notice (CautionOnly)",
    },
];

pub struct AccountsPanel {
    snapshot: Option<Arc<RuntimeSnapshot>>,
    load_error: Option<String>,
    loading: bool,
    users: Vec<UserSummary>,
    selected_user_id: Option<i32>,
    selected_presents: Vec<UserPresentItem>,
    selected_contents_count: usize,
    selected_active_ban: Option<AccountBanRecord>,
    selected_subscription: Option<SubscriptionSummary>,
    selected_devices: Vec<UserDeviceRecord>,
    selected_receipts: Vec<BillingReceiptRecord>,
    all_receipts: Vec<BillingReceiptRecord>,
    tx_search_input: Entity<InputState>,
    tx_scope_all: bool,
    selected_has_transfer_code: bool,
    recent_audit_entries: Vec<ModerationAuditEntry>,
    active_detail_tab: AccountDetailTab,
    create_form_open: bool,
    create_password_input: Entity<InputState>,
    transfer_code_input: Entity<InputState>,
    sub_months_input: Entity<InputState>,
    last_transfer_credentials: Option<(i32, String)>,
    // Account property editor inputs
    prop_name_input: Entity<InputState>,
    prop_nickname_input: Entity<InputState>,
    prop_message_input: Entity<InputState>,
    prop_rank_input: Entity<InputState>,
    prop_gems_input: Entity<InputState>,
    prop_gold_input: Entity<InputState>,
    prop_card_exp_input: Entity<InputState>,
    prop_member_coin_input: Entity<InputState>,
    prop_bonus_lp_input: Entity<InputState>,
    prop_ap_input: Entity<InputState>,
    prop_tutorial_phase_input: Entity<InputState>,
    // Present box delivery inputs
    present_preset_select: Entity<SelectState<SearchableVec<DeliverablePresetOption>>>,
    present_type_select: Entity<SelectState<SearchableVec<ContentTypeOption>>>,
    selected_present_type: i32,
    present_id_input: Entity<InputState>,
    present_amount_input: Entity<InputState>,
    present_title_input: Entity<InputState>,
    // Account moderation & ban inputs
    ban_kind_select: Entity<SelectState<Vec<BanKindOption>>>,
    selected_ban_kind: &'static str,
    ban_duration_select: Entity<SelectState<Vec<BanDurationOption>>>,
    selected_ban_duration: &'static str,
    ban_title_input: Entity<InputState>,
    ban_reason_input: Entity<InputState>,
    last_export_path: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<AccountsEvent> for AccountsPanel {}

impl AccountsPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let create_password_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Transfer code (required, 4-32 chars)")
        });
        let transfer_code_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Enter or generate transfer code (4-32 chars)")
        });
        let sub_months_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("1..120 (0 = revoke)")
                .default_value("1")
        });
        let sub_months_obs = cx.observe(&sub_months_input, |_, _, cx| cx.notify());
        let tx_search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Search Transaction ID (ELK-...), SKU, item, or UID...")
        });
        let tx_search_obs = cx.observe(&tx_search_input, |_, _, cx| cx.notify());
        let prop_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Player name (max 10 chars)"));
        let prop_nickname_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Nickname (max 10 chars)"));
        let prop_message_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Profile bio (max 60 chars)"));
        let prop_rank_input = cx.new(|cx| InputState::new(window, cx).placeholder("1..320"));
        let prop_gems_input = cx.new(|cx| InputState::new(window, cx).placeholder("50000"));
        let prop_gold_input = cx.new(|cx| InputState::new(window, cx).placeholder("1000000000"));
        let prop_card_exp_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("1000000000"));
        let prop_member_coin_input = cx.new(|cx| InputState::new(window, cx).placeholder("50000"));
        let prop_bonus_lp_input = cx.new(|cx| InputState::new(window, cx).placeholder("10000"));
        let prop_ap_input = cx.new(|cx| InputState::new(window, cx).placeholder("3"));
        let prop_tutorial_phase_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("99 = completed"));

        let present_preset_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(deliverable_preset_options()),
                None,
                window,
                cx,
            )
            .searchable(true)
        });
        let preset_sub = cx.subscribe_in(
            &present_preset_select,
            window,
            |this, _, event: &SelectEvent<SearchableVec<DeliverablePresetOption>>, window, cx| {
                if let SelectEvent::Confirm(Some(idx)) = event
                    && let Some(p) = DELIVERABLE_ITEM_PRESETS.get(*idx)
                {
                    this.prefill_present(
                        p.content_type,
                        p.content_id,
                        p.suggested_amount,
                        p.name,
                        window,
                        cx,
                    );
                }
            },
        );
        let present_type_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(content_type_options()),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
            .searchable(true)
        });
        let present_sub = cx.subscribe_in(
            &present_type_select,
            window,
            |this, _, event: &SelectEvent<SearchableVec<ContentTypeOption>>, window, cx| {
                if let SelectEvent::Confirm(Some(ct_id)) = event {
                    this.apply_selected_content_type(*ct_id, window, cx);
                }
            },
        );
        let present_id_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Item or Card ID (see Help -> Deliverable Items)")
                .default_value("0")
        });
        let present_amount_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Quantity")
                .default_value("5000")
        });
        let present_title_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Present box message")
                .default_value("Admin Gift")
        });
        let ban_kind_select = cx.new(|cx| {
            SelectState::new(
                BAN_KIND_OPTIONS.to_vec(),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let ban_kind_sub = cx.subscribe_in(
            &ban_kind_select,
            window,
            |this, _, event: &SelectEvent<Vec<BanKindOption>>, _, cx| {
                if let SelectEvent::Confirm(Some(kind)) = event {
                    this.selected_ban_kind = *kind;
                    cx.notify();
                }
            },
        );
        let ban_duration_select = cx.new(|cx| {
            SelectState::new(
                BAN_DURATION_OPTIONS.to_vec(),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let ban_duration_sub = cx.subscribe_in(
            &ban_duration_select,
            window,
            |this, _, event: &SelectEvent<Vec<BanDurationOption>>, _, cx| {
                if let SelectEvent::Confirm(Some(spec)) = event {
                    this.selected_ban_duration = *spec;
                    cx.notify();
                }
            },
        );
        let ban_title_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Popup title shown in-game")
                .default_value("Account Suspended")
        });
        let ban_reason_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Reason displayed to the player in the in-game Caution popup")
        });

        Self {
            snapshot: None,
            load_error: None,
            loading: true,
            users: Vec::new(),
            selected_user_id: None,
            selected_presents: Vec::new(),
            selected_contents_count: 0,
            selected_active_ban: None,
            selected_subscription: None,
            selected_devices: Vec::new(),
            selected_receipts: Vec::new(),
            all_receipts: Vec::new(),
            tx_search_input,
            tx_scope_all: false,
            selected_has_transfer_code: false,
            recent_audit_entries: Vec::new(),
            active_detail_tab: AccountDetailTab::OverviewPass,
            create_form_open: false,
            create_password_input,
            transfer_code_input,
            sub_months_input,
            last_transfer_credentials: None,
            prop_name_input,
            prop_nickname_input,
            prop_message_input,
            prop_rank_input,
            prop_gems_input,
            prop_gold_input,
            prop_card_exp_input,
            prop_member_coin_input,
            prop_bonus_lp_input,
            prop_ap_input,
            prop_tutorial_phase_input,
            present_preset_select,
            present_type_select,
            selected_present_type: CONTENT_TYPE_SNS_COIN,
            present_id_input,
            present_amount_input,
            present_title_input,
            ban_kind_select,
            selected_ban_kind: BAN_KIND_FULL,
            ban_duration_select,
            selected_ban_duration: "permanent",
            ban_title_input,
            ban_reason_input,
            last_export_path: None,
            _subscriptions: vec![
                preset_sub,
                present_sub,
                ban_kind_sub,
                ban_duration_sub,
                sub_months_obs,
                tx_search_obs,
            ],
        }
    }

    fn apply_selected_content_type(
        &mut self,
        content_type: i32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_present_type = content_type;
        if let Some(doc) = content_type_doc(content_type) {
            self.present_id_input
                .update(cx, |s, cx| s.set_value(doc.default_id.to_string(), window, cx));
            self.present_amount_input.update(cx, |s, cx| {
                s.set_value(doc.default_amount.to_string(), window, cx)
            });
        }
        cx.notify();
    }

    pub fn prefill_present(
        &mut self,
        content_type: i32,
        content_id: i32,
        amount: i32,
        label: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_present_type = content_type;
        self.present_type_select
            .update(cx, |s, cx| s.set_selected_value(&content_type, window, cx));
        self.present_id_input
            .update(cx, |s, cx| s.set_value(content_id.to_string(), window, cx));
        self.present_amount_input
            .update(cx, |s, cx| s.set_value(amount.to_string(), window, cx));
        self.present_title_input
            .update(cx, |s, cx| s.set_value(label.to_string(), window, cx));
        self.active_detail_tab = AccountDetailTab::PresentBox;
        window.push_notification(
            Notification::info(format!(
                "Loaded {} (x{}) into the Present Box form",
                label,
                format_commas(amount)
            ))
            .title("Present form ready"),
            cx,
        );
        cx.notify();
    }

    pub fn set_status(&mut self, status: &LoadStatus, window: &mut Window, cx: &mut Context<Self>) {
        match status {
            LoadStatus::Loading { .. } => {
                self.loading = true;
                self.load_error = None;
            }
            LoadStatus::Loaded(snap) => {
                self.loading = false;
                self.load_error = None;
                self.snapshot = Some(snap.clone());
                self.reload_users_from_store(window, cx);
            }
            LoadStatus::Failed { message, .. } => {
                self.loading = false;
                self.load_error = Some(message.clone());
                self.snapshot = None;
                self.users.clear();
                self.selected_user_id = None;
                self.selected_presents.clear();
                self.selected_contents_count = 0;
                self.selected_active_ban = None;
                self.selected_subscription = None;
                self.selected_devices.clear();
                self.selected_receipts.clear();
                self.all_receipts.clear();
                self.recent_audit_entries.clear();
            }
        }
        cx.notify();
    }

    fn reload_users_from_store(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.as_ref() else {
            return;
        };
        if let Ok(list) = snap.userdata.list_users(200) {
            self.users = list;
        }
        self.all_receipts = snap
            .userdata
            .list_recent_billing_receipts(None, 200)
            .unwrap_or_default();
        let still_exists = self
            .selected_user_id
            .is_some_and(|uid| self.users.iter().any(|u| u.user_id == uid));
        if !still_exists {
            self.selected_user_id = self.users.first().map(|u| u.user_id);
        }
        self.refresh_selected_user_details(window, cx);
    }

    fn refresh_selected_user_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_presents.clear();
        self.selected_contents_count = 0;
        self.selected_active_ban = None;
        self.selected_subscription = None;
        self.selected_devices.clear();
        self.selected_receipts.clear();
        let (Some(snap), Some(uid)) = (self.snapshot.as_ref().cloned(), self.selected_user_id)
        else {
            return;
        };
        if let Ok(presents) = snap.userdata.list_presents(uid) {
            self.selected_presents = presents;
        }
        if let Ok(contents) = snap.userdata.list_contents(uid) {
            self.selected_contents_count = contents.len();
        }
        self.selected_active_ban = snap.userdata.active_full_ban_for_user(uid).ok().flatten();
        self.selected_devices = snap.userdata.list_user_devices(uid, 12).unwrap_or_default();
        self.selected_receipts = snap
            .userdata
            .list_user_billing_receipts(uid, 100)
            .unwrap_or_default();
        self.selected_has_transfer_code = snap
            .userdata
            .has_transfer_password(uid)
            .unwrap_or(false);
        self.recent_audit_entries = snap
            .userdata
            .list_moderation_audit_log(12)
            .unwrap_or_default();
        if let Ok(Some((model, _))) = snap.userdata.load_user_model(uid) {
            let sub_history = snap.userdata.get_subscription_history(uid).ok().flatten();
            let sub_summary = SubscriptionSummary::from_model_and_history(
                &model,
                sub_history.as_ref(),
                Utc::now().timestamp(),
            );
            let default_months = if sub_summary.continue_count > 0 {
                sub_summary.continue_count
            } else {
                1
            };
            self.sub_months_input.update(cx, |s, cx| {
                s.set_value(default_months.to_string(), window, cx)
            });
            self.selected_subscription = Some(sub_summary);
            let st = &model.user_status;
            self.prop_name_input
                .update(cx, |s, cx| s.set_value(st.name.dot_under_text.clone(), window, cx));
            self.prop_nickname_input.update(cx, |s, cx| {
                s.set_value(st.nickname.dot_under_text.clone(), window, cx)
            });
            self.prop_message_input.update(cx, |s, cx| {
                s.set_value(st.message.dot_under_text.clone(), window, cx)
            });
            self.prop_rank_input
                .update(cx, |s, cx| s.set_value(st.rank.to_string(), window, cx));
            self.prop_gems_input.update(cx, |s, cx| {
                s.set_value(st.free_sns_coin.to_string(), window, cx)
            });
            self.prop_gold_input.update(cx, |s, cx| {
                s.set_value(st.game_money.to_string(), window, cx)
            });
            self.prop_card_exp_input
                .update(cx, |s, cx| s.set_value(st.card_exp.to_string(), window, cx));
            self.prop_member_coin_input.update(cx, |s, cx| {
                s.set_value(st.subscription_coin.to_string(), window, cx)
            });
            self.prop_bonus_lp_input.update(cx, |s, cx| {
                s.set_value(st.live_point_broken.to_string(), window, cx)
            });
            self.prop_ap_input.update(cx, |s, cx| {
                s.set_value(st.activity_point_count.to_string(), window, cx)
            });
            self.prop_tutorial_phase_input.update(cx, |s, cx| {
                s.set_value(st.tutorial_phase.to_string(), window, cx)
            });
        }
    }

    fn select_user(&mut self, user_id: i32, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_user_id = Some(user_id);
        self.last_export_path = None;
        self.refresh_selected_user_details(window, cx);
        cx.notify();
    }

    fn save_account_properties(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(snap), Some(uid)) = (self.snapshot.as_ref().cloned(), self.selected_user_id)
        else {
            return;
        };
        let parse_non_neg = |entity: &Entity<InputState>, label: &str| -> Result<i32, String> {
            match entity.read(cx).value().trim().parse::<i32>() {
                Ok(v) if v >= 0 => Ok(v),
                _ => Err(format!("{} must be a non-negative integer", label)),
            }
        };

        let name = self.prop_name_input.read(cx).value().trim().to_string();
        let nickname = self.prop_nickname_input.read(cx).value().trim().to_string();
        let message = self.prop_message_input.read(cx).value().trim().to_string();
        if name.is_empty() || name.chars().count() > 10 {
            window.push_notification(
                Notification::warning("Player name must be 1 to 10 characters")
                    .title("Validation failed"),
                cx,
            );
            return;
        }
        if nickname.is_empty() || nickname.chars().count() > 10 {
            window.push_notification(
                Notification::warning("Nickname must be 1 to 10 characters")
                    .title("Validation failed"),
                cx,
            );
            return;
        }
        if message.chars().count() > 60 {
            window.push_notification(
                Notification::warning("Profile bio must be at most 60 characters")
                    .title("Validation failed"),
                cx,
            );
            return;
        }

        let rank = match self.prop_rank_input.read(cx).value().trim().parse::<i32>() {
            Ok(v) if (1..=320).contains(&v) => v,
            _ => {
                window.push_notification(
                    Notification::warning("Rank must be between 1 and 320")
                        .title("Validation failed"),
                    cx,
                );
                return;
            }
        };
        let gems = match parse_non_neg(&self.prop_gems_input, "Free Star Gems") {
            Ok(v) => v,
            Err(m) => {
                window.push_notification(Notification::warning(m).title("Validation failed"), cx);
                return;
            }
        };
        let gold = match parse_non_neg(&self.prop_gold_input, "Gold") {
            Ok(v) => v,
            Err(m) => {
                window.push_notification(Notification::warning(m).title("Validation failed"), cx);
                return;
            }
        };
        let card_exp = match parse_non_neg(&self.prop_card_exp_input, "Card EXP") {
            Ok(v) => v,
            Err(m) => {
                window.push_notification(Notification::warning(m).title("Validation failed"), cx);
                return;
            }
        };
        let member_coin = match parse_non_neg(&self.prop_member_coin_input, "Member Coins") {
            Ok(v) => v,
            Err(m) => {
                window.push_notification(Notification::warning(m).title("Validation failed"), cx);
                return;
            }
        };
        let bonus_lp = match parse_non_neg(&self.prop_bonus_lp_input, "Bonus LP") {
            Ok(v) => v,
            Err(m) => {
                window.push_notification(Notification::warning(m).title("Validation failed"), cx);
                return;
            }
        };
        let ap_count = match parse_non_neg(&self.prop_ap_input, "Training AP") {
            Ok(v) => v,
            Err(m) => {
                window.push_notification(Notification::warning(m).title("Validation failed"), cx);
                return;
            }
        };
        let tutorial_phase = match self
            .prop_tutorial_phase_input
            .read(cx)
            .value()
            .trim()
            .parse::<i32>()
        {
            Ok(v) if (1..=99).contains(&v) => v,
            _ => {
                window.push_notification(
                    Notification::warning("Tutorial phase must be between 1 and 99 (99 = complete)")
                        .title("Validation failed"),
                    cx,
                );
                return;
            }
        };

        let Ok(Some((mut model, panels))) = snap.userdata.load_user_model(uid) else {
            window.push_notification(
                Notification::error(format!("Account #{} could not be loaded", uid)),
                cx,
            );
            return;
        };

        let locale = snap.locales.get(None);
        model.user_status.name = LocalizedText::new(name);
        model.user_status.nickname = LocalizedText::new(nickname);
        model.user_status.message = LocalizedText::new(message);
        if model.user_status.rank != rank {
            model.user_status.rank = rank;
            if let Some(rank_row) = locale.masterdata.user_ranks.get(&rank) {
                model.user_status.exp = rank_row.exp;
                model.user_status.max_friend_num = rank_row.friend_limit;
            }
        }
        model.user_status.free_sns_coin = gems;
        model.user_status.game_money = gold;
        model.user_status.card_exp = card_exp;
        model.user_status.subscription_coin = member_coin;
        model.user_status.live_point_broken = bonus_lp;
        model.user_status.activity_point_count = ap_count;
        model.user_status.tutorial_phase = tutorial_phase;
        if tutorial_phase == TUTORIAL_PHASE_TUTORIAL_END && model.user_status.tutorial_end_at == 0 {
            model.user_status.tutorial_end_at = Utc::now().timestamp();
        }

        match snap.userdata.save_user_model(uid, &model, &panels) {
            Ok(()) => {
                self.reload_users_from_store(window, cx);
                window.push_notification(
                    Notification::success(format!("Saved updated properties for account #{}", uid))
                        .title("Account updated"),
                    cx,
                );
                cx.emit(AccountsEvent::AccountsChanged);
                cx.notify();
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Failed to save account"),
                    cx,
                );
            }
        }
    }

    fn quick_complete_tutorial(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prop_tutorial_phase_input.update(cx, |s, cx| {
            s.set_value(TUTORIAL_PHASE_TUTORIAL_END.to_string(), window, cx)
        });
        self.save_account_properties(window, cx);
    }

    fn quick_refill_lp_ap(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(snap), Some(uid)) = (self.snapshot.as_ref().cloned(), self.selected_user_id)
        else {
            return;
        };
        let Ok(Some((mut model, panels))) = snap.userdata.load_user_model(uid) else {
            return;
        };
        model.user_status.live_point_full_at = Utc::now().timestamp();
        model.user_status.activity_point_count = model.user_status.activity_point_count.max(3);
        match snap.userdata.save_user_model(uid, &model, &panels) {
            Ok(()) => {
                self.reload_users_from_store(window, cx);
                window.push_notification(
                    Notification::success(format!("Refilled natural LP and AP for account #{}", uid))
                        .title("Stamina refilled"),
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                window.push_notification(Notification::error(err.to_string()), cx);
            }
        }
    }

    fn extend_selected_subscription(
        &mut self,
        months: i32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(snap), Some(uid)) = (self.snapshot.as_ref().cloned(), self.selected_user_id)
        else {
            return;
        };
        let locale = snap.locales.get(None);
        let is_auto = snap.config.subscription_mode == SubscriptionMode::FreeAuto;
        match snap
            .userdata
            .grant_or_extend_subscription(&locale, uid, months, is_auto, true)
        {
            Ok(summary) => {
                self.reload_users_from_store(window, cx);
                window.push_notification(
                    Notification::success(format!(
                        "Extended All Stars Pass by {} month(s) for #{} (Tier: {}, {} month(s), {} Veteran Bonus item(s) sent to Present Box)",
                        months,
                        uid,
                        summary.tier_name,
                        summary.continue_count,
                        summary.veteran_bonuses_sent
                    ))
                    .title("All Stars Pass extended"),
                    cx,
                );
                cx.emit(AccountsEvent::AccountsChanged);
                cx.notify();
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Subscription update failed"),
                    cx,
                );
            }
        }
    }

    fn set_selected_subscription_months(
        &mut self,
        months: i32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(snap), Some(uid)) = (self.snapshot.as_ref().cloned(), self.selected_user_id)
        else {
            return;
        };
        let is_auto = snap.config.subscription_mode == SubscriptionMode::FreeAuto;
        match snap
            .userdata
            .set_user_subscription_months(uid, months, is_auto)
        {
            Ok(summary) => {
                self.reload_users_from_store(window, cx);
                window.push_notification(
                    Notification::success(format!(
                        "Set All Stars Pass for #{} to {} ({} month(s))",
                        uid, summary.tier_name, summary.continue_count
                    ))
                    .title("Membership tier updated"),
                    cx,
                );
                cx.emit(AccountsEvent::AccountsChanged);
                cx.notify();
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Subscription update failed"),
                    cx,
                );
            }
        }
    }

    fn apply_custom_subscription_months(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let raw = self.sub_months_input.read(cx).value().trim().to_string();
        let months = match raw.parse::<i32>() {
            Ok(v) if (0..=120).contains(&v) => v,
            _ => {
                window.push_notification(
                    Notification::warning("Months must be an integer between 0 and 120 (0 revokes and resets the pass).")
                        .title("Invalid month count"),
                    cx,
                );
                return;
            }
        };
        if months == 0 {
            self.revoke_selected_subscription(window, cx);
        } else {
            self.set_selected_subscription_months(months, window, cx);
        }
    }

    fn revoke_selected_subscription(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(snap), Some(uid)) = (self.snapshot.as_ref().cloned(), self.selected_user_id)
        else {
            return;
        };
        match snap.userdata.revoke_user_subscription(uid) {
            Ok(_) => {
                self.reload_users_from_store(window, cx);
                window.push_notification(
                    Notification::info(format!(
                        "Revoked All Stars Pass for account #{} and cleared tier, months, and dates",
                        uid
                    ))
                    .title("All Stars Pass reset"),
                    cx,
                );
                cx.emit(AccountsEvent::AccountsChanged);
                cx.notify();
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Revoke failed"),
                    cx,
                );
            }
        }
    }

    fn create_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.as_ref().cloned() else {
            return;
        };
        let raw_password = self.create_password_input.read(cx).value().to_string();
        let password = match idolfestive_userdata::validate_transfer_password(&raw_password) {
            Ok(pw) => pw,
            Err(err) => {
                window.push_notification(
                    Notification::warning(err.to_string()).title("Transfer password code required"),
                    cx,
                );
                return;
            }
        };
        let locale = snap.locales.get(None);
        match snap
            .userdata
            .create_new_account(&locale, &snap.config, None, &password)
        {
            Ok((uid, _auth)) => {
                self.create_password_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
                self.create_form_open = false;
                self.selected_user_id = Some(uid);
                self.active_detail_tab = AccountDetailTab::OverviewPass;
                self.last_transfer_credentials = Some((uid, password.clone()));
                self.reload_users_from_store(window, cx);
                window.push_notification(
                    Notification::success(format!(
                        "Transfer ID: {} | Transfer Password: {} (Enter via Title Screen -> Menu -> Data Link -> Transfer ID)",
                        uid, password
                    ))
                    .title("Account created with transfer code"),
                    cx,
                );
                cx.emit(AccountsEvent::AccountsChanged);
                cx.notify();
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Account creation failed"),
                    cx,
                );
            }
        }
    }

    fn save_existing_transfer_code(
        &mut self,
        generate_new: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(snap), Some(uid)) = (self.snapshot.as_ref().cloned(), self.selected_user_id)
        else {
            return;
        };
        let code = if generate_new {
            let generated = idolfestive_userdata::generate_transfer_code();
            self.transfer_code_input
                .update(cx, |s, cx| s.set_value(generated.clone(), window, cx));
            generated
        } else {
            let raw = self.transfer_code_input.read(cx).value().to_string();
            match idolfestive_userdata::validate_transfer_password(&raw) {
                Ok(pw) => pw,
                Err(err) => {
                    window.push_notification(
                        Notification::warning(err.to_string()).title("Invalid transfer code"),
                        cx,
                    );
                    return;
                }
            }
        };

        match snap.userdata.set_password(uid, &code) {
            Ok(()) => {
                self.selected_has_transfer_code = true;
                self.last_transfer_credentials = Some((uid, code.clone()));
                window.push_notification(
                    Notification::success(format!(
                        "Transfer ID: {} | Transfer Password: {} (Use on another device via Title Screen -> Menu -> Data Link -> Transfer ID)",
                        uid, code
                    ))
                    .title("Transfer code saved"),
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Failed to save transfer code"),
                    cx,
                );
            }
        }
    }

    fn deliver_present(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(snap), Some(uid)) = (self.snapshot.as_ref().cloned(), self.selected_user_id)
        else {
            return;
        };
        let parse_i32 = |entity: &Entity<InputState>, label: &str| -> Result<i32, String> {
            entity
                .read(cx)
                .value()
                .trim()
                .parse::<i32>()
                .map_err(|_| format!("{} must be a valid integer", label))
        };

        let content_type = self.selected_present_type;
        let Some(doc) = content_type_doc(content_type) else {
            window.push_notification(
                Notification::warning(format!(
                    "Content type {} is not an active SIFAS item category. Choose a category from the picker.",
                    content_type
                ))
                .title("Unsupported category"),
                cx,
            );
            return;
        };
        let content_id = if doc.is_scalar_currency() {
            0
        } else {
            match parse_i32(&self.present_id_input, "Item / Card ID") {
                Ok(v) if v >= 0 => v,
                Ok(_) => {
                    window.push_notification(
                        Notification::warning("Item / Card ID must be 0 or a positive number. Click Browse IDs in Help to look up verified IDs.")
                            .title("Invalid Item ID"),
                        cx,
                    );
                    return;
                }
                Err(msg) => {
                    window.push_notification(Notification::warning(msg).title("Invalid input"), cx);
                    return;
                }
            }
        };
        let content_amount = match parse_i32(&self.present_amount_input, "Quantity") {
            Ok(v) if v > 0 => v,
            _ => {
                window.push_notification(
                    Notification::warning("Quantity must be a positive integer")
                        .title("Invalid input"),
                    cx,
                );
                return;
            }
        };
        let title_raw = self.present_title_input.read(cx).value().trim().to_string();
        let title = if title_raw.is_empty() {
            "Admin Gift".to_string()
        } else {
            title_raw
        };

        let content = Content {
            content_type,
            content_id,
            content_amount,
        };
        match snap.userdata.add_present(uid, content, &title, 30) {
            Ok(present_id) => {
                self.refresh_selected_user_details(window, cx);
                window.push_notification(
                    Notification::success(format!(
                        "Queued present #{} for #{} ({}, id {}, x{})",
                        present_id,
                        uid,
                        content_type_label(content_type),
                        content_id,
                        format_commas(content_amount)
                    ))
                    .title("Present delivered"),
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Present delivery failed"),
                    cx,
                );
            }
        }
    }

    fn deliver_bundle(
        &mut self,
        bundle: &'static DeliverableItemBundle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(snap), Some(uid)) = (self.snapshot.as_ref().cloned(), self.selected_user_id)
        else {
            return;
        };
        let contents: Vec<Content> = bundle
            .items
            .iter()
            .map(|entry| Content {
                content_type: entry.content_type,
                content_id: entry.content_id,
                content_amount: entry.amount,
            })
            .collect();
        match snap.userdata.add_presents_bulk(uid, &contents, bundle.name, 30) {
            Ok(count) => {
                self.refresh_selected_user_details(window, cx);
                window.push_notification(
                    Notification::success(format!(
                        "Queued {} presents ({}) for #{}. Open Present Box in-game and tap Collect All.",
                        count, bundle.name, uid
                    ))
                    .title("Bulk bundle delivered"),
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Bulk delivery failed"),
                    cx,
                );
            }
        }
    }

    fn export_selected_user(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(snap), Some(uid)) = (self.snapshot.as_ref().cloned(), self.selected_user_id)
        else {
            return;
        };
        match snap.userdata.export_account_json(uid) {
            Ok(Some(json)) => {
                let target = snap.paths.backup_dir.join(format!("export_{}.json", uid));
                match serde_json::to_string_pretty(&json)
                    .map_err(anyhow::Error::from)
                    .and_then(|raw| {
                        std::fs::create_dir_all(&snap.paths.backup_dir)?;
                        std::fs::write(&target, raw)?;
                        Ok(())
                    }) {
                    Ok(()) => {
                        let display = target.display().to_string();
                        self.last_export_path = Some(display.clone());
                        window.push_notification(
                            Notification::success(format!("Saved export to {}", display))
                                .title("Account exported"),
                            cx,
                        );
                        cx.notify();
                    }
                    Err(err) => {
                        window.push_notification(
                            Notification::error(err.to_string()).title("Export write failed"),
                            cx,
                        );
                    }
                }
            }
            Ok(None) => {
                window.push_notification(
                    Notification::warning(format!("Account #{} no longer exists", uid))
                        .title("Export skipped"),
                    cx,
                );
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Export failed"),
                    cx,
                );
            }
        }
    }

    fn confirm_delete_selected_user(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(user) = self.selected_user().cloned() else {
            return;
        };
        let entity = cx.entity().downgrade();
        let uid = user.user_id;
        let name = user.name.clone();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let entity = entity.clone();
            let name_inner = name.clone();
            dialog
                .confirm()
                .title(format!("Delete account #{}?", uid))
                .description(format!(
                    "Permanently delete '{}' (#{}) along with its auth keys, inventory, and present box rows from userdata.db?",
                    name_inner, uid,
                ))
                .ok_text("Delete account")
                .ok_variant(ButtonVariant::Danger)
                .cancel_text("Cancel")
                .on_ok(move |_, window, cx| {
                    let _ = entity.update(cx, |panel, cx| {
                        panel.execute_delete_user(uid, window, cx);
                    });
                    true
                })
        });
    }

    fn execute_delete_user(&mut self, user_id: i32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.as_ref().cloned() else {
            return;
        };
        match snap.userdata.delete_account(user_id) {
            Ok(true) => {
                self.last_export_path = None;
                self.reload_users_from_store(window, cx);
                window.push_notification(
                    Notification::info(format!("Deleted account #{} from userdata.db", user_id))
                        .title("Account deleted"),
                    cx,
                );
                cx.emit(AccountsEvent::AccountsChanged);
                cx.notify();
            }
            Ok(false) => {
                window.push_notification(
                    Notification::warning(format!("Account #{} was already removed", user_id)),
                    cx,
                );
                self.reload_users_from_store(window, cx);
                cx.notify();
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Account deletion failed"),
                    cx,
                );
            }
        }
    }

    fn selected_user(&self) -> Option<&UserSummary> {
        let uid = self.selected_user_id?;
        self.users.iter().find(|u| u.user_id == uid)
    }

    fn apply_ban_to_selected_user(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(snap), Some(uid)) = (self.snapshot.as_ref().cloned(), self.selected_user_id)
        else {
            return;
        };
        let title = self.ban_title_input.read(cx).value().trim().to_string();
        let reason = self.ban_reason_input.read(cx).value().trim().to_string();
        if reason.is_empty() {
            window.push_notification(
                Notification::warning("Enter a ban or warning reason shown to the player")
                    .title("Reason required"),
                cx,
            );
            return;
        }
        let duration = match parse_duration_spec(self.selected_ban_duration) {
            Ok(d) => d,
            Err(err) => {
                window.push_notification(
                    Notification::warning(err.to_string()).title("Invalid duration"),
                    cx,
                );
                return;
            }
        };
        let kind = self.selected_ban_kind;
        let ctype = if kind == BAN_KIND_WARNING {
            CAUTION_TYPE_WARNING
        } else {
            CAUTION_TYPE_RESTRICTION
        };
        match snap.userdata.ban_account(
            uid,
            kind,
            ctype,
            CAUTION_SCENE_HOME,
            &title,
            &reason,
            duration,
            "gui",
        ) {
            Ok(ban) => {
                self.ban_reason_input
                    .update(cx, |s, cx| s.set_value(String::new(), window, cx));
                let summary = if ban.ban_kind == BAN_KIND_WARNING {
                    format!("Queued in-game warning #{} for account #{}", ban.ban_id, uid)
                } else {
                    format!(
                        "Suspended account #{} (ban #{}, expires: {}). Active session rotated.",
                        uid,
                        ban.ban_id,
                        ban.format_expiry_utc()
                    )
                };
                window.push_notification(
                    Notification::warning(summary).title("Moderation action applied"),
                    cx,
                );
                self.reload_users_from_store(window, cx);
                cx.emit(AccountsEvent::AccountsChanged);
                cx.notify();
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Ban failed"),
                    cx,
                );
            }
        }
    }

    fn unban_selected_user(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(snap), Some(uid)) = (self.snapshot.as_ref().cloned(), self.selected_user_id)
        else {
            return;
        };
        match snap
            .userdata
            .unban_account(uid, "gui", "Unbanned from desktop GUI")
        {
            Ok(count) => {
                window.push_notification(
                    Notification::success(format!(
                        "Revoked {} active restriction(s) for account #{}",
                        count, uid
                    ))
                    .title("Account unbanned"),
                    cx,
                );
                self.reload_users_from_store(window, cx);
                cx.emit(AccountsEvent::AccountsChanged);
                cx.notify();
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Unban failed"),
                    cx,
                );
            }
        }
    }

    fn kick_selected_user_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(snap), Some(uid)) = (self.snapshot.as_ref().cloned(), self.selected_user_id)
        else {
            return;
        };
        match snap
            .userdata
            .kick_account_session(uid, "gui", "Session kicked from desktop GUI")
        {
            Ok(true) => {
                window.push_notification(
                    Notification::info(format!(
                        "Rotated session_key for account #{}. Active client will reboot to Title on next RPC.",
                        uid
                    ))
                    .title("Session kicked"),
                    cx,
                );
                self.refresh_selected_user_details(window, cx);
                cx.notify();
            }
            Ok(false) => {
                window.push_notification(
                    Notification::warning(format!("No auth row found for account #{}", uid)),
                    cx,
                );
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Session kick failed"),
                    cx,
                );
            }
        }
    }

    fn ban_device_ip(&mut self, ip: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.as_ref().cloned() else {
            return;
        };
        let duration = parse_duration_spec(self.selected_ban_duration).unwrap_or(None);
        let reason = self.ban_reason_input.read(cx).value().trim().to_string();
        let reason_text = if reason.is_empty() {
            "IP restricted from desktop GUI."
        } else {
            reason.as_str()
        };
        match snap.userdata.ban_identifier(
            IDENTIFIER_TYPE_IP,
            &ip,
            "Access Restricted",
            reason_text,
            duration,
            "gui",
            false,
        ) {
            Ok(ban) => {
                window.push_notification(
                    Notification::warning(format!(
                        "Banned IP {} (rule #{}, expires: {})",
                        ban.target_value,
                        ban.id,
                        ban.format_expiry_utc()
                    ))
                    .title("IP ban added"),
                    cx,
                );
                self.refresh_selected_user_details(window, cx);
                cx.notify();
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("IP ban failed"),
                    cx,
                );
            }
        }
    }

    fn render_stat_tile(
        id: &'static str,
        label: &'static str,
        value: String,
        min_width_px: f32,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .id(id)
            .flex_1()
            .min_w(gpui_kit::px(min_width_px))
            .overflow_hidden()
            .p_3()
            .gap_0p5()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .bg(theme.group_box)
            .child(
                div()
                    .min_w_0()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .truncate()
                    .child(label),
            )
            .child(
                div()
                    .min_w_0()
                    .w_full()
                    .text_sm()
                    .font_semibold()
                    .font_family(theme.mono_font_family.clone())
                    .text_color(theme.foreground)
                    .truncate()
                    .child(value),
            )
    }

    fn render_user_list(&self, compact: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let selected_uid = self.selected_user_id;
        let show_create = self.create_form_open || self.users.is_empty();

        v_flex()
            .when(compact, |el| el.w_56())
            .when(!compact, |el| el.w_72())
            .flex_shrink_0()
            .h_full()
            .border_r_1()
            .border_color(theme.border)
            .bg(theme.sidebar)
            .child(
                v_flex()
                    .p_3()
                    .gap_2p5()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(theme.foreground)
                                    .child(format!("Accounts ({})", self.users.len())),
                            )
                            .child(
                                h_flex()
                                    .gap_1()
                                    .items_center()
                                    .child(
                                        Button::new("toggle-create-account-btn")
                                            .outline()
                                            .xsmall()
                                            .icon(IconName::Plus)
                                            .label(if show_create && !self.users.is_empty() {
                                                "Close"
                                            } else {
                                                "New"
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.create_form_open = !this.create_form_open;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("refresh-users-btn")
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::RefreshCw)
                                            .accessibility_label("Refresh account list")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.reload_users_from_store(window, cx);
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    .when(show_create, |el| {
                        el.child(
                            v_flex()
                                .pt_2()
                                .gap_2()
                                .border_t_1()
                                .border_color(theme.border)
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("Transfer password required for Data Link sign-in:"),
                                )
                                .child(
                                    h_flex()
                                        .min_w_0()
                                        .gap_1p5()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .child(Input::new(&self.create_password_input).small()),
                                        )
                                        .child(
                                            Button::new("gen-create-code-btn")
                                                .outline()
                                                .small()
                                                .label("Gen")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    let code =
                                                        idolfestive_userdata::generate_transfer_code();
                                                    this.create_password_input.update(cx, |s, cx| {
                                                        s.set_value(code, window, cx)
                                                    });
                                                    cx.notify();
                                                })),
                                        ),
                                )
                                .child(
                                    Button::new("create-account-btn")
                                        .primary()
                                        .small()
                                        .icon(IconName::Plus)
                                        .label("Create account")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.create_account(window, cx);
                                        })),
                                ),
                        )
                    }),
            )
            .child(
                div()
                    .id("accounts-list-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(if self.users.is_empty() {
                        div()
                            .p_6()
                            .child(
                                Empty::new().header(
                                    EmptyHeader::new()
                                        .media(
                                            EmptyMedia::new()
                                                .with_variant(EmptyMediaVariant::Icon)
                                                .child(Icon::new(IconName::Users)),
                                        )
                                        .title(EmptyTitle::new().child("No accounts yet"))
                                        .description(EmptyDescription::new().child(
                                            "Create an account above or connect a game client to populate userdata.db.",
                                        )),
                                ),
                            )
                            .into_any_element()
                    } else {
                        v_flex()
                            .p_2()
                            .gap_1()
                            .children(self.users.iter().map(|u| {
                                let uid = u.user_id;
                                let is_selected = selected_uid == Some(uid);
                                div()
                                    .id(("user-row", uid as usize))
                                    .min_w_0()
                                    .px_3()
                                    .py_2()
                                    .rounded(theme.radius)
                                    .cursor_pointer()
                                    .when(is_selected, |el| el.bg(theme.list_active))
                                    .when(!is_selected, |el| el.hover(|s| s.bg(theme.list_hover)))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.select_user(uid, window, cx);
                                    }))
                                    .child(
                                        h_flex()
                                            .min_w_0()
                                            .justify_between()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_sm()
                                                    .font_medium()
                                                    .text_color(theme.foreground)
                                                    .truncate()
                                                    .child(u.name.clone()),
                                            )
                                            .when(u.is_banned, |el| {
                                                el.child(
                                                    div().flex_shrink_0().child(
                                                        Pill::danger().small().child("BANNED"),
                                                    ),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .text_xs()
                                                    .font_family(theme.mono_font_family.clone())
                                                    .text_color(theme.muted_foreground)
                                                    .child(format!("#{}", uid)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .truncate()
                                            .child(format!(
                                                "Rank {} | {} gems",
                                                u.rank,
                                                format_commas(u.free_sns_coin)
                                            )),
                                    )
                            }))
                            .into_any_element()
                    }),
            )
    }

    fn render_tab_overview_pass(
        &self,
        user: &UserSummary,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let parsed_months = self
            .sub_months_input
            .read(cx)
            .value()
            .trim()
            .parse::<i32>()
            .ok();
        let preview_label = match parsed_months {
            Some(0) => "Will revoke & reset".to_string(),
            Some(m) if (1..=120).contains(&m) => {
                format!("-> {} ({}m)", subscription_tier_name(m), m)
            }
            _ => "Enter 0 to 120".to_string(),
        };

        v_flex()
            .min_w_0()
            .gap_5()
            .child(
                v_flex()
                    .min_w_0()
                    .gap_2p5()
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
                                    .child("Account snapshot"),
                            )
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .gap_2()
                                    .child(
                                        Button::new("overview-complete-tutorial-btn")
                                            .outline()
                                            .xsmall()
                                            .label("Complete tutorial (99)")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.quick_complete_tutorial(window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("overview-refill-stamina-btn")
                                            .outline()
                                            .xsmall()
                                            .label("Refill LP / AP")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.quick_refill_lp_ap(window, cx);
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .min_w_0()
                            .flex_wrap()
                            .gap_2()
                            .child(Self::render_stat_tile(
                                "stat-rank",
                                "Rank",
                                format!("{} ({} EXP)", format_commas(user.rank), format_commas(user.exp)),
                                170.0,
                                cx,
                            ))
                            .child(Self::render_stat_tile(
                                "stat-tutorial",
                                "Tutorial",
                                if user.tutorial_phase == TUTORIAL_PHASE_TUTORIAL_END {
                                    "Complete (99)".to_string()
                                } else {
                                    format!("Phase {}", user.tutorial_phase)
                                },
                                170.0,
                                cx,
                            ))
                            .child(Self::render_stat_tile(
                                "stat-stacks",
                                "Inventory stacks",
                                format_commas(self.selected_contents_count as i32),
                                160.0,
                                cx,
                            ))
                            .child(Self::render_stat_tile(
                                "stat-presents",
                                "Pending presents",
                                format_commas(self.selected_presents.len() as i32),
                                160.0,
                                cx,
                            )),
                    ),
            )
            .when_some(self.selected_subscription.clone(), |el, sub| {
                let has_data = sub.has_membership_data();
                let joined_label = if sub.start_date > 0 {
                    format_unix_utc(sub.start_date)
                } else {
                    "-".to_string()
                };
                let expire_label = if sub.active && sub.is_auto_renew {
                    "Auto-Renew".to_string()
                } else if sub.expire_date > 0 {
                    format_unix_utc(sub.expire_date)
                } else {
                    "-".to_string()
                };

                el.child(
                    v_flex()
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
                                    v_flex()
                                        .gap_0p5()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_semibold()
                                                .text_color(theme.foreground)
                                                .child("All Stars Pass"),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .child(format!(
                                                    "Member ID #{} | Member Coins: {}",
                                                    user.user_id,
                                                    format_commas(sub.subscription_coin)
                                                )),
                                        ),
                                )
                                .child(if sub.active {
                                    Pill::success().small().child(format!(
                                        "Active | {} ({}m)",
                                        sub.tier_name, sub.continue_count
                                    ))
                                } else {
                                    Pill::secondary().small().child("Inactive")
                                }),
                        )
                        .child(if sub.active {
                            h_flex()
                                .min_w_0()
                                .flex_wrap()
                                .gap_2()
                                .child(Self::render_stat_tile(
                                    "sub-stat-tier",
                                    "Tier",
                                    format!("{} ({} mo)", sub.tier_name, sub.continue_count),
                                    180.0,
                                    cx,
                                ))
                                .child(Self::render_stat_tile(
                                    "sub-stat-joined",
                                    "Joined",
                                    joined_label,
                                    216.0,
                                    cx,
                                ))
                                .child(Self::render_stat_tile(
                                    "sub-stat-expires",
                                    "Expires",
                                    expire_label,
                                    216.0,
                                    cx,
                                ))
                                .into_any_element()
                        } else if has_data {
                            div()
                                .px_3()
                                .py_2()
                                .rounded(theme.radius)
                                .border_1()
                                .border_color(theme.border)
                                .bg(theme.secondary)
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(format!(
                                    "Stale pass record remains ({}, {}m, joined {}). Click Revoke & reset to wipe it cleanly, or set a new month count below.",
                                    sub.tier_name, sub.continue_count, joined_label
                                ))
                                .into_any_element()
                        } else {
                            div()
                                .px_3()
                                .py_2()
                                .rounded(theme.radius)
                                .border_1()
                                .border_color(theme.border)
                                .bg(theme.secondary)
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("No active All Stars Pass. Set an activated month count below or extend by 1 month to activate.")
                                .into_any_element()
                        })
                        .child(
                            v_flex()
                                .min_w_0()
                                .pt_3()
                                .gap_2p5()
                                .border_t_1()
                                .border_color(theme.border)
                                .child(
                                    div()
                                        .text_xs()
                                        .font_semibold()
                                        .text_color(theme.foreground)
                                        .child("Activated months (0 to 120)"),
                                )
                                .child(
                                    h_flex()
                                        .min_w_0()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .w_32()
                                                .child(Input::new(&self.sub_months_input).small()),
                                        )
                                        .child(
                                            Pill::secondary()
                                                .small()
                                                .child(SharedString::from(preview_label)),
                                        )
                                        .child(
                                            Button::new("sub-apply-months-btn")
                                                .primary()
                                                .small()
                                                .icon(IconName::Check)
                                                .label("Apply months")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.apply_custom_subscription_months(
                                                        window, cx,
                                                    );
                                                })),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .min_w_0()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_1p5()
                                        .children(SUBSCRIPTION_TIER_PRESETS.iter().map(
                                            |(label, months)| {
                                                let target_months = *months;
                                                Button::new(("sub-preset", target_months as usize))
                                                    .outline()
                                                    .xsmall()
                                                    .label(*label)
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.sub_months_input.update(
                                                                cx,
                                                                |s, cx| {
                                                                    s.set_value(
                                                                        target_months.to_string(),
                                                                        window,
                                                                        cx,
                                                                    )
                                                                },
                                                            );
                                                            cx.notify();
                                                        },
                                                    ))
                                            },
                                        )),
                                )
                                .child(
                                    h_flex()
                                        .min_w_0()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_2()
                                        .pt_1()
                                        .child(
                                            Button::new("sub-extend-1m-btn")
                                                .outline()
                                                .small()
                                                .icon(IconName::Gift)
                                                .label("+1 month (+Veteran bonuses)")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.extend_selected_subscription(
                                                        1, window, cx,
                                                    );
                                                })),
                                        )
                                        .child(
                                            Button::new("sub-revoke-btn")
                                                .danger()
                                                .small()
                                                .disabled(!has_data)
                                                .label("Revoke & reset")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.revoke_selected_subscription(window, cx);
                                                })),
                                        ),
                                ),
                        ),
                )
            })
            .into_any_element()
    }

    fn render_tab_profile_currencies(
        &self,
        user: &UserSummary,
        form_cols: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        v_flex()
            .min_w_0()
            .gap_5()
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
                                    .child("Profile & progression"),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .flex_wrap()
                                    .child(
                                        Button::new("quick-complete-tutorial-btn")
                                            .outline()
                                            .xsmall()
                                            .label("Complete tutorial (99)")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.quick_complete_tutorial(window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("quick-refill-stamina-btn")
                                            .outline()
                                            .xsmall()
                                            .label("Refill LP / AP")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.quick_refill_lp_ap(window, cx);
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        Form::new()
                            .label_layout(Axis::Vertical)
                            .columns(form_cols)
                            .child(
                                Field::new()
                                    .label("Player name")
                                    .description("1 to 10 characters")
                                    .child(Input::new(&self.prop_name_input).small()),
                            )
                            .child(
                                Field::new()
                                    .label("Nickname")
                                    .description("1 to 10 characters")
                                    .child(Input::new(&self.prop_nickname_input).small()),
                            )
                            .child(
                                Field::new()
                                    .label("Profile bio")
                                    .description("Up to 60 characters")
                                    .col_span(form_cols as u16)
                                    .child(Input::new(&self.prop_message_input).small()),
                            )
                            .child(
                                Field::new()
                                    .label("Rank (1-320)")
                                    .description("Syncs EXP and friend cap from masterdata")
                                    .child(Input::new(&self.prop_rank_input).small()),
                            )
                            .child(
                                Field::new()
                                    .label("Tutorial phase")
                                    .description("1 = Name Input .. 99 = Complete")
                                    .child(Input::new(&self.prop_tutorial_phase_input).small()),
                            ),
                    )
                    .child(
                        v_flex()
                            .min_w_0()
                            .pt_3()
                            .gap_3()
                            .border_t_1()
                            .border_color(theme.border)
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(theme.foreground)
                                    .child("Currencies & stamina"),
                            )
                            .child(
                                Form::new()
                                    .label_layout(Axis::Vertical)
                                    .columns(form_cols)
                                    .child(
                                        Field::new()
                                            .label("Free Star Gems")
                                            .child(Input::new(&self.prop_gems_input).small()),
                                    )
                                    .child(
                                        Field::new()
                                            .label("Gold")
                                            .child(Input::new(&self.prop_gold_input).small()),
                                    )
                                    .child(
                                        Field::new()
                                            .label("Card EXP")
                                            .child(Input::new(&self.prop_card_exp_input).small()),
                                    )
                                    .child(
                                        Field::new()
                                            .label("Member Coins")
                                            .description("Member Coin shop currency")
                                            .child(
                                                Input::new(&self.prop_member_coin_input).small(),
                                            ),
                                    )
                                    .child(
                                        Field::new()
                                            .label("Bonus LP")
                                            .description("Stored above natural stamina cap")
                                            .child(Input::new(&self.prop_bonus_lp_input).small()),
                                    )
                                    .child(
                                        Field::new()
                                            .label("Training AP")
                                            .description("Available training attempts")
                                            .child(Input::new(&self.prop_ap_input).small()),
                                    )
                                    .footer(
                                        Button::new("save-account-props-btn")
                                            .primary()
                                            .small()
                                            .icon(IconName::Check)
                                            .label("Save properties")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.save_account_properties(window, cx);
                                            })),
                                    ),
                            ),
                    ),
            )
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
                                    .child("Transfer code (multi-device link)"),
                            )
                            .child(if self.selected_has_transfer_code {
                                Pill::success().small().child("Set")
                            } else {
                                Pill::warning().small().child("Not set")
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!(
                                "Transfer ID: {} | Sign in on another device via Title Screen -> Menu -> Data Link -> Transfer ID.",
                                user.user_id
                            )),
                    )
                    .child(
                        h_flex()
                            .min_w_0()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_48()
                                    .child(Input::new(&self.transfer_code_input).small()),
                            )
                            .child(
                                Button::new("save-transfer-code-btn")
                                    .outline()
                                    .small()
                                    .icon(IconName::Check)
                                    .label("Save code")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_existing_transfer_code(false, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("gen-save-transfer-code-btn")
                                    .outline()
                                    .small()
                                    .icon(IconName::RefreshCw)
                                    .label("Generate random")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_existing_transfer_code(true, window, cx);
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_tab_present_box(
        &self,
        form_cols: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let selected_doc = content_type_doc(self.selected_present_type);
        let is_scalar_currency = selected_doc.is_some_and(|d| d.is_scalar_currency());
        let id_hint = selected_doc
            .map(|d| d.id_rule)
            .unwrap_or("Pick an item category above or load a verified preset.");
        let type_hint = selected_doc
            .map(|d| {
                if d.is_scalar_currency() {
                    format!("Direct currency ({}). No Item ID needed.", d.category)
                } else {
                    format!(
                        "Type {} ({}). Use a preset above or Browse IDs in Help.",
                        d.id, d.category
                    )
                }
            })
            .unwrap_or_else(|| "Choose what kind of gift to send".to_string());

        let entity_bundles = cx.entity().downgrade();
        let bundles_dropdown = Button::new("bulk-present-bundles-btn")
            .outline()
            .small()
            .icon(IconName::Gift)
            .label("Bulk bundles")
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                for bundle in DELIVERABLE_ITEM_BUNDLES {
                    let entity = entity_bundles.clone();
                    menu = menu.item(PopupMenuItem::new(bundle.name).on_click(
                        move |_, window, cx| {
                            let _ = entity.update(cx, |panel, cx| {
                                panel.deliver_bundle(bundle, window, cx);
                            });
                        },
                    ));
                }
                menu
            });

        let entity_presets = cx.entity().downgrade();
        let presets_dropdown = Button::new("quick-present-presets-btn")
            .outline()
            .small()
            .icon(IconName::Gift)
            .label("Quick presets")
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                for (label, ct, cid, amt) in QUICK_PRESENT_PRESETS {
                    let entity = entity_presets.clone();
                    menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        let _ = entity.update(cx, |panel, cx| {
                            panel.prefill_present(ct, cid, amt, label, window, cx);
                        });
                    }));
                }
                menu
            });

        v_flex()
            .min_w_0()
            .gap_5()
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
                                    .child("Send present"),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .flex_wrap()
                                    .child(bundles_dropdown)
                                    .child(presets_dropdown)
                                    .child(
                                        Button::new("open-item-guide-btn")
                                            .ghost()
                                            .small()
                                            .icon(IconName::BookOpen)
                                            .label("Browse IDs")
                                            .on_click(cx.listener(|_, _, _, cx| {
                                                cx.emit(AccountsEvent::OpenHelpResourcesItems);
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        Form::new()
                            .label_layout(Axis::Vertical)
                            .columns(form_cols)
                            .child(
                                Field::new()
                                    .label(format!(
                                        "Verified item preset ({} items)",
                                        DELIVERABLE_ITEM_PRESETS.len()
                                    ))
                                    .description(
                                        "Search by item name, member, macaron color, category, or ID",
                                    )
                                    .col_span(form_cols as u16)
                                    .child(
                                        Select::new(&self.present_preset_select)
                                            .id("present-preset-select")
                                            .small()
                                            .cleanable(true)
                                            .highlight_matches(true)
                                            .search_placeholder(
                                                "Search items, members, macarons, or IDs...",
                                            )
                                            .placeholder("Search or pick a verified item preset..."),
                                    ),
                            )
                            .child(
                                Field::new()
                                    .label("Item category")
                                    .description(type_hint)
                                    .col_span(form_cols as u16)
                                    .child(
                                        Select::new(&self.present_type_select)
                                            .id("present-content-type-select")
                                            .small()
                                            .highlight_matches(true)
                                            .search_placeholder("Filter item categories...")
                                            .placeholder("Choose a gift category"),
                                    ),
                            )
                            .child(if is_scalar_currency {
                                Field::new()
                                    .label("Item / Card ID")
                                    .description(id_hint)
                                    .col_span(form_cols as u16)
                                    .child(
                                        div()
                                            .px_3()
                                            .py_2()
                                            .rounded(theme.radius)
                                            .border_1()
                                            .border_color(theme.border)
                                            .bg(theme.secondary)
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(
                                                "Not required for currencies (sent automatically as 0).",
                                            ),
                                    )
                            } else {
                                Field::new()
                                    .label("Item / Card ID")
                                    .description(id_hint)
                                    .col_span(form_cols as u16)
                                    .child(
                                        h_flex()
                                            .min_w_0()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .child(Input::new(&self.present_id_input).small()),
                                            )
                                            .child(
                                                div().flex_shrink_0().child(
                                                    Button::new("browse-ids-inline-btn")
                                                        .outline()
                                                        .small()
                                                        .icon(IconName::BookOpen)
                                                        .label("Browse IDs")
                                                        .on_click(cx.listener(|_, _, _, cx| {
                                                            cx.emit(
                                                                AccountsEvent::OpenHelpResourcesItems,
                                                            );
                                                        })),
                                                ),
                                            ),
                                    )
                            })
                            .child(
                                Field::new()
                                    .label("Quantity")
                                    .child(Input::new(&self.present_amount_input).small()),
                            )
                            .child(
                                Field::new()
                                    .label("Present message")
                                    .child(Input::new(&self.present_title_input).small()),
                            )
                            .footer(
                                Button::new("deliver-present-btn")
                                    .primary()
                                    .small()
                                    .icon(IconName::Gift)
                                    .label("Deliver present")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.deliver_present(window, cx);
                                    })),
                            ),
                    ),
            )
            .child(
                v_flex()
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
                                    .child("Pending presents"),
                            )
                            .child(
                                Pill::secondary().small().child(SharedString::from(format!(
                                    "{} queued",
                                    self.selected_presents.len()
                                ))),
                            ),
                    )
                    .child(if self.selected_presents.is_empty() {
                        div()
                            .p_4()
                            .rounded(theme.radius)
                            .border_1()
                            .border_color(theme.border)
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child("No unclaimed presents in u_present for this account.")
                            .into_any_element()
                    } else {
                        v_flex()
                            .min_w_0()
                            .rounded(theme.radius)
                            .border_1()
                            .border_color(theme.border)
                            .children(self.selected_presents.iter().map(|p| {
                                h_flex()
                                    .id(("present-row", p.present_id as usize))
                                    .min_w_0()
                                    .px_3()
                                    .py_2()
                                    .gap_3()
                                    .justify_between()
                                    .items_center()
                                    .border_b_1()
                                    .border_color(theme.border)
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .gap_0p5()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .text_color(theme.foreground)
                                                    .truncate()
                                                    .child(p.title.clone()),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_family(theme.mono_font_family.clone())
                                                    .text_color(theme.muted_foreground)
                                                    .truncate()
                                                    .child(format!(
                                                        "present #{} | type {} ({}) | id {}",
                                                        p.present_id,
                                                        p.content_type,
                                                        content_type_label(p.content_type),
                                                        p.content_id
                                                    )),
                                            ),
                                    )
                                    .child(
                                        div().flex_shrink_0().child(
                                            Pill::primary().small().child(SharedString::from(
                                                format!("x{}", format_commas(p.content_amount)),
                                            )),
                                        ),
                                    )
                            }))
                            .into_any_element()
                    }),
            )
            .into_any_element()
    }

    fn render_tab_transactions(
        &self,
        user: &UserSummary,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let query = self.tx_search_input.read(cx).value().trim().to_ascii_lowercase();
        let source: &[BillingReceiptRecord] = if self.tx_scope_all {
            &self.all_receipts
        } else {
            &self.selected_receipts
        };
        let filtered: Vec<&BillingReceiptRecord> = source
            .iter()
            .filter(|r| {
                if query.is_empty() {
                    return true;
                }
                r.order_id.to_ascii_lowercase().contains(&query)
                    || r.sku.to_ascii_lowercase().contains(&query)
                    || r.title.to_ascii_lowercase().contains(&query)
                    || r.item_type.to_ascii_lowercase().contains(&query)
                    || r.user_id.to_string().contains(&query)
            })
            .collect();

        let account_count = self.selected_receipts.len();
        let all_count = self.all_receipts.len();
        let shown_count = filtered.len();
        let scope_ix = usize::from(self.tx_scope_all);
        let theme = cx.theme();

        v_flex()
            .min_w_0()
            .gap_4()
            .child(
                v_flex()
                    .min_w_0()
                    .p_4()
                    .gap_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.group_box)
                    .child(
                        h_flex()
                            .min_w_0()
                            .flex_wrap()
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w(gpui_kit::px(210.))
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_semibold()
                                            .text_color(theme.foreground)
                                            .child("IAP & Private Exchange History"),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(format!(
                                                "Search by Transaction ID (ELK-...), SKU, item title, or account ID. Showing {} of {}.",
                                                format_commas(shown_count as i32),
                                                format_commas(source.len() as i32),
                                            )),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .flex_shrink_0()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        TabBar::new("tx-scope-tabs")
                                            .segmented()
                                            .small()
                                            .selected_index(scope_ix)
                                            .on_click(cx.listener(|this, ix, _, cx| {
                                                this.tx_scope_all = *ix == 1;
                                                cx.notify();
                                            }))
                                            .child(Tab::new().label(format!(
                                                "Account #{} ({})",
                                                user.user_id, account_count
                                            )))
                                            .child(Tab::new().label(format!(
                                                "All accounts ({})",
                                                all_count
                                            ))),
                                    )
                                    .child(
                                        Button::new("tx-refresh-btn")
                                            .outline()
                                            .small()
                                            .icon(IconName::RefreshCw)
                                            .label("Refresh")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.reload_users_from_store(window, cx);
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        Input::new(&self.tx_search_input)
                            .small()
                            .cleanable(true),
                    )
                    .child(if filtered.is_empty() {
                        div()
                            .py_6()
                            .child(
                                Empty::new().header(
                                    EmptyHeader::new()
                                        .media(
                                            EmptyMedia::new()
                                                .with_variant(EmptyMediaVariant::Icon)
                                                .child(Icon::new(IconName::File)),
                                        )
                                        .title(EmptyTitle::new().child(if query.is_empty() {
                                            "No IAP transactions recorded"
                                        } else {
                                            "No matching transactions"
                                        }))
                                        .description(EmptyDescription::new().child(
                                            if query.is_empty() {
                                                "Purchases made via the in-game Shop or Private Exchange appear here with their ELK transaction ID."
                                            } else {
                                                "Try clearing the filter or switching to All accounts to look up a transaction ID across every player."
                                            },
                                        )),
                                ),
                            )
                            .into_any_element()
                    } else {
                        v_flex()
                            .min_w_0()
                            .gap_2()
                            .children(filtered.into_iter().enumerate().map(|(ix, r)| {
                                let order_id = r.order_id.clone();
                                let order_id_copy = order_id.clone();
                                let status_tag = if r.is_finalized() {
                                    Pill::success().small().child(r.status_label())
                                } else {
                                    Pill::warning().small().child(r.status_label())
                                };
                                let paid_text = format!(
                                    "{} {}",
                                    format_commas(r.payment_amount),
                                    r.currency_label()
                                );
                                let balance_text = format!(
                                    "{} {}",
                                    format_commas(r.remaining_balance),
                                    r.currency_label()
                                );
                                let deliveries = r.deliveries();
                                let deliveries_text = if deliveries.is_empty() {
                                    "No delivery notes".to_string()
                                } else {
                                    deliveries.join(", ")
                                };
                                let item_kind = if r.item_type.eq_ignore_ascii_case("subs") {
                                    "Subscription"
                                } else {
                                    "In-App"
                                };
                                let uid_target = r.user_id;
                                let show_account_badge = self.tx_scope_all;

                                v_flex()
                                    .id(("tx-receipt-card", ix))
                                    .min_w_0()
                                    .p_3()
                                    .gap_2()
                                    .rounded_md()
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
                                                h_flex()
                                                    .min_w_0()
                                                    .flex_wrap()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .font_semibold()
                                                            .font_family(
                                                                theme.mono_font_family.clone(),
                                                            )
                                                            .text_color(theme.foreground)
                                                            .child(order_id),
                                                    )
                                                    .child(status_tag)
                                                    .child(
                                                        Pill::secondary()
                                                            .small()
                                                            .child(item_kind),
                                                    )
                                                    .when(show_account_badge, |el| {
                                                        el.child(
                                                            Button::new(("tx-open-uid", ix))
                                                                .ghost()
                                                                .xsmall()
                                                                .label(format!("#{uid_target}"))
                                                                .on_click(cx.listener(
                                                                    move |this, _, window, cx| {
                                                                        this.selected_user_id =
                                                                            Some(uid_target);
                                                                        this.refresh_selected_user_details(
                                                                            window, cx,
                                                                        );
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                        )
                                                    }),
                                            )
                                            .child(
                                                h_flex()
                                                    .flex_shrink_0()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .font_family(
                                                                theme.mono_font_family.clone(),
                                                            )
                                                            .text_color(theme.muted_foreground)
                                                            .child(format_unix_utc(r.created_at)),
                                                    )
                                                    .child(
                                                        Button::new(("tx-copy-id", ix))
                                                            .outline()
                                                            .xsmall()
                                                            .icon(IconName::Copy)
                                                            .label("Copy ID")
                                                            .on_click(move |_, window, cx| {
                                                                cx.write_to_clipboard(
                                                                    ClipboardItem::new_string(
                                                                        order_id_copy.clone(),
                                                                    ),
                                                                );
                                                                window.push_notification(
                                                                    Notification::success(format!(
                                                                        "Copied {}",
                                                                        order_id_copy
                                                                    ))
                                                                    .title("Transaction ID copied"),
                                                                    cx,
                                                                );
                                                            }),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .min_w_0()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .text_sm()
                                                    .font_medium()
                                                    .text_color(theme.foreground)
                                                    .truncate()
                                                    .child(r.title.clone()),
                                            )
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .text_xs()
                                                    .font_family(theme.mono_font_family.clone())
                                                    .text_color(theme.muted_foreground)
                                                    .child(r.sku.clone()),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .min_w_0()
                                            .flex_wrap()
                                            .items_center()
                                            .gap_x_4()
                                            .gap_y_1()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(format!("Paid: {paid_text}"))
                                            .child(format!("Balance after: {balance_text}"))
                                            .child(format!("Delivered: {deliveries_text}")),
                                    )
                            }))
                            .into_any_element()
                    }),
            )
            .into_any_element()
    }

    fn render_tab_moderation_access(
        &self,
        form_cols: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let is_banned = self.selected_active_ban.is_some();

        v_flex()
            .min_w_0()
            .gap_5()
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
                                    .child("Suspension & warnings"),
                            )
                            .child(if is_banned {
                                Pill::danger().small().child("Suspended")
                            } else {
                                Pill::success().small().child("Active")
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(
                                "Full suspension disconnects the client immediately, displays your notice in-game, and returns them to the Title screen.",
                            ),
                    )
                    .child(
                        Form::new()
                            .label_layout(Axis::Vertical)
                            .columns(form_cols)
                            .child(
                                Field::new().label("Action type").child(
                                    Select::new(&self.ban_kind_select)
                                        .id("account-ban-kind-select")
                                        .small(),
                                ),
                            )
                            .child(
                                Field::new().label("Duration").child(
                                    Select::new(&self.ban_duration_select)
                                        .id("account-ban-duration-select")
                                        .small(),
                                ),
                            )
                            .child(
                                Field::new()
                                    .label("In-game popup title")
                                    .child(Input::new(&self.ban_title_input).small()),
                            )
                            .child(
                                Field::new()
                                    .label("Player-visible reason")
                                    .child(Input::new(&self.ban_reason_input).small()),
                            )
                            .footer(
                                h_flex()
                                    .flex_wrap()
                                    .gap_2()
                                    .child(
                                        Button::new("ban-account-btn")
                                            .danger()
                                            .small()
                                            .icon(IconName::TriangleAlert)
                                            .label(if self.selected_ban_kind == BAN_KIND_WARNING {
                                                "Send warning"
                                            } else {
                                                "Ban & kick"
                                            })
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.apply_ban_to_selected_user(window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("kick-session-btn")
                                            .outline()
                                            .small()
                                            .label("Kick session")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.kick_selected_user_session(window, cx);
                                            })),
                                    )
                                    .when(is_banned, |el| {
                                        el.child(
                                            Button::new("unban-account-btn")
                                                .primary()
                                                .small()
                                                .icon(IconName::Check)
                                                .label("Unban account")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.unban_selected_user(window, cx);
                                                })),
                                        )
                                    }),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(theme.foreground)
                            .child(format!(
                                "Observed IPs & devices ({})",
                                self.selected_devices.len()
                            )),
                    )
                    .child(if self.selected_devices.is_empty() {
                        div()
                            .p_4()
                            .rounded(theme.radius)
                            .border_1()
                            .border_color(theme.border)
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("No recent devices or IPs recorded for this account.")
                            .into_any_element()
                    } else {
                        v_flex()
                            .min_w_0()
                            .gap_1p5()
                            .children(self.selected_devices.iter().enumerate().map(|(ix, dev)| {
                                let ip = dev.last_ip.clone();
                                let is_loopback = ip.is_empty() || is_loopback_target(&ip);
                                let dev_desc = format!(
                                    "IP: {} | Device: {} | Last seen: {}",
                                    if ip.is_empty() { "-" } else { ip.as_str() },
                                    if dev.device_name.is_empty() {
                                        "-"
                                    } else {
                                        dev.device_name.as_str()
                                    },
                                    format_unix_utc(dev.last_seen_at)
                                );
                                h_flex()
                                    .id(("device-hist-row", ix))
                                    .min_w_0()
                                    .justify_between()
                                    .items_center()
                                    .gap_2()
                                    .px_3()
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
                                            .child(dev_desc),
                                    )
                                    .child(if is_loopback {
                                        Pill::secondary()
                                            .small()
                                            .child("Loopback (ADB)")
                                            .into_any_element()
                                    } else {
                                        let ip_for_ban = ip.clone();
                                        Button::new(("ban-dev-ip-btn", ix))
                                            .outline()
                                            .xsmall()
                                            .label("Ban IP")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.ban_device_ip(ip_for_ban.clone(), window, cx);
                                            }))
                                            .into_any_element()
                                    })
                            }))
                            .into_any_element()
                    }),
            )
            .when(!self.recent_audit_entries.is_empty(), |el| {
                el.child(
                    v_flex()
                        .min_w_0()
                        .gap_1p5()
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .text_color(theme.muted_foreground)
                                .child("Recent moderation audit log"),
                        )
                        .children(self.recent_audit_entries.iter().take(6).map(|entry| {
                            h_flex()
                                .id(("audit-row", entry.id as usize))
                                .min_w_0()
                                .justify_between()
                                .items_center()
                                .gap_2()
                                .px_2()
                                .py_1()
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
                                        .child(format!(
                                            "{} | {} | {} {}:{}",
                                            format_unix_utc(entry.ts),
                                            entry.actor,
                                            entry.action,
                                            entry.target_type,
                                            entry.target_id
                                        )),
                                )
                        })),
                )
            })
            .into_any_element()
    }

    fn render_detail(
        &self,
        _snap: &RuntimeSnapshot,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let Some(user) = self.selected_user() else {
            return div()
                .flex_1()
                .min_w_0()
                .p_8()
                .child(
                    Empty::new().header(
                        EmptyHeader::new()
                            .media(
                                EmptyMedia::new()
                                    .with_variant(EmptyMediaVariant::Icon)
                                    .child(Icon::new(IconName::Users)),
                            )
                            .title(EmptyTitle::new().child("Select an account"))
                            .description(EmptyDescription::new().child(
                                "Choose an account from the list to manage All Stars Pass, edit properties, deliver presents, or moderate access.",
                            )),
                    ),
                )
                .into_any_element();
        };

        let header_actions: AnyElement = if compact {
            let entity_export = cx.entity().downgrade();
            let entity_delete = cx.entity().downgrade();
            Button::new("account-actions-dropdown")
                .outline()
                .small()
                .icon(IconName::Ellipsis)
                .label("Actions")
                .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                    let entity_export = entity_export.clone();
                    let entity_delete = entity_delete.clone();
                    menu.item(
                        PopupMenuItem::new("Export JSON")
                            .icon(Icon::new(IconName::Download))
                            .on_click(move |_, window, cx| {
                                let _ = entity_export.update(cx, |panel, cx| {
                                    panel.export_selected_user(window, cx);
                                });
                            }),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new("Delete account")
                            .icon(Icon::new(IconName::ArchiveX))
                            .on_click(move |_, window, cx| {
                                let _ = entity_delete.update(cx, |panel, cx| {
                                    panel.confirm_delete_selected_user(window, cx);
                                });
                            }),
                    )
                })
                .into_any_element()
        } else {
            h_flex()
                .gap_2()
                .flex_shrink_0()
                .child(
                    Button::new("export-account-btn")
                        .outline()
                        .small()
                        .icon(IconName::Download)
                        .label("Export JSON")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.export_selected_user(window, cx);
                        })),
                )
                .child(
                    Button::new("delete-account-btn")
                        .danger()
                        .small()
                        .icon(IconName::ArchiveX)
                        .label("Delete")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.confirm_delete_selected_user(window, cx);
                        })),
                )
                .into_any_element()
        };

        let form_cols = if compact { 1 } else { 2 };
        let pass_summary_label = match self.selected_subscription.as_ref() {
            Some(sub) if sub.active => format!("{} ({}m)", sub.tier_name, sub.continue_count),
            _ => "No active pass".to_string(),
        };

        let tab_body = match self.active_detail_tab {
            AccountDetailTab::OverviewPass => self.render_tab_overview_pass(user, cx),
            AccountDetailTab::ProfileCurrencies => {
                self.render_tab_profile_currencies(user, form_cols, cx)
            }
            AccountDetailTab::PresentBox => self.render_tab_present_box(form_cols, cx),
            AccountDetailTab::Transactions => self.render_tab_transactions(user, cx),
            AccountDetailTab::ModerationAccess => self.render_tab_moderation_access(form_cols, cx),
        };
        let theme = cx.theme();

        div()
            .id("accounts-detail-scroll")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .min_w_0()
                    .p_5()
                    .gap_4()
                    .child(
                        h_flex()
                            .min_w_0()
                            .flex_wrap()
                            .justify_between()
                            .items_center()
                            .gap_3()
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
                                                    .min_w_0()
                                                    .text_lg()
                                                    .font_semibold()
                                                    .text_color(theme.foreground)
                                                    .truncate()
                                                    .child(user.name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_family(theme.mono_font_family.clone())
                                                    .text_color(theme.muted_foreground)
                                                    .child(format!("#{}", user.user_id)),
                                            )
                                            .child(if self.selected_active_ban.is_some() {
                                                Pill::danger().small().child("Suspended")
                                            } else {
                                                Pill::success().small().child("Active")
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_family(theme.mono_font_family.clone())
                                            .text_color(theme.muted_foreground)
                                            .truncate()
                                            .child(format!(
                                                "Rank {} | {} Gems | {} Gold | Pass: {}",
                                                format_commas(user.rank),
                                                format_commas(user.free_sns_coin),
                                                format_commas(user.game_money),
                                                pass_summary_label
                                            )),
                                    ),
                            )
                            .child(div().flex_shrink_0().child(header_actions)),
                    )
                    .when_some(self.selected_active_ban.clone(), |el, ban| {
                        el.child(
                            Alert::error(
                                "account-active-ban-alert",
                                format!(
                                    "Ban #{} ({}) | Expires: {} | By: {} | Reason: {}",
                                    ban.ban_id,
                                    ban.title,
                                    ban.format_expiry_utc(),
                                    ban.created_by,
                                    ban.reason
                                ),
                            )
                            .title("Account currently suspended (HTTP 403 Caution active)"),
                        )
                    })
                    .when_some(self.last_export_path.clone(), |el, path| {
                        el.child(
                            Alert::info(
                                "export-success-alert",
                                format!("Account snapshot written to {}", path),
                            )
                            .title("Export complete"),
                        )
                    })
                    .when_some(
                        self.last_transfer_credentials
                            .as_ref()
                            .filter(|(cred_uid, _)| *cred_uid == user.user_id)
                            .cloned(),
                        |el, (cred_uid, code)| {
                            el.child(
                                Alert::info(
                                    "transfer-creds-alert",
                                    format!(
                                        "Transfer ID: {} | Transfer Password: {} (In SIFAS: Title Screen -> Menu -> Data Link -> Transfer ID)",
                                        cred_uid, code
                                    ),
                                )
                                .title("Active account transfer credentials"),
                            )
                        },
                    )
                    .child(
                        TabBar::new("accounts-detail-tabs")
                            .segmented()
                            .small()
                            .w_full()
                            .min_w_0()
                            .menu(true)
                            .selected_index(self.active_detail_tab.to_ix())
                            .on_click(cx.listener(|this, ix, _, cx| {
                                this.active_detail_tab = AccountDetailTab::from_ix(*ix);
                                cx.notify();
                            }))
                            .child(Tab::new().label("Overview & Pass"))
                            .child(Tab::new().label("Profile & Currency"))
                            .child(Tab::new().label(format!(
                                "Present Box ({})",
                                self.selected_presents.len()
                            )))
                            .child(Tab::new().label(format!(
                                "Transactions ({})",
                                self.selected_receipts.len()
                            )))
                            .child(Tab::new().label("Moderation")),
                    )
                    .child(tab_body),
            )
            .into_any_element()
    }
}

impl Render for AccountsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let compact = window.viewport_size().width < window.rem_size() * 78.0;

        if self.loading {
            return v_flex()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .gap_3()
                .child(Spinner::new().large())
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child("Opening userdata.db..."),
                )
                .into_any_element();
        }

        if let Some(err) = self.load_error.clone() {
            return div()
                .p_6()
                .child(
                    Alert::warning(
                        "accounts-load-err",
                        format!(
                            "Server directories were not found. Open Settings -> Data Paths to point IdolFestive to where your server files are stored.\n\nDetails: {}",
                            err
                        ),
                    )
                    .title("Server directories not configured"),
                )
                .into_any_element();
        }

        let Some(snap) = self.snapshot.as_ref().cloned() else {
            return div().into_any_element();
        };

        h_flex()
            .items_stretch()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(self.render_user_list(compact, cx))
            .child(self.render_detail(&snap, compact, cx))
            .into_any_element()
    }
}
