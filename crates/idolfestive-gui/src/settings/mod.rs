use crate::app_state::{LoadStatus, RuntimeSnapshot};
use crate::help_resources::format_commas;
use crate::pill::Pill;
use idolfestive_clientdb::LocalCdnStore;
use idolfestive_core::{
    AuthorizedClientsStore, ControlIdentity, ControlScope, DEFAULT_CDN_URL,
    DEFAULT_SUBSCRIPTION_COIN_PRICE, DEFAULT_SUBSCRIPTION_GOLD_PRICE, DiscoveredApkClient,
    LanPairGrantPayload, MIN_ADMIN_PASSWORD_LEN, PairingBlob, RegionInitMode, RsaKeys,
    RuntimeConfig, RuntimeEnvironment, ServerRunMode, SubscriptionMode, authorized_clients_path,
    compute_pairing_sas, control_identity_path, decode_public_key, detect_local_lan_ipv4,
    perform_lan_handshake_pair_to_apk, sniff_wlan_apk_clients,
};
use idolfestive_userdata::{
    CrashPayloadInspection, CrashReportRecord, DEFAULT_CRASH_PREVIEW_MAX_BYTES, format_unix_utc,
    inspect_crash_payload, resolve_safe_crash_payload_path,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, IndexPath, Sizable as _, StyledExt as _, Theme,
    ThemeMode, WindowExt as _,
    alert::Alert,
    button::{Button, ButtonVariants as _},
    form::{Field, Form},
    h_flex,
    input::{Input, InputState},
    notification::Notification,
    radio::RadioGroup,
    scroll::ScrollableElement as _,
    select::{Select, SelectEvent, SelectItem, SelectState},
    spinner::Spinner,
    switch::Switch,
    tab::{Tab, TabBar},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Axis, ClipboardItem, Context, Entity, EventEmitter,
    InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div,
    px,
};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub enum SettingsEvent {
    ConfigSaved(RuntimeConfig),
    OpenSetupWizard,
}

const RESOURCE_MODES: [&str; 3] = ["comfortable", "free", "original"];
const CDN_MODES: [&str; 4] = ["nothing", "mapped_file", "has_range_api", "static_file"];
const SERVER_RUN_MODES: [&str; 3] = ["auto", "daemon", "foreground"];
const REGION_MODES: [RegionInitMode; 3] = [
    RegionInitMode::All,
    RegionInitMode::EnOnly,
    RegionInitMode::JpOnly,
];
const SUBSCRIPTION_MODES: [SubscriptionMode; 2] =
    [SubscriptionMode::FreeAuto, SubscriptionMode::InGameExchange];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrustedCdnId {
    Custom,
    LocalTls,
}

#[derive(Debug, Clone)]
struct TrustedCdnOption {
    id: TrustedCdnId,
    label: &'static str,
    url: &'static str,
    capability: &'static str,
    detail: &'static str,
}

impl SelectItem for TrustedCdnOption {
    type Value = TrustedCdnId;

    fn title(&self) -> SharedString {
        SharedString::from(self.label)
    }

    fn value(&self) -> &Self::Value {
        &self.id
    }
}

const TRUSTED_CDN_OPTIONS: [TrustedCdnOption; 2] = [
    TrustedCdnOption {
        id: TrustedCdnId::Custom,
        label: "Custom CDN URL...",
        url: "",
        capability: "nothing",
        detail: "Enter any custom HTTP(S) asset mirror base URL",
    },
    TrustedCdnOption {
        id: TrustedCdnId::LocalTls,
        label: "Self-hosted HTTPS (idolfestive_tls)",
        url: "idolfestive_tls",
        capability: "mapped_file",
        detail: "Serve local archive/files over HTTPS behind a TLS reverse proxy",
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailsafeCdnId {
    Custom,
}

#[derive(Debug, Clone)]
struct FailsafeCdnOption {
    id: FailsafeCdnId,
    label: &'static str,
    url: &'static str,
    detail: &'static str,
}

impl SelectItem for FailsafeCdnOption {
    type Value = FailsafeCdnId;

    fn title(&self) -> SharedString {
        SharedString::from(self.label)
    }

    fn value(&self) -> &Self::Value {
        &self.id
    }
}

const FAILSAFE_CDN_OPTIONS: [FailsafeCdnOption; 1] = [FailsafeCdnOption {
    id: FailsafeCdnId::Custom,
    label: "Custom Failsafe CDN URL...",
    url: "",
    detail: "Enter a custom HTTP(S) mirror URL ending in /static/",
}];

fn trusted_cdn_option(id: TrustedCdnId) -> &'static TrustedCdnOption {
    TRUSTED_CDN_OPTIONS
        .iter()
        .find(|opt| opt.id == id)
        .unwrap_or(&TRUSTED_CDN_OPTIONS[0])
}

fn failsafe_cdn_option(id: FailsafeCdnId) -> &'static FailsafeCdnOption {
    FAILSAFE_CDN_OPTIONS
        .iter()
        .find(|opt| opt.id == id)
        .unwrap_or(&FAILSAFE_CDN_OPTIONS[0])
}

fn classify_cdn_url(url: &str) -> (bool, TrustedCdnId) {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("idolfestive")
        || trimmed.eq_ignore_ascii_case("local")
        || trimmed.eq_ignore_ascii_case("idolfestive")
    {
        return (false, TrustedCdnId::Custom);
    }
    if trimmed.eq_ignore_ascii_case("idolfestive_tls")
        || trimmed.eq_ignore_ascii_case("idolfestive_tls")
    {
        return (true, TrustedCdnId::LocalTls);
    }
    (true, TrustedCdnId::Custom)
}

fn classify_failsafe_cdn_url(_url: &str) -> FailsafeCdnId {
    FailsafeCdnId::Custom
}

fn cdn_capability_index(cap: &str) -> usize {
    CDN_MODES.iter().position(|m| *m == cap).unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    General,
    DataPaths,
    AssetsCdn,
    GameplayPass,
    TelemetryNotice,
    WebAdmin,
}

impl SettingsTab {
    fn to_ix(self) -> usize {
        match self {
            Self::General => 0,
            Self::DataPaths => 1,
            Self::AssetsCdn => 2,
            Self::GameplayPass => 3,
            Self::TelemetryNotice => 4,
            Self::WebAdmin => 5,
        }
    }

    fn from_ix(ix: usize) -> Self {
        match ix {
            1 => Self::DataPaths,
            2 => Self::AssetsCdn,
            3 => Self::GameplayPass,
            4 => Self::TelemetryNotice,
            5 => Self::WebAdmin,
            _ => Self::General,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DataPathSlot {
    DbDir,
    StaticDir,
    GlDbDir,
    JpDbDir,
    InitJsonsDir,
    KeysDir,
}

pub struct SettingsPanel {
    workspace_root: PathBuf,
    snapshot: Option<Arc<RuntimeSnapshot>>,
    config_path: Option<PathBuf>,
    loaded_config: Option<RuntimeConfig>,
    load_error: Option<String>,
    loading: bool,
    active_tab: SettingsTab,
    show_advanced_cdn: bool,
    populating: bool,
    path_db_dir_input: Entity<InputState>,
    path_static_dir_input: Entity<InputState>,
    path_gl_db_dir_input: Entity<InputState>,
    path_jp_db_dir_input: Entity<InputState>,
    path_init_jsons_dir_input: Entity<InputState>,
    path_keys_dir_input: Entity<InputState>,
    path_picker_task: Option<Task<()>>,
    keygen_busy: bool,
    keygen_task: Option<Task<()>>,
    server_address_input: Entity<InputState>,
    cdn_server_input: Entity<InputState>,
    local_cdn_path_input: Entity<InputState>,
    trusted_cdn_select: Entity<SelectState<Vec<TrustedCdnOption>>>,
    _subscriptions: Vec<Subscription>,
    use_external_cdn: bool,
    selected_cdn_id: TrustedCdnId,
    cdn_fallback_enabled: bool,
    selected_failsafe_cdn_id: FailsafeCdnId,
    failsafe_cdn_select: Entity<SelectState<Vec<FailsafeCdnOption>>>,
    failsafe_cdn_url_input: Entity<InputState>,
    timezone_input: Entity<InputState>,
    tap_bond_input: Entity<InputState>,
    mission_mult_input: Entity<InputState>,
    maintenance_url_input: Entity<InputState>,
    resource_mode_idx: usize,
    subscription_mode_idx: usize,
    sub_gold_price_input: Entity<InputState>,
    sub_coin_price_input: Entity<InputState>,
    cdn_capability_idx: usize,
    server_run_mode_idx: usize,
    region_mode_idx: usize,
    tutorial_enabled: bool,
    telemetry_collect_enabled: bool,
    crash_retention_input: Entity<InputState>,
    recent_crashes: Vec<CrashReportRecord>,
    total_crash_count: i64,
    selected_crash_id: Option<i64>,
    selected_crash_inspection: Option<CrashPayloadInspection>,
    crash_view_hex: bool,
    server_notice_enabled: bool,
    server_notice_version_input: Entity<InputState>,
    server_notice_title_input: Entity<InputState>,
    server_notice_message_input: Entity<InputState>,
    web_admin_enabled: bool,
    control_rpc_enabled: bool,
    control_rpc_address_input: Entity<InputState>,
    server_control_identity: Option<ControlIdentity>,
    authorized_clients: AuthorizedClientsStore,
    pair_client_name_input: Entity<InputState>,
    pair_client_pubkey_input: Entity<InputState>,
    pair_client_host_input: Entity<InputState>,
    detected_lan_ip: Option<String>,
    pair_client_scope_idx: usize,
    last_pairing_blob: Option<String>,
    discovered_apks: Vec<DiscoveredApkClient>,
    lan_scan_busy: bool,
    lan_pair_busy: bool,
    lan_pair_status: Option<(bool, String)>,
    lan_pair_active_sas: Option<String>,
    show_manual_pair_fallback: bool,
    lan_pair_task: Option<Task<()>>,
    webadmin_user_input: Entity<InputState>,
    webadmin_pass_input: Entity<InputState>,
    webadmin_confirm_input: Entity<InputState>,
    cdn_picker_task: Option<Task<()>>,
    dirty: bool,
}

impl EventEmitter<SettingsEvent> for SettingsPanel {}

impl SettingsPanel {
    pub fn new(workspace_root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let path_db_dir_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Blank = workspace root (userdata.db, serverdata.db, backup/)")
        });
        let path_static_dir_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Blank = workspace/static (encrypted client DBs & manifests)")
        });
        let path_gl_db_dir_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Blank = workspace/assets/db/gl (Global masterdata.db)")
        });
        let path_jp_db_dir_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Optional: Blank = workspace/assets/db/jp (Japan masterdata.db)")
        });
        let path_init_jsons_dir_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Blank = workspace/server init jsons")
        });
        let path_keys_dir_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Blank = workspace root (privatekey.pem & publickey.pem)")
        });
        let server_address_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("0.0.0.0:8080"));
        let cdn_server_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("https://example.com/static/"));
        let local_cdn_path_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Select your sifas-*-cdn-assets-*.tar archive or unpacked asset folder")
        });
        let trusted_cdn_select = cx.new(|cx| {
            SelectState::new(
                TRUSTED_CDN_OPTIONS.to_vec(),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let _trusted_cdn_sub = cx.subscribe_in(
            &trusted_cdn_select,
            window,
            |this, _, event: &SelectEvent<Vec<TrustedCdnOption>>, window, cx| {
                if let SelectEvent::Confirm(Some(id)) = event {
                    this.apply_trusted_cdn_selection(*id, window, cx);
                }
            },
        );
        let failsafe_cdn_select = cx.new(|cx| {
            SelectState::new(
                FAILSAFE_CDN_OPTIONS.to_vec(),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let _failsafe_cdn_sub = cx.subscribe_in(
            &failsafe_cdn_select,
            window,
            |this, _, event: &SelectEvent<Vec<FailsafeCdnOption>>, window, cx| {
                if let SelectEvent::Confirm(Some(id)) = event {
                    this.apply_failsafe_cdn_selection(*id, window, cx);
                }
            },
        );
        let failsafe_cdn_url_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("https://example.com/static/")
        });
        let timezone_input = cx.new(|cx| InputState::new(window, cx).placeholder("Asia/Tokyo"));
        let tap_bond_input = cx.new(|cx| InputState::new(window, cx).placeholder("20"));
        let mission_mult_input = cx.new(|cx| InputState::new(window, cx).placeholder("1"));
        let sub_gold_price_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("10000000")
                .default_value(DEFAULT_SUBSCRIPTION_GOLD_PRICE.to_string())
        });
        let sub_coin_price_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("500")
                .default_value(DEFAULT_SUBSCRIPTION_COIN_PRICE.to_string())
        });
        let maintenance_url_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("http://127.0.0.1:8080/webui/admin/")
        });
        let webadmin_user_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("admin")
                .default_value("admin")
        });
        let webadmin_pass_input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Minimum 8 characters (hashed with Argon2id)")
        });
        let webadmin_confirm_input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Re-enter password to confirm")
        });
        let crash_retention_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("14")
                .default_value("14")
        });
        let server_notice_version_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("1")
                .default_value("1")
        });
        let server_notice_title_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Server Notice")
                .default_value("Server Notice")
        });
        let server_notice_message_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Welcome / rules / privacy notice shown once with native checkbox")
        });
        let control_rpc_address_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("127.0.0.1:8081")
                .default_value("127.0.0.1:8081")
        });
        let pair_client_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("My Android Phone"));
        let pair_client_pubkey_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("idolfestive-pub-v1:..."));
        let detected_lan_ip = detect_local_lan_ipv4();
        let default_pair_host = detected_lan_ip
            .clone()
            .unwrap_or_else(|| "127.0.0.1".to_string());
        let pair_client_host_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("WLAN IP (e.g. 192.168.1.50) or 127.0.0.1 (USB)")
                .default_value(default_pair_host)
        });

        let mut subscriptions = vec![_trusted_cdn_sub, _failsafe_cdn_sub];
        for input_entity in [
            &path_db_dir_input,
            &path_static_dir_input,
            &path_gl_db_dir_input,
            &path_jp_db_dir_input,
            &path_init_jsons_dir_input,
            &path_keys_dir_input,
            &server_address_input,
            &cdn_server_input,
            &local_cdn_path_input,
            &failsafe_cdn_url_input,
            &timezone_input,
            &tap_bond_input,
            &mission_mult_input,
            &maintenance_url_input,
            &sub_gold_price_input,
            &sub_coin_price_input,
            &crash_retention_input,
            &server_notice_version_input,
            &server_notice_title_input,
            &server_notice_message_input,
            &control_rpc_address_input,
        ] {
            subscriptions.push(cx.observe(input_entity, |this, _, cx| {
                if !this.populating {
                    cx.notify();
                }
            }));
        }

        Self {
            workspace_root,
            snapshot: None,
            config_path: None,
            loaded_config: None,
            load_error: None,
            loading: true,
            active_tab: SettingsTab::General,
            show_advanced_cdn: false,
            populating: false,
            path_db_dir_input,
            path_static_dir_input,
            path_gl_db_dir_input,
            path_jp_db_dir_input,
            path_init_jsons_dir_input,
            path_keys_dir_input,
            path_picker_task: None,
            keygen_busy: false,
            keygen_task: None,
            server_address_input,
            cdn_server_input,
            local_cdn_path_input,
            trusted_cdn_select,
            _subscriptions: subscriptions,
            use_external_cdn: false,
            selected_cdn_id: TrustedCdnId::Custom,
            cdn_fallback_enabled: false,
            selected_failsafe_cdn_id: FailsafeCdnId::Custom,
            failsafe_cdn_select,
            failsafe_cdn_url_input,
            timezone_input,
            tap_bond_input,
            mission_mult_input,
            maintenance_url_input,
            resource_mode_idx: 0,
            subscription_mode_idx: 0,
            sub_gold_price_input,
            sub_coin_price_input,
            cdn_capability_idx: cdn_capability_index("mapped_file"),
            server_run_mode_idx: 0,
            region_mode_idx: 0,
            tutorial_enabled: true,
            telemetry_collect_enabled: false,
            crash_retention_input,
            recent_crashes: Vec::new(),
            total_crash_count: 0,
            selected_crash_id: None,
            selected_crash_inspection: None,
            crash_view_hex: false,
            server_notice_enabled: false,
            server_notice_version_input,
            server_notice_title_input,
            server_notice_message_input,
            web_admin_enabled: false,
            control_rpc_enabled: false,
            control_rpc_address_input,
            server_control_identity: None,
            authorized_clients: AuthorizedClientsStore::default(),
            pair_client_name_input,
            pair_client_pubkey_input,
            pair_client_host_input,
            detected_lan_ip,
            pair_client_scope_idx: 0,
            last_pairing_blob: None,
            discovered_apks: Vec::new(),
            lan_scan_busy: false,
            lan_pair_busy: false,
            lan_pair_status: None,
            lan_pair_active_sas: None,
            show_manual_pair_fallback: false,
            lan_pair_task: None,
            webadmin_user_input,
            webadmin_pass_input,
            webadmin_confirm_input,
            cdn_picker_task: None,
            dirty: false,
        }
    }

    fn apply_trusted_cdn_selection(
        &mut self,
        id: TrustedCdnId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_cdn_id = id;
        let opt = trusted_cdn_option(id);
        if id != TrustedCdnId::Custom {
            self.cdn_server_input
                .update(cx, |s, cx| s.set_value(opt.url.to_string(), window, cx));
            self.cdn_capability_idx = cdn_capability_index(opt.capability);
        }
        self.dirty = true;
        cx.notify();
    }

    fn apply_failsafe_cdn_selection(
        &mut self,
        id: FailsafeCdnId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_failsafe_cdn_id = id;
        let opt = failsafe_cdn_option(id);
        if id != FailsafeCdnId::Custom {
            self.failsafe_cdn_url_input
                .update(cx, |s, cx| s.set_value(opt.url.to_string(), window, cx));
        }
        self.dirty = true;
        cx.notify();
    }

    fn toggle_external_cdn(
        &mut self,
        use_external: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.use_external_cdn = use_external;
        if use_external {
            let opt = trusted_cdn_option(self.selected_cdn_id);
            self.trusted_cdn_select.update(cx, |s, cx| {
                s.set_selected_value(&self.selected_cdn_id, window, cx)
            });
            if self.selected_cdn_id != TrustedCdnId::Custom {
                self.cdn_server_input
                    .update(cx, |s, cx| s.set_value(opt.url.to_string(), window, cx));
                self.cdn_capability_idx = cdn_capability_index(opt.capability);
            }
        } else {
            self.cdn_capability_idx = cdn_capability_index("mapped_file");
        }
        self.dirty = true;
        cx.notify();
    }

    fn toggle_cdn_fallback(&mut self, enabled: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.cdn_fallback_enabled = enabled;
        if enabled {
            self.failsafe_cdn_select.update(cx, |s, cx| {
                s.set_selected_value(&self.selected_failsafe_cdn_id, window, cx)
            });
            if self.selected_failsafe_cdn_id != FailsafeCdnId::Custom {
                let opt = failsafe_cdn_option(self.selected_failsafe_cdn_id);
                self.failsafe_cdn_url_input
                    .update(cx, |s, cx| s.set_value(opt.url.to_string(), window, cx));
            }
        }
        self.dirty = true;
        cx.notify();
    }

    pub fn open_data_paths_tab(&mut self, cx: &mut Context<Self>) {
        self.active_tab = SettingsTab::DataPaths;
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
                self.apply_snapshot(snap, window, cx);
            }
            LoadStatus::Failed { message, .. } => {
                self.loading = false;
                self.load_error = Some(message.clone());
                self.snapshot = None;
                self.recent_crashes.clear();
                self.total_crash_count = 0;
                let cfg_path = self.workspace_root.join("config.json");
                self.config_path = Some(cfg_path.clone());
                if let Ok(cfg) = RuntimeConfig::load_or_create(&cfg_path) {
                    self.loaded_config = Some(cfg.clone());
                    self.populate_inputs(&cfg, window, cx);
                } else {
                    self.loaded_config = None;
                }
                self.active_tab = SettingsTab::DataPaths;
            }
        }
        cx.notify();
    }

    fn apply_snapshot(
        &mut self,
        snap: &Arc<RuntimeSnapshot>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.snapshot = Some(snap.clone());
        self.config_path = Some(snap.paths.config_json.clone());
        self.loaded_config = Some(snap.config.clone());
        self.recent_crashes = snap.userdata.list_crash_reports(100).unwrap_or_default();
        self.total_crash_count = snap.userdata.crash_report_count().unwrap_or(0);
        let id_path = control_identity_path(&snap.paths.workspace_root);
        self.server_control_identity = ControlIdentity::load_or_create(&id_path).ok();
        let auth_path = authorized_clients_path(&snap.paths.workspace_root);
        self.authorized_clients = AuthorizedClientsStore::load(&auth_path).unwrap_or_default();
        if let Some(sel_id) = self.selected_crash_id {
            if let Some(rec) = self.recent_crashes.iter().find(|r| r.id == sel_id) {
                self.selected_crash_inspection = Some(inspect_crash_payload(
                    &snap.paths.workspace_root,
                    rec,
                    DEFAULT_CRASH_PREVIEW_MAX_BYTES,
                ));
            } else {
                self.selected_crash_id = None;
                self.selected_crash_inspection = None;
            }
        }
        self.populate_inputs(&snap.config, window, cx);
    }

    fn populate_inputs(
        &mut self,
        cfg: &RuntimeConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.populating = true;
        self.path_db_dir_input
            .update(cx, |s, cx| s.set_value(cfg.paths.db_dir.clone(), window, cx));
        self.path_static_dir_input.update(cx, |s, cx| {
            s.set_value(cfg.paths.static_dir.clone(), window, cx)
        });
        self.path_gl_db_dir_input.update(cx, |s, cx| {
            s.set_value(cfg.paths.gl_db_dir.clone(), window, cx)
        });
        self.path_jp_db_dir_input.update(cx, |s, cx| {
            s.set_value(cfg.paths.jp_db_dir.clone(), window, cx)
        });
        self.path_init_jsons_dir_input.update(cx, |s, cx| {
            s.set_value(cfg.paths.server_init_jsons_dir.clone(), window, cx)
        });
        self.path_keys_dir_input
            .update(cx, |s, cx| s.set_value(cfg.paths.keys_dir.clone(), window, cx));
        self.server_address_input.update(cx, |s, cx| {
            s.set_value(cfg.server_address.clone(), window, cx)
        });
        let (use_external, preset_id) = classify_cdn_url(&cfg.cdn_server);
        self.use_external_cdn = use_external;
        self.selected_cdn_id = preset_id;
        self.trusted_cdn_select
            .update(cx, |s, cx| s.set_selected_value(&preset_id, window, cx));
        let external_url = if use_external {
            cfg.cdn_server.clone()
        } else {
            trusted_cdn_option(preset_id).url.to_string()
        };
        self.cdn_server_input
            .update(cx, |s, cx| s.set_value(external_url, window, cx));
        self.local_cdn_path_input.update(cx, |s, cx| {
            s.set_value(cfg.local_cdn_path.clone(), window, cx)
        });

        self.cdn_fallback_enabled = cfg.cdn_fallback_enabled;
        let failsafe_id = classify_failsafe_cdn_url(&cfg.cdn_fallback_url);
        self.selected_failsafe_cdn_id = failsafe_id;
        self.failsafe_cdn_select
            .update(cx, |s, cx| s.set_selected_value(&failsafe_id, window, cx));
        let failsafe_url = if cfg.cdn_fallback_url.trim().is_empty() {
            DEFAULT_CDN_URL.to_string()
        } else {
            cfg.cdn_fallback_url.clone()
        };
        self.failsafe_cdn_url_input
            .update(cx, |s, cx| s.set_value(failsafe_url, window, cx));

        self.timezone_input
            .update(cx, |s, cx| s.set_value(cfg.timezone.clone(), window, cx));
        self.tap_bond_input.update(cx, |s, cx| {
            s.set_value(cfg.tap_bond_gain.to_string(), window, cx)
        });
        self.mission_mult_input.update(cx, |s, cx| {
            s.set_value(cfg.mission_multiplier.to_string(), window, cx)
        });
        self.maintenance_url_input.update(cx, |s, cx| {
            s.set_value(cfg.maintenance_url.clone(), window, cx)
        });
        self.resource_mode_idx = RESOURCE_MODES
            .iter()
            .position(|m| *m == cfg.resource_config_type)
            .unwrap_or(0);
        self.subscription_mode_idx = SUBSCRIPTION_MODES
            .iter()
            .position(|m| *m == cfg.subscription_mode)
            .unwrap_or(0);
        self.sub_gold_price_input.update(cx, |s, cx| {
            s.set_value(cfg.subscription_gold_price.to_string(), window, cx)
        });
        self.sub_coin_price_input.update(cx, |s, cx| {
            s.set_value(cfg.subscription_coin_price.to_string(), window, cx)
        });
        self.cdn_capability_idx = cdn_capability_index(&cfg.cdn_partial_file_capability);
        let parsed_run_mode = ServerRunMode::parse_lossy(&cfg.server_run_mode).as_str();
        self.server_run_mode_idx = SERVER_RUN_MODES
            .iter()
            .position(|m| *m == parsed_run_mode)
            .unwrap_or(0);
        self.region_mode_idx = REGION_MODES
            .iter()
            .position(|m| *m == cfg.region_init_mode)
            .unwrap_or(0);
        self.tutorial_enabled = cfg.tutorial;
        self.telemetry_collect_enabled = cfg.is_crash_collection_enabled();
        self.crash_retention_input.update(cx, |s, cx| {
            s.set_value(cfg.crash_retention_days.to_string(), window, cx)
        });
        self.server_notice_enabled = cfg.server_notice_enabled;
        self.server_notice_version_input.update(cx, |s, cx| {
            s.set_value(cfg.server_notice_version.to_string(), window, cx)
        });
        self.server_notice_title_input.update(cx, |s, cx| {
            s.set_value(cfg.server_notice_title.clone(), window, cx)
        });
        self.server_notice_message_input.update(cx, |s, cx| {
            s.set_value(cfg.server_notice_message.clone(), window, cx)
        });
        self.web_admin_enabled = cfg.web_admin_enabled;
        self.control_rpc_enabled = cfg.control_rpc_enabled;
        self.control_rpc_address_input.update(cx, |s, cx| {
            s.set_value(cfg.control_rpc_address.clone(), window, cx)
        });
        self.webadmin_user_input.update(cx, |s, cx| {
            s.set_value(cfg.effective_admin_username().to_string(), window, cx)
        });
        self.webadmin_pass_input
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));
        self.webadmin_confirm_input
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));
        self.populating = false;
        self.dirty = false;
    }

    fn save_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(path), Some(mut cfg)) = (self.config_path.clone(), self.loaded_config.clone())
        else {
            return;
        };

        let tap_bond: i32 = match self.tap_bond_input.read(cx).value().trim().parse() {
            Ok(v) if v >= 0 => v,
            _ => {
                window.push_notification(
                    Notification::warning("Tap bond gain must be a non-negative integer")
                        .title("Validation failed"),
                    cx,
                );
                return;
            }
        };
        let mission_mult: i32 = match self.mission_mult_input.read(cx).value().trim().parse() {
            Ok(v) if v >= 1 => v,
            _ => {
                window.push_notification(
                    Notification::warning("Mission multiplier must be at least 1")
                        .title("Validation failed"),
                    cx,
                );
                return;
            }
        };
        let sub_gold_price: i32 = match self.sub_gold_price_input.read(cx).value().trim().parse() {
            Ok(v) if v >= 1 => v,
            _ => {
                window.push_notification(
                    Notification::warning("Pass Gold price must be a positive integer")
                        .title("Validation failed"),
                    cx,
                );
                return;
            }
        };
        let sub_coin_price: i32 = match self.sub_coin_price_input.read(cx).value().trim().parse() {
            Ok(v) if v >= 1 => v,
            _ => {
                window.push_notification(
                    Notification::warning("Pass Member Coin price must be a positive integer")
                        .title("Validation failed"),
                    cx,
                );
                return;
            }
        };

        let resolved_cdn = if !self.use_external_cdn {
            "idolfestive".to_string()
        } else if self.selected_cdn_id != TrustedCdnId::Custom {
            trusted_cdn_option(self.selected_cdn_id).url.to_string()
        } else {
            let custom = self.cdn_server_input.read(cx).value().trim().to_string();
            if custom.is_empty() {
                window.push_notification(
                    Notification::warning(
                        "Enter a Custom CDN base URL or choose a trusted provider",
                    )
                    .title("Validation failed"),
                    cx,
                );
                return;
            }
            custom
        };

        let resolved_failsafe_url = if self.selected_failsafe_cdn_id != FailsafeCdnId::Custom {
            failsafe_cdn_option(self.selected_failsafe_cdn_id)
                .url
                .to_string()
        } else {
            let custom = self
                .failsafe_cdn_url_input
                .read(cx)
                .value()
                .trim()
                .to_string();
            if self.cdn_fallback_enabled
                && !custom.starts_with("http://")
                && !custom.starts_with("https://")
            {
                window.push_notification(
                    Notification::warning("Failsafe CDN URL must start with http:// or https://")
                        .title("Validation failed"),
                    cx,
                );
                return;
            }
            if custom.is_empty() {
                DEFAULT_CDN_URL.to_string()
            } else {
                custom
            }
        };

        cfg.paths.db_dir = self.path_db_dir_input.read(cx).value().trim().to_string();
        cfg.paths.static_dir = self
            .path_static_dir_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        cfg.paths.gl_db_dir = self
            .path_gl_db_dir_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        cfg.paths.jp_db_dir = self
            .path_jp_db_dir_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        cfg.paths.server_init_jsons_dir = self
            .path_init_jsons_dir_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        cfg.paths.keys_dir = self.path_keys_dir_input.read(cx).value().trim().to_string();
        cfg.server_address = self
            .server_address_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        cfg.cdn_server = resolved_cdn;
        cfg.local_cdn_path = self
            .local_cdn_path_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        cfg.cdn_fallback_enabled = self.cdn_fallback_enabled;
        cfg.cdn_fallback_url = resolved_failsafe_url;
        cfg.timezone = self.timezone_input.read(cx).value().trim().to_string();
        cfg.maintenance_url = self
            .maintenance_url_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        cfg.tap_bond_gain = tap_bond;
        cfg.mission_multiplier = mission_mult;
        cfg.resource_config_type = RESOURCE_MODES
            .get(self.resource_mode_idx)
            .copied()
            .unwrap_or("comfortable")
            .to_string();
        cfg.subscription_mode = SUBSCRIPTION_MODES
            .get(self.subscription_mode_idx)
            .copied()
            .unwrap_or(SubscriptionMode::FreeAuto);
        cfg.subscription_gold_price = sub_gold_price;
        cfg.subscription_coin_price = sub_coin_price;
        cfg.cdn_partial_file_capability = CDN_MODES
            .get(self.cdn_capability_idx)
            .copied()
            .unwrap_or("nothing")
            .to_string();
        cfg.server_run_mode = SERVER_RUN_MODES
            .get(self.server_run_mode_idx)
            .copied()
            .unwrap_or("auto")
            .to_string();
        cfg.region_init_mode = REGION_MODES
            .get(self.region_mode_idx)
            .copied()
            .unwrap_or(RegionInitMode::All);
        cfg.tutorial = self.tutorial_enabled;
        let retention_days: i32 = self
            .crash_retention_input
            .read(cx)
            .value()
            .trim()
            .parse()
            .unwrap_or(14)
            .clamp(1, 365);
        let notice_version: i32 = self
            .server_notice_version_input
            .read(cx)
            .value()
            .trim()
            .parse()
            .unwrap_or(1)
            .max(1);
        cfg.telemetry_mode = if self.telemetry_collect_enabled {
            "collect".to_string()
        } else {
            "sink".to_string()
        };
        cfg.crash_retention_days = retention_days;
        cfg.server_notice_enabled = self.server_notice_enabled;
        cfg.server_notice_version = notice_version;
        cfg.server_notice_title = self
            .server_notice_title_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        cfg.server_notice_message = self
            .server_notice_message_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        cfg.web_admin_enabled = self.web_admin_enabled;
        cfg.control_rpc_enabled = self.control_rpc_enabled;
        let ctrl_addr = self
            .control_rpc_address_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        if !ctrl_addr.is_empty() {
            cfg.control_rpc_address = ctrl_addr;
        }

        if let Err(err) = cfg.parse_timezone() {
            window.push_notification(
                Notification::warning(err.to_string()).title("Invalid timezone"),
                cx,
            );
            return;
        }

        match cfg.save(&path) {
            Ok(()) => {
                self.loaded_config = Some(cfg.clone());
                self.dirty = false;
                window.push_notification(
                    Notification::success(format!("Saved {}", path.display()))
                        .title("Configuration saved"),
                    cx,
                );
                cx.emit(SettingsEvent::ConfigSaved(cfg));
                cx.notify();
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Failed to save config.json"),
                    cx,
                );
            }
        }
    }

    fn save_webadmin_credentials(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(path), Some(mut cfg)) = (self.config_path.clone(), self.loaded_config.clone())
        else {
            return;
        };

        let username = self.webadmin_user_input.read(cx).value().to_string();
        let password = self.webadmin_pass_input.read(cx).value().to_string();
        let confirm = self.webadmin_confirm_input.read(cx).value().to_string();

        if password != confirm {
            window.push_notification(
                Notification::warning("Password and confirmation do not match")
                    .title("Web Admin validation failed"),
                cx,
            );
            return;
        }

        if let Err(err) = cfg.set_web_admin_credentials(&username, &password) {
            window.push_notification(
                Notification::warning(err.to_string()).title("Web Admin validation failed"),
                cx,
            );
            return;
        }

        match cfg.save(&path) {
            Ok(()) => {
                let effective_user = cfg.effective_admin_username().to_string();
                self.loaded_config = Some(cfg.clone());
                self.webadmin_pass_input
                    .update(cx, |s, cx| s.set_value(String::new(), window, cx));
                self.webadmin_confirm_input
                    .update(cx, |s, cx| s.set_value(String::new(), window, cx));
                window.push_notification(
                    Notification::success(format!(
                        "Saved Argon2id credentials for '{}' in {}. Any active browser sessions are revoked.",
                        effective_user,
                        path.display()
                    ))
                    .title("Web Admin password updated"),
                    cx,
                );
                cx.emit(SettingsEvent::ConfigSaved(cfg));
                cx.notify();
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Failed to save config.json"),
                    cx,
                );
            }
        }
    }

    fn clear_webadmin_credentials(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(path), Some(mut cfg)) = (self.config_path.clone(), self.loaded_config.clone())
        else {
            return;
        };
        cfg.clear_web_admin_credentials();
        match cfg.save(&path) {
            Ok(()) => {
                self.loaded_config = Some(cfg.clone());
                self.webadmin_pass_input
                    .update(cx, |s, cx| s.set_value(String::new(), window, cx));
                self.webadmin_confirm_input
                    .update(cx, |s, cx| s.set_value(String::new(), window, cx));
                window.push_notification(
                    Notification::info(
                        "Cleared Web Admin credentials. WebUI is now locked until re-configured via CLI or GUI.",
                    )
                    .title("Web Admin locked"),
                    cx,
                );
                cx.emit(SettingsEvent::ConfigSaved(cfg));
                cx.notify();
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Failed to save config.json"),
                    cx,
                );
            }
        }
    }

    fn authorize_remote_client(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.as_ref().cloned() else {
            return;
        };
        let name = self.pair_client_name_input.read(cx).value().trim().to_string();
        let pubkey = self.pair_client_pubkey_input.read(cx).value().trim().to_string();
        let host = self.pair_client_host_input.read(cx).value().trim().to_string();
        let scope = if self.pair_client_scope_idx == 1 {
            ControlScope::ReadOnly
        } else {
            ControlScope::Admin
        };

        let ctrl_addr_str = self
            .control_rpc_address_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let port: u16 = ctrl_addr_str
            .rsplit_once(':')
            .and_then(|(_, p)| p.parse().ok())
            .filter(|p| *p > 0)
            .unwrap_or(8081);

        let id_path = control_identity_path(&snap.paths.workspace_root);
        let server_id = match ControlIdentity::load_or_create(&id_path) {
            Ok(id) => {
                self.server_control_identity = Some(id.clone());
                id
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Control identity error"),
                    cx,
                );
                return;
            }
        };

        let auth_path = authorized_clients_path(&snap.paths.workspace_root);
        let mut store = AuthorizedClientsStore::load(&auth_path).unwrap_or_default();
        let entry = match store.authorize_client(&name, &pubkey, scope) {
            Ok(e) => e,
            Err(err) => {
                window.push_notification(
                    Notification::warning(err.to_string()).title("Cannot authorize client"),
                    cx,
                );
                return;
            }
        };

        let label = format!("IdolFestive ({})", host);
        let blob = match PairingBlob::new(
            label,
            if host.is_empty() { "127.0.0.1" } else { host.as_str() },
            port,
            &server_id.public_key,
            &entry.psk_b64,
        )
        .and_then(|b| b.encode())
        {
            Ok(encoded) => encoded,
            Err(err) => {
                window.push_notification(
                    Notification::warning(err.to_string()).title("Pairing blob error"),
                    cx,
                );
                return;
            }
        };

        if let Err(err) = store.save(&auth_path) {
            window.push_notification(
                Notification::error(err.to_string()).title("Failed saving authorized_clients.json"),
                cx,
            );
            return;
        }

        self.authorized_clients = store;
        self.last_pairing_blob = Some(blob);
        self.pair_client_name_input
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));
        self.pair_client_pubkey_input
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));
        window.push_notification(
            Notification::success(format!(
                "Authorized '{}' ({}). Copy the pairing blob below into the Android APK.",
                entry.name, entry.fingerprint
            ))
            .title("Mobile client authorized"),
            cx,
        );
        cx.notify();
    }

    fn revoke_remote_client(&mut self, client_id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.as_ref().cloned() else {
            return;
        };
        let auth_path = authorized_clients_path(&snap.paths.workspace_root);
        let mut store = AuthorizedClientsStore::load(&auth_path).unwrap_or_default();
        if store.revoke(&client_id) {
            if let Err(err) = store.save(&auth_path) {
                window.push_notification(
                    Notification::error(err.to_string()).title("Failed saving authorized_clients.json"),
                    cx,
                );
                return;
            }
            self.authorized_clients = store;
            window.push_notification(
                Notification::warning(
                    "Client revoked immediately. Future connections from that device will be silently dropped.",
                )
                .title("Client revoked"),
                cx,
            );
            cx.notify();
        }
    }

    fn remove_remote_client(&mut self, client_id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.as_ref().cloned() else {
            return;
        };
        let auth_path = authorized_clients_path(&snap.paths.workspace_root);
        let mut store = AuthorizedClientsStore::load(&auth_path).unwrap_or_default();
        if store.remove(&client_id) {
            if let Err(err) = store.save(&auth_path) {
                window.push_notification(
                    Notification::error(err.to_string()).title("Failed saving authorized_clients.json"),
                    cx,
                );
                return;
            }
            self.authorized_clients = store;
            window.push_notification(
                Notification::info("Removed client entry from authorized_clients.json.")
                    .title("Client removed"),
                cx,
            );
            cx.notify();
        }
    }

    fn scan_wlan_apk_clients(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.lan_scan_busy || self.lan_pair_busy {
            return;
        }
        self.lan_scan_busy = true;
        self.lan_pair_status = None;
        self.lan_pair_active_sas = None;
        cx.notify();

        self.lan_pair_task = Some(cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    sniff_wlan_apk_clients(std::time::Duration::from_secs(2))
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.lan_scan_busy = false;
                match res {
                    Ok(list) => {
                        let count = list.len();
                        this.discovered_apks = list;
                        if count == 0 {
                            this.lan_pair_status = Some((
                                true,
                                "No Android APKs found on WLAN. Open the Remote tab on your phone, tap 'Ready to Pair on WLAN (90s)', ensure both devices are on the same Wi-Fi, then scan again."
                                    .to_string(),
                            ));
                        } else {
                            this.lan_pair_status = Some((
                                false,
                                format!(
                                    "Detected {} Android APK client(s) ready to pair on WLAN. Click 'Pair & Handshake' next to your phone.",
                                    count
                                ),
                            ));
                        }
                        cx.notify();
                    }
                    Err(err) => {
                        this.lan_pair_status = Some((true, format!("WLAN scan error: {}", err)));
                        window.push_notification(
                            Notification::error(err.to_string()).title("WLAN scan failed"),
                            cx,
                        );
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn handshake_pair_discovered_apk(
        &mut self,
        apk: DiscoveredApkClient,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(snap) = self.snapshot.as_ref().cloned() else {
            return;
        };
        if self.lan_pair_busy {
            return;
        }

        let scope = if self.pair_client_scope_idx == 1 {
            ControlScope::ReadOnly
        } else {
            ControlScope::Admin
        };

        // Ensure Control RPC is enabled and bound to WLAN (0.0.0.0:8081) if currently loopback-only.
        let mut need_restart_hint = false;
        let current_bind = self
            .control_rpc_address_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        if !self.control_rpc_enabled
            || current_bind.is_empty()
            || current_bind.starts_with("127.")
            || current_bind.starts_with("localhost:")
        {
            self.control_rpc_enabled = true;
            self.control_rpc_address_input.update(cx, |s, cx| {
                s.set_value("0.0.0.0:8081".to_string(), window, cx)
            });
            self.save_config(window, cx);
            need_restart_hint = true;
        }

        let bind_now = self
            .control_rpc_address_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let control_port: u16 = bind_now
            .rsplit_once(':')
            .and_then(|(_, p)| p.parse().ok())
            .filter(|p| *p > 0)
            .unwrap_or(8081);

        let id_path = control_identity_path(&snap.paths.workspace_root);
        let server_id = match ControlIdentity::load_or_create(&id_path) {
            Ok(id) => {
                self.server_control_identity = Some(id.clone());
                id
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Control identity error"),
                    cx,
                );
                return;
            }
        };

        let auth_path = authorized_clients_path(&snap.paths.workspace_root);
        let mut store = AuthorizedClientsStore::load(&auth_path).unwrap_or_default();
        // Replace any prior entry for this exact public key so re-pairing is frictionless.
        store.clients.retain(|c| c.public_key != apk.public_key);
        let entry = match store.authorize_client(&apk.device_name, &apk.public_key, scope) {
            Ok(e) => e,
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Authorization error"),
                    cx,
                );
                return;
            }
        };

        let server_pub_bytes = match server_id.public_key_bytes() {
            Ok(b) => b,
            Err(err) => {
                window.push_notification(Notification::error(err.to_string()), cx);
                return;
            }
        };
        let apk_pub_bytes = match decode_public_key(&apk.public_key) {
            Ok(b) => b,
            Err(err) => {
                window.push_notification(Notification::error(err.to_string()), cx);
                return;
            }
        };
        let psk_bytes = match entry.psk_bytes() {
            Ok(b) => b,
            Err(err) => {
                window.push_notification(Notification::error(err.to_string()), cx);
                return;
            }
        };
        let sas_code = compute_pairing_sas(&server_pub_bytes, &apk_pub_bytes, &psk_bytes);
        let host_hint = self
            .detected_lan_ip
            .clone()
            .or_else(detect_local_lan_ipv4)
            .unwrap_or_else(|| "127.0.0.1".to_string());

        let grant = LanPairGrantPayload {
            server_label: format!("IdolFestive ({})", host_hint),
            server_pubkey: server_id.public_key.clone(),
            server_fingerprint: server_id.fingerprint.clone(),
            server_host: host_hint,
            control_port,
            psk_b64: entry.psk_b64.clone(),
            scope,
            sas_code: sas_code.clone(),
        };

        self.lan_pair_busy = true;
        self.lan_pair_active_sas = Some(sas_code.clone());
        self.lan_pair_status = Some((
            false,
            format!(
                "Encrypted Noise_IK handshake sent to {} ({}). Verify code {} on your phone and tap 'Trust & Accept'.",
                apk.device_name, apk.ip, sas_code
            ),
        ));
        cx.notify();

        let device_name_done = apk.device_name.clone();
        let fp_done = apk.fingerprint.clone();
        self.lan_pair_task = Some(cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    perform_lan_handshake_pair_to_apk(
                        &server_id,
                        &apk,
                        &grant,
                        std::time::Duration::from_secs(5),
                        std::time::Duration::from_secs(45),
                    )
                })
                .await;

            let _ = this.update_in(cx, |this, window, cx| {
                this.lan_pair_busy = false;
                this.lan_pair_active_sas = None;
                match res {
                    Ok(ack) if ack.accepted => {
                        if let Err(err) = store.save(&auth_path) {
                            this.lan_pair_status = Some((
                                true,
                                format!("Phone accepted, but saving authorized_clients.json failed: {}", err),
                            ));
                        } else {
                            this.authorized_clients = store;
                            this.discovered_apks.clear();
                            let suffix = if need_restart_hint {
                                " Restart the server from Overview once so WLAN port 8081 is bound."
                            } else {
                                ""
                            };
                            let msg = format!(
                                "Paired & trusted '{}' ({}). Trust is pinned to this key and survives router IP changes or exposed tunnels.{}",
                                device_name_done, fp_done, suffix
                            );
                            this.lan_pair_status = Some((false, msg.clone()));
                            window.push_notification(
                                Notification::success(msg).title("Wireless LAN Pair Complete"),
                                cx,
                            );
                        }
                    }
                    Ok(ack) => {
                        this.lan_pair_status = Some((
                            true,
                            format!("Pairing declined on phone: {}", ack.message),
                        ));
                    }
                    Err(err) => {
                        this.lan_pair_status = Some((true, format!("LAN handshake failed: {}", err)));
                        window.push_notification(
                            Notification::error(err.to_string()).title("Wireless LAN Pair Failed"),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    fn browse_local_cdn_path(
        &mut self,
        pick_directory: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self
            .local_cdn_path_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let initial_dir = if !current.is_empty() {
            let p = PathBuf::from(&current);
            if p.is_dir() {
                p
            } else {
                p.parent().map(Path::to_path_buf).unwrap_or(p)
            }
        } else if let Some(snap) = self.snapshot.as_ref() {
            snap.local_cdn
                .tar_archives
                .first()
                .and_then(|a| a.path.parent().map(Path::to_path_buf))
                .or_else(|| snap.local_cdn.unpacked_roots.first().cloned())
                .unwrap_or_else(|| snap.paths.workspace_root.clone())
        } else {
            PathBuf::from(".")
        };

        let prompt_rx = cx.prompt_for_paths(PathPromptOptions {
            files: !pick_directory,
            directories: pick_directory,
            multiple: false,
            prompt: Some(
                if pick_directory {
                    "Select Local CDN Folder"
                } else {
                    "Select Local CDN Archive (.tar)"
                }
                .into(),
            ),
        });

        self.cdn_picker_task = Some(cx.spawn_in(window, async move |this, cx| {
            let picked = match prompt_rx.await {
                Ok(Ok(Some(mut paths))) => Ok(paths.pop()),
                Ok(Ok(None)) => Ok(None),
                Ok(Err(_)) | Err(_) => {
                    cx.background_spawn(async move {
                        fallback_pick_local_cdn(&initial_dir, pick_directory)
                    })
                    .await
                }
            };
            let _ = this.update_in(cx, |this, window, cx| {
                match picked {
                    Ok(Some(path)) => {
                        this.local_cdn_path_input.update(cx, |s, cx| {
                            s.set_value(path.display().to_string(), window, cx);
                        });
                        this.dirty = true;
                    }
                    Ok(None) => {}
                    Err(err) => {
                        window.push_notification(
                            Notification::error(format!("Could not open picker: {}", err))
                                .title("File picker unavailable"),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    fn reset_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(cfg) = self.loaded_config.clone() {
            self.populate_inputs(&cfg, window, cx);
            cx.notify();
        }
    }

    fn has_unsaved_changes(&self, cx: &Context<Self>) -> bool {
        let Some(cfg) = self.loaded_config.as_ref() else {
            return false;
        };
        let (orig_external, orig_cdn_id) = classify_cdn_url(&cfg.cdn_server);
        let orig_failsafe_id = classify_failsafe_cdn_url(&cfg.cdn_fallback_url);
        let orig_failsafe_url = if cfg.cdn_fallback_url.trim().is_empty() {
            DEFAULT_CDN_URL
        } else {
            cfg.cdn_fallback_url.trim()
        };
        let orig_external_url = if orig_external {
            cfg.cdn_server.trim()
        } else {
            trusted_cdn_option(orig_cdn_id).url
        };
        let orig_res_idx = RESOURCE_MODES
            .iter()
            .position(|m| *m == cfg.resource_config_type)
            .unwrap_or(0);
        let orig_sub_idx = SUBSCRIPTION_MODES
            .iter()
            .position(|m| *m == cfg.subscription_mode)
            .unwrap_or(0);
        let orig_cap_idx = cdn_capability_index(&cfg.cdn_partial_file_capability);
        let orig_run_mode = ServerRunMode::parse_lossy(&cfg.server_run_mode).as_str();
        let orig_run_idx = SERVER_RUN_MODES
            .iter()
            .position(|m| *m == orig_run_mode)
            .unwrap_or(0);
        let orig_region_idx = REGION_MODES
            .iter()
            .position(|m| *m == cfg.region_init_mode)
            .unwrap_or(0);

        self.use_external_cdn != orig_external
            || self.selected_cdn_id != orig_cdn_id
            || self.cdn_fallback_enabled != cfg.cdn_fallback_enabled
            || self.selected_failsafe_cdn_id != orig_failsafe_id
            || self.resource_mode_idx != orig_res_idx
            || self.subscription_mode_idx != orig_sub_idx
            || self.cdn_capability_idx != orig_cap_idx
            || self.server_run_mode_idx != orig_run_idx
            || self.region_mode_idx != orig_region_idx
            || self.tutorial_enabled != cfg.tutorial
            || self.telemetry_collect_enabled != cfg.is_crash_collection_enabled()
            || self.server_notice_enabled != cfg.server_notice_enabled
            || self.web_admin_enabled != cfg.web_admin_enabled
            || self.control_rpc_enabled != cfg.control_rpc_enabled
            || self.control_rpc_address_input.read(cx).value().trim()
                != cfg.control_rpc_address.trim()
            || self.path_db_dir_input.read(cx).value().trim() != cfg.paths.db_dir.trim()
            || self.path_static_dir_input.read(cx).value().trim() != cfg.paths.static_dir.trim()
            || self.path_gl_db_dir_input.read(cx).value().trim() != cfg.paths.gl_db_dir.trim()
            || self.path_jp_db_dir_input.read(cx).value().trim() != cfg.paths.jp_db_dir.trim()
            || self.path_init_jsons_dir_input.read(cx).value().trim()
                != cfg.paths.server_init_jsons_dir.trim()
            || self.path_keys_dir_input.read(cx).value().trim() != cfg.paths.keys_dir.trim()
            || self.server_address_input.read(cx).value().trim() != cfg.server_address.trim()
            || self.local_cdn_path_input.read(cx).value().trim() != cfg.local_cdn_path.trim()
            || (self.use_external_cdn
                && self.cdn_server_input.read(cx).value().trim() != orig_external_url)
            || (self.cdn_fallback_enabled
                && self.failsafe_cdn_url_input.read(cx).value().trim() != orig_failsafe_url)
            || self.timezone_input.read(cx).value().trim() != cfg.timezone.trim()
            || self.maintenance_url_input.read(cx).value().trim() != cfg.maintenance_url.trim()
            || self.tap_bond_input.read(cx).value().trim() != cfg.tap_bond_gain.to_string()
            || self.mission_mult_input.read(cx).value().trim() != cfg.mission_multiplier.to_string()
            || self.sub_gold_price_input.read(cx).value().trim()
                != cfg.subscription_gold_price.to_string()
            || self.sub_coin_price_input.read(cx).value().trim()
                != cfg.subscription_coin_price.to_string()
            || self.crash_retention_input.read(cx).value().trim()
                != cfg.crash_retention_days.to_string()
            || self.server_notice_version_input.read(cx).value().trim()
                != cfg.server_notice_version.to_string()
            || self.server_notice_title_input.read(cx).value().trim()
                != cfg.server_notice_title.trim()
            || self.server_notice_message_input.read(cx).value().trim()
                != cfg.server_notice_message.trim()
    }

    fn refresh_crash_reports(&mut self, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.as_ref().cloned() else {
            return;
        };
        self.recent_crashes = snap.userdata.list_crash_reports(100).unwrap_or_default();
        self.total_crash_count = snap.userdata.crash_report_count().unwrap_or(0);
        let id_path = control_identity_path(&snap.paths.workspace_root);
        self.server_control_identity = ControlIdentity::load_or_create(&id_path).ok();
        let auth_path = authorized_clients_path(&snap.paths.workspace_root);
        self.authorized_clients = AuthorizedClientsStore::load(&auth_path).unwrap_or_default();
        if let Some(sel_id) = self.selected_crash_id {
            if let Some(rec) = self.recent_crashes.iter().find(|r| r.id == sel_id) {
                self.selected_crash_inspection = Some(inspect_crash_payload(
                    &snap.paths.workspace_root,
                    rec,
                    DEFAULT_CRASH_PREVIEW_MAX_BYTES,
                ));
            } else {
                self.selected_crash_id = None;
                self.selected_crash_inspection = None;
            }
        }
        cx.notify();
    }

    fn select_crash_report(&mut self, crash_id: i64, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.as_ref().cloned() else {
            return;
        };
        if let Some(rec) = self.recent_crashes.iter().find(|r| r.id == crash_id) {
            let insp = inspect_crash_payload(
                &snap.paths.workspace_root,
                rec,
                DEFAULT_CRASH_PREVIEW_MAX_BYTES,
            );
            self.crash_view_hex = !insp.is_mostly_text && insp.text_preview.trim().is_empty();
            self.selected_crash_id = Some(crash_id);
            self.selected_crash_inspection = Some(insp);
            cx.notify();
        }
    }

    fn delete_crash_report(&mut self, crash_id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.as_ref().cloned() else {
            return;
        };
        match snap.userdata.delete_crash_report(crash_id) {
            Ok(Some(rel)) => {
                if let Some(full) =
                    resolve_safe_crash_payload_path(&snap.paths.workspace_root, &rel)
                {
                    let _ = std::fs::remove_file(full);
                }
                if self.selected_crash_id == Some(crash_id) {
                    self.selected_crash_id = None;
                    self.selected_crash_inspection = None;
                }
                self.refresh_crash_reports(cx);
                window.push_notification(
                    Notification::info(format!("Deleted crash report #{}", crash_id))
                        .title("Crash report removed"),
                    cx,
                );
            }
            Ok(None) => {
                self.refresh_crash_reports(cx);
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Delete failed"),
                    cx,
                );
            }
        }
    }

    fn open_crashes_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.as_ref().cloned() else {
            return;
        };
        let crash_dir = snap.paths.workspace_root.join("crashes");
        if !crash_dir.exists() {
            window.push_notification(
                Notification::info(format!(
                    "No crashes/ folder exists yet at {}",
                    crash_dir.display()
                ))
                .title("Crash folder not created"),
                cx,
            );
            return;
        }
        #[cfg(target_os = "linux")]
        let res = Command::new("xdg-open").arg(&crash_dir).spawn();
        #[cfg(target_os = "macos")]
        let res = Command::new("open").arg(&crash_dir).spawn();
        #[cfg(target_os = "windows")]
        let res = Command::new("explorer").arg(&crash_dir).spawn();
        if let Err(err) = res {
            window.push_notification(
                Notification::error(format!("Could not open {}: {}", crash_dir.display(), err))
                    .title("Open folder failed"),
                cx,
            );
        }
    }

    fn purge_crash_reports(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.as_ref().cloned() else {
            return;
        };
        match snap.userdata.purge_all_crash_reports() {
            Ok((deleted, paths)) => {
                for rel in paths {
                    if let Some(full) =
                        resolve_safe_crash_payload_path(&snap.paths.workspace_root, &rel)
                    {
                        let _ = std::fs::remove_file(full);
                    }
                }
                self.recent_crashes.clear();
                self.total_crash_count = 0;
                self.selected_crash_id = None;
                self.selected_crash_inspection = None;
                window.push_notification(
                    Notification::info(format!("Purged {} local crash report(s)", deleted))
                        .title("Crash logs cleared"),
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                window.push_notification(
                    Notification::error(err.to_string()).title("Purge failed"),
                    cx,
                );
            }
        }
    }

    fn path_input_for(&self, slot: DataPathSlot) -> &Entity<InputState> {
        match slot {
            DataPathSlot::DbDir => &self.path_db_dir_input,
            DataPathSlot::StaticDir => &self.path_static_dir_input,
            DataPathSlot::GlDbDir => &self.path_gl_db_dir_input,
            DataPathSlot::JpDbDir => &self.path_jp_db_dir_input,
            DataPathSlot::InitJsonsDir => &self.path_init_jsons_dir_input,
            DataPathSlot::KeysDir => &self.path_keys_dir_input,
        }
    }

    fn browse_data_path(
        &mut self,
        slot: DataPathSlot,
        title: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.path_input_for(slot).read(cx).value().trim().to_string();
        let initial_dir = if !current.is_empty() {
            let p = PathBuf::from(&current);
            if p.is_dir() {
                p
            } else {
                p.parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| self.workspace_root.clone())
            }
        } else {
            self.workspace_root.clone()
        };

        let prompt_rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(title.into()),
        });

        self.path_picker_task = Some(cx.spawn_in(window, async move |this, cx| {
            let picked = match prompt_rx.await {
                Ok(Ok(Some(mut paths))) => Ok(paths.pop()),
                Ok(Ok(None)) => Ok(None),
                Ok(Err(_)) | Err(_) => {
                    cx.background_spawn(async move {
                        fallback_pick_local_cdn(&initial_dir, true)
                    })
                    .await
                }
            };
            let _ = this.update_in(cx, |this, window, cx| {
                match picked {
                    Ok(Some(path)) => {
                        this.path_input_for(slot).update(cx, |s, cx| {
                            s.set_value(path.display().to_string(), window, cx);
                        });
                        this.dirty = true;
                    }
                    Ok(None) => {}
                    Err(err) => {
                        window.push_notification(
                            Notification::error(format!("Could not open folder picker: {}", err))
                                .title("Folder picker unavailable"),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    fn browse_root_auto_fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let initial_dir = self.workspace_root.clone();
        let prompt_rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Select Folder Containing IdolFestive Server Data".into()),
        });

        self.path_picker_task = Some(cx.spawn_in(window, async move |this, cx| {
            let picked = match prompt_rx.await {
                Ok(Ok(Some(mut paths))) => Ok(paths.pop()),
                Ok(Ok(None)) => Ok(None),
                Ok(Err(_)) | Err(_) => {
                    cx.background_spawn(async move {
                        fallback_pick_local_cdn(&initial_dir, true)
                    })
                    .await
                }
            };
            let _ = this.update_in(cx, |this, window, cx| {
                match picked {
                    Ok(Some(root)) => {
                        let mut filled = Vec::new();
                        let static_cand = root.join("static");
                        if static_cand.is_dir() {
                            this.path_static_dir_input.update(cx, |s, cx| {
                                s.set_value(static_cand.display().to_string(), window, cx);
                            });
                            filled.push("static");
                        }
                        let gl_cand = root.join("assets").join("db").join("gl");
                        if gl_cand.is_dir() {
                            this.path_gl_db_dir_input.update(cx, |s, cx| {
                                s.set_value(gl_cand.display().to_string(), window, cx);
                            });
                            filled.push("GL masterdata");
                        }
                        let jp_cand = root.join("assets").join("db").join("jp");
                        if jp_cand.is_dir() {
                            this.path_jp_db_dir_input.update(cx, |s, cx| {
                                s.set_value(jp_cand.display().to_string(), window, cx);
                            });
                            filled.push("JP masterdata");
                        }
                        let init_cand = root.join("server init jsons");
                        if init_cand.is_dir() {
                            this.path_init_jsons_dir_input.update(cx, |s, cx| {
                                s.set_value(init_cand.display().to_string(), window, cx);
                            });
                            filled.push("server init jsons");
                        }
                        if root.join("privatekey.pem").is_file()
                            && root.join("publickey.pem").is_file()
                        {
                            this.path_keys_dir_input.update(cx, |s, cx| {
                                s.set_value(root.display().to_string(), window, cx);
                            });
                            filled.push("RSA keys");
                        }
                        if root.join("userdata.db").is_file() {
                            this.path_db_dir_input.update(cx, |s, cx| {
                                s.set_value(root.display().to_string(), window, cx);
                            });
                            filled.push("runtime DB folder");
                        }
                        if filled.is_empty() {
                            window.push_notification(
                                Notification::warning(format!(
                                    "No standard IdolFestive subfolders (static, assets/db/gl, server init jsons) were detected inside {}. Pick individual folders below.",
                                    root.display()
                                ))
                                .title("Nothing auto-detected"),
                                cx,
                            );
                        } else {
                            this.dirty = true;
                            window.push_notification(
                                Notification::success(format!(
                                    "Auto-filled {} from {}. Click Save settings to apply.",
                                    filled.join(", "),
                                    root.display()
                                ))
                                .title("Data folders detected"),
                                cx,
                            );
                        }
                    }
                    Ok(None) => {}
                    Err(err) => {
                        window.push_notification(
                            Notification::error(format!("Could not open folder picker: {}", err))
                                .title("Folder picker unavailable"),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    fn generate_rsa_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.keygen_busy {
            return;
        }
        let raw_dir = self.path_keys_dir_input.read(cx).value().trim().to_string();
        let target_dir = if raw_dir.is_empty() {
            self.workspace_root.clone()
        } else {
            let p = PathBuf::from(&raw_dir);
            if p.is_absolute() {
                p
            } else {
                self.workspace_root.join(p)
            }
        };
        self.keygen_busy = true;
        cx.notify();

        self.keygen_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    std::fs::create_dir_all(&target_dir)?;
                    let priv_path = target_dir.join("privatekey.pem");
                    let pub_path = target_dir.join("publickey.pem");
                    RsaKeys::generate_and_save(&priv_path, &pub_path, 1024)
                })
                .await;

            let _ = this.update_in(cx, |this, window, cx| {
                this.keygen_busy = false;
                match result {
                    Ok(report) => {
                        let backup_note = if report.private_key_backup.is_some() {
                            " Existing keys were backed up."
                        } else {
                            ""
                        };
                        window.push_notification(
                            Notification::success(format!(
                                "Saved privatekey.pem and publickey.pem in {} (XML SHA-1: {}).{}",
                                report
                                    .private_key_path
                                    .parent()
                                    .unwrap_or(&this.workspace_root)
                                    .display(),
                                report.public_key_xml_sha1,
                                backup_note,
                            ))
                            .title("RSA keypair generated"),
                            cx,
                        );
                    }
                    Err(err) => {
                        window.push_notification(
                            Notification::error(format!("Failed to generate RSA keys: {}", err))
                                .title("Key generation failed"),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    fn render_data_path_row(
        &self,
        slot: DataPathSlot,
        id_prefix: &'static str,
        label: &'static str,
        description: &'static str,
        default_rel: &'static str,
        optional: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let input = self.path_input_for(slot);
        let raw_val = input.read(cx).value().trim().to_string();
        let effective_path = if raw_val.is_empty() {
            if default_rel.is_empty() {
                self.workspace_root.clone()
            } else {
                self.workspace_root.join(default_rel)
            }
        } else {
            let p = PathBuf::from(&raw_val);
            if p.is_absolute() {
                p
            } else {
                self.workspace_root.join(p)
            }
        };
        let exists = match slot {
            DataPathSlot::KeysDir => {
                effective_path.join("privatekey.pem").is_file()
                    && effective_path.join("publickey.pem").is_file()
            }
            DataPathSlot::GlDbDir | DataPathSlot::JpDbDir => {
                effective_path.join("masterdata.db").is_file()
            }
            _ => effective_path.is_dir(),
        };
        let badge = if exists {
            Pill::success().small().child("Found")
        } else if optional && raw_val.is_empty() {
            Pill::secondary().small().child("Optional")
        } else if slot == DataPathSlot::DbDir && raw_val.is_empty() {
            Pill::secondary().small().child("Default")
        } else {
            Pill::warning().small().child("Missing")
        };

        v_flex()
            .id(SharedString::from(format!("data-path-row-{}", id_prefix)))
            .min_w_0()
            .p_3()
            .gap_2()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .min_w_0()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_semibold()
                                            .text_color(theme.foreground)
                                            .child(label),
                                    )
                                    .child(badge),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(description),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(Input::new(input).small()))
                    .child(
                        Button::new(SharedString::from(format!("browse-{}", id_prefix)))
                        .outline()
                        .small()
                        .icon(IconName::FolderOpen)
                        .label("Browse")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.browse_data_path(slot, label, window, cx);
                        })),
                    )
                    .when(slot == DataPathSlot::KeysDir, |el| {
                        el.child(
                            Button::new("settings-generate-rsa-keys")
                                .outline()
                                .small()
                                .icon(gpui_kit::assets::IconName::ShieldCheck)
                                .label(if self.keygen_busy {
                                    "Generating..."
                                } else if exists {
                                    "Rotate keys"
                                } else {
                                    "Generate keys"
                                })
                                .disabled(self.keygen_busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.generate_rsa_keys(window, cx);
                                })),
                        )
                    })
                    .when(!raw_val.is_empty(), |el| {
                        el.child(
                            Button::new(SharedString::from(format!("clear-{}", id_prefix)))
                            .ghost()
                            .small()
                            .label("Clear")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.path_input_for(slot)
                                    .update(cx, |s, cx| s.set_value(String::new(), window, cx));
                                this.dirty = true;
                                cx.notify();
                            })),
                        )
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .font_family(theme.mono_font_family.clone())
                    .text_color(theme.muted_foreground)
                    .truncate()
                    .child(format!("Effective: {}", effective_path.display())),
            )
            .into_any_element()
    }

    fn render_tab_data_paths(&self, _compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        v_flex()
            .min_w_0()
            .gap_4()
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
                            .gap_3()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_semibold()
                                            .text_color(theme.foreground)
                                            .child("Server file locations (anywhere on disk)"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child("Point each required server folder anywhere on your system. Leave a field blank to use the default path inside the workspace root, then click Save settings to reload."),
                                    ),
                            )
                            .child(
                                Button::new("settings-autofill-root-btn")
                                    .primary()
                                    .small()
                                    .icon(IconName::FolderOpen)
                                    .label("Auto-fill from a folder...")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.browse_root_auto_fill(window, cx);
                                    })),
                            ),
                    )
                    .child(self.render_data_path_row(
                        DataPathSlot::StaticDir,
                        "static-dir",
                        "Static folder (static/)",
                        "Encrypted client databases and static manifests required for boot.",
                        "static",
                        false,
                        cx,
                    ))
                    .child(self.render_data_path_row(
                        DataPathSlot::GlDbDir,
                        "gl-db-dir",
                        "Global (GL) masterdata folder",
                        "Folder containing Global masterdata.db (typically assets/db/gl).",
                        "assets/db/gl",
                        false,
                        cx,
                    ))
                    .child(self.render_data_path_row(
                        DataPathSlot::JpDbDir,
                        "jp-db-dir",
                        "Japan (JP) masterdata folder (optional)",
                        "Folder containing Japan masterdata.db (typically assets/db/jp).",
                        "assets/db/jp",
                        true,
                        cx,
                    ))
                    .child(self.render_data_path_row(
                        DataPathSlot::InitJsonsDir,
                        "init-jsons-dir",
                        "Server init JSONs folder (Optional)",
                        "Optional custom gacha.json / trade.json / wordlist_*.json override (built-in clean-room defaults are used when unset).",
                        "server init jsons",
                        true,
                        cx,
                    ))
                    .child(self.render_data_path_row(
                        DataPathSlot::KeysDir,
                        "keys-dir",
                        "RSA keys folder",
                        "Folder containing privatekey.pem and publickey.pem.",
                        "",
                        false,
                        cx,
                    ))
                    .child(self.render_data_path_row(
                        DataPathSlot::DbDir,
                        "db-dir",
                        "Writable runtime database folder",
                        "Where userdata.db, serverdata.db, serverstate.db, and backup/ are stored.",
                        "",
                        false,
                        cx,
                    )),
            )
            .into_any_element()
    }

    fn render_tab_general(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let is_dark = theme.mode.is_dark();
        let form_cols = if compact { 1 } else { 2 };
        let detected = RuntimeEnvironment::detect();
        let selected_mode = ServerRunMode::parse_lossy(
            SERVER_RUN_MODES
                .get(self.server_run_mode_idx)
                .copied()
                .unwrap_or("auto"),
        );
        let resolved = selected_mode.resolve_for_env(detected);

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
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(theme.foreground)
                                    .child("Appearance"),
                            )
                            .child(Pill::secondary().small().child("Applies immediately")),
                    )
                    .child(
                        Switch::new("theme-mode-switch")
                            .checked(is_dark)
                            .label(if is_dark {
                                "Dark theme"
                            } else {
                                "Light theme"
                            })
                            .on_change(cx.listener(|this, checked: &bool, window, cx| {
                                let next = if *checked {
                                    ThemeMode::Dark
                                } else {
                                    ThemeMode::Light
                                };
                                Theme::change(next, Some(window), cx);
                                if let Some(cfg_path) = this.config_path.as_ref()
                                    && let Ok(mut cfg) = RuntimeConfig::load_existing(cfg_path)
                                {
                                    cfg.gui_theme = if *checked {
                                        "dark".to_string()
                                    } else {
                                        "light".to_string()
                                    };
                                    let _ = cfg.save(cfg_path);
                                }
                                cx.notify();
                            })),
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
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_semibold()
                                                    .text_color(theme.foreground)
                                                    .child("Setup Wizard"),
                                            )
                                            .child(
                                                if self
                                                    .loaded_config
                                                    .as_ref()
                                                    .is_some_and(|c| c.setup_completed)
                                                {
                                                    Pill::success().small().child("Completed")
                                                } else {
                                                    Pill::warning().small().child("Pending")
                                                },
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child("Re-run the step-by-step guided setup to review legal agreements, data folders, network, local telemetry, APK patching, or skin."),
                                    ),
                            )
                            .child(
                                Button::new("settings-open-setup-wizard-btn")
                                    .outline()
                                    .small()
                                    .label("Open Setup Wizard")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(SettingsEvent::OpenSetupWizard);
                                    })),
                            ),
                    ),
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
                            .child("Server & startup"),
                    )
                    .child(
                        Form::new()
                            .label_layout(Axis::Vertical)
                            .columns(form_cols)
                            .child(
                                Field::new()
                                    .label("Listen address")
                                    .description("0.0.0.0:8080 accepts both USB ADB and Wi-Fi LAN. Requires restart.")
                                    .child(Input::new(&self.server_address_input).small()),
                            )
                            .child(
                                Field::new()
                                    .label("Server timezone")
                                    .description("IANA zone used for daily resets (e.g. Asia/Tokyo)")
                                    .child(Input::new(&self.timezone_input).small()),
                            )
                            .child(
                                Field::new()
                                    .label("Default region layer")
                                    .description("Region databases loaded on startup when --region-mode is unset. Requires restart.")
                                    .col_span(form_cols as u16)
                                    .child(
                                        if compact {
                                            RadioGroup::vertical("settings-region-mode-radio")
                                        } else {
                                            RadioGroup::horizontal("settings-region-mode-radio")
                                        }
                                            .children([
                                                "All detected",
                                                "EN only (GL)",
                                                "JP only (JA)",
                                            ])
                                            .selected_index(Some(self.region_mode_idx))
                                            .on_change(cx.listener(|this, ix: &usize, _, cx| {
                                                this.region_mode_idx = *ix;
                                                this.dirty = true;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(
                                Field::new()
                                    .label("Server execution mode")
                                    .description(format!(
                                        "Host: {} | Effective: {}. Applies on next Start or Restart.",
                                        detected.label(),
                                        resolved.label()
                                    ))
                                    .col_span(form_cols as u16)
                                    .child(
                                        RadioGroup::vertical("server-run-mode-radio")
                                            .children([
                                                "Auto (Recommended): daemon on desktop, foreground in Flatpak/Termux",
                                                "Background daemon: stays running after closing GUI",
                                                "Foreground child: stops when closing GUI",
                                            ])
                                            .selected_index(Some(self.server_run_mode_idx))
                                            .on_change(cx.listener(|this, ix: &usize, _, cx| {
                                                this.server_run_mode_idx = *ix;
                                                this.dirty = true;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(
                                Field::new()
                                    .label("Maintenance notice URL")
                                    .description("Link shown in-game if maintenance mode is active")
                                    .col_span(form_cols as u16)
                                    .child(Input::new(&self.maintenance_url_input).small()),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_tab_assets_cdn(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let form_cols = if compact { 1 } else { 2 };
        let current_cap = CDN_MODES
            .get(self.cdn_capability_idx)
            .copied()
            .unwrap_or("mapped_file");
        let cap_help = match current_cap {
            "mapped_file" => {
                "Recommended for Local Offline CDN: serves byte slices from your local .tar archive or folder (/static_map/)."
            }
            "nothing" => {
                "Recommended for external HTTP(S) asset mirrors: proxies partial slices through this server (/static_virtual/)."
            }
            "has_range_api" => {
                "Advanced: sends /static_api?file=...&start=...&size=... URLs for custom range-API mirrors."
            }
            "static_file" => {
                "Advanced: assumes every pack is already split into standalone files at /static/<pack>."
            }
            _ => "Auto-selected when switching Local vs External CDN.",
        };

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
                                    .child("Primary asset source"),
                            )
                            .child(if self.use_external_cdn {
                                Pill::primary().small().child("External mirror")
                            } else {
                                Pill::success().small().child("Local offline CDN")
                            }),
                    )
                    .child(
                        Form::new()
                            .label_layout(Axis::Vertical)
                            .columns(form_cols)
                            .child(
                                Field::new()
                                    .label("External asset CDN")
                                    .description("OFF serves local offline assets over USB/LAN; ON uses a trusted or custom CDN mirror")
                                    .col_span(form_cols as u16)
                                    .child(
                                        Switch::new("cdn-mode-switch")
                                            .checked(self.use_external_cdn)
                                            .label(if self.use_external_cdn {
                                                "Use external CDN mirror"
                                            } else {
                                                "Serve local offline assets (idolfestive)"
                                            })
                                            .on_change(cx.listener(|this, checked: &bool, window, cx| {
                                                this.toggle_external_cdn(*checked, window, cx);
                                            })),
                                    ),
                            )
                            .child(if self.use_external_cdn {
                                let selected_opt = trusted_cdn_option(self.selected_cdn_id);
                                Field::new()
                                    .label("Trusted CDN provider")
                                    .description(selected_opt.detail)
                                    .col_span(
                                        if compact || self.selected_cdn_id == TrustedCdnId::Custom {
                                            1
                                        } else {
                                            2
                                        },
                                    )
                                    .child(
                                        v_flex()
                                            .min_w_0()
                                            .gap_1()
                                            .child(
                                                Select::new(&self.trusted_cdn_select)
                                                    .id("trusted-cdn-select")
                                                    .small()
                                                    .placeholder("Choose a trusted CDN provider"),
                                            )
                                            .when(
                                                self.selected_cdn_id != TrustedCdnId::Custom,
                                                |el| {
                                                    el.child(
                                                        div()
                                                            .min_w_0()
                                                            .text_xs()
                                                            .font_family(
                                                                theme.mono_font_family.clone(),
                                                            )
                                                            .text_color(theme.muted_foreground)
                                                            .truncate()
                                                            .child(format!(
                                                                "Endpoint: {}",
                                                                selected_opt.url
                                                            )),
                                                    )
                                                },
                                            ),
                                    )
                            } else {
                                let has_custom_path = !self
                                    .local_cdn_path_input
                                    .read(cx)
                                    .value()
                                    .trim()
                                    .is_empty();
                                Field::new()
                                    .label("Local CDN archive or folder")
                                    .description("Manually select your local .tar archive or unpacked asset folder (auto path search is deprecated).")
                                    .col_span(form_cols as u16)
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
                                                    .child(
                                                        Input::new(&self.local_cdn_path_input)
                                                            .small(),
                                                    ),
                                            )
                                            .child(
                                                Button::new("browse-cdn-tar-btn")
                                                    .outline()
                                                    .small()
                                                    .icon(IconName::File)
                                                    .label("Browse .tar…")
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.browse_local_cdn_path(
                                                            false, window, cx,
                                                        );
                                                    })),
                                            )
                                            .child(
                                                Button::new("browse-cdn-dir-btn")
                                                    .outline()
                                                    .small()
                                                    .icon(IconName::FolderOpen)
                                                    .label("Browse folder…")
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.browse_local_cdn_path(
                                                            true, window, cx,
                                                        );
                                                    })),
                                            )
                                            .when(has_custom_path, |el| {
                                                el.child(
                                                    Button::new("clear-cdn-path-btn")
                                                        .ghost()
                                                        .small()
                                                        .label("Clear")
                                                        .on_click(cx.listener(
                                                            |this, _, window, cx| {
                                                                this.local_cdn_path_input.update(
                                                                    cx,
                                                                    |s, cx| {
                                                                        s.set_value(
                                                                            String::new(),
                                                                            window,
                                                                            cx,
                                                                        );
                                                                    },
                                                                );
                                                                cx.notify();
                                                            },
                                                        )),
                                                )
                                            }),
                                    )
                            })
                            .children(
                                (self.use_external_cdn
                                    && self.selected_cdn_id == TrustedCdnId::Custom)
                                    .then(|| {
                                        Field::new()
                                            .label("Custom CDN base URL")
                                            .description("Upstream URL ending in /static/")
                                            .child(Input::new(&self.cdn_server_input).small())
                                    }),
                            ),
                    )
                    .when(!self.use_external_cdn, |el| {
                        let Some(snap) = self.snapshot.as_ref() else {
                            return el;
                        };
                        let search_dirs = LocalCdnStore::default_search_dirs(&snap.paths);
                        let archives = &snap.local_cdn.tar_archives;
                        let unpacked = &snap.local_cdn.unpacked_roots;
                        let indexed = snap.local_cdn.entry_count();
                        let has_detected = !archives.is_empty() || !unpacked.is_empty();

                        el.child(
                            v_flex()
                                .min_w_0()
                                .p_3()
                                .gap_2()
                                .rounded(theme.radius)
                                .border_1()
                                .border_color(theme.border)
                                .bg(theme.secondary)
                                .child(
                                    h_flex()
                                        .min_w_0()
                                        .flex_wrap()
                                        .justify_between()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_semibold()
                                                .text_color(theme.foreground)
                                                .child("Detected local CDN files"),
                                        )
                                        .child(if has_detected {
                                            Pill::success()
                                                .small()
                                                .child(format!("{} assets indexed", indexed))
                                        } else {
                                            Pill::warning().small().child("None detected")
                                        }),
                                )
                                .child(if has_detected {
                                    v_flex()
                                        .min_w_0()
                                        .gap_1()
                                        .children(archives.iter().map(|a| {
                                            let gib = a.size_bytes as f64
                                                / (1024.0 * 1024.0 * 1024.0);
                                            div()
                                                .min_w_0()
                                                .text_xs()
                                                .font_family(theme.mono_font_family.clone())
                                                .text_color(theme.foreground)
                                                .truncate()
                                                .child(format!(
                                                    "[TAR] {} ({:.2} GiB, {} entries)",
                                                    a.path.display(),
                                                    gib,
                                                    a.entry_count
                                                ))
                                        }))
                                        .children(unpacked.iter().map(|dir| {
                                            div()
                                                .min_w_0()
                                                .text_xs()
                                                .font_family(theme.mono_font_family.clone())
                                                .text_color(theme.foreground)
                                                .truncate()
                                                .child(format!("[DIR] {}", dir.display()))
                                        }))
                                        .into_any_element()
                                } else {
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("No sifas-*-cdn-assets-*.tar archive or unpacked meta*/ folder found yet. Place files in one of the auto-scanned folders below, or enter an explicit path above.")
                                        .into_any_element()
                                })
                                .child(
                                    v_flex()
                                        .min_w_0()
                                        .pt_2()
                                        .gap_1()
                                        .border_t_1()
                                        .border_color(theme.border)
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_semibold()
                                                .text_color(theme.muted_foreground)
                                                .child("Auto-scanned locations (checked up to 2 levels deep):"),
                                        )
                                        .children(search_dirs.into_iter().map(|dir| {
                                            let exists = dir.is_dir();
                                            h_flex()
                                                .min_w_0()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .text_xs()
                                                        .font_family(theme.mono_font_family.clone())
                                                        .text_color(if exists {
                                                            theme.foreground
                                                        } else {
                                                            theme.muted_foreground
                                                        })
                                                        .truncate()
                                                        .child(dir.display().to_string()),
                                                )
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .text_xs()
                                                        .text_color(theme.muted_foreground)
                                                        .child(if exists {
                                                            "present"
                                                        } else {
                                                            "not created"
                                                        }),
                                                )
                                        })),
                                ),
                        )
                    }),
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
                                    .child("Missing-asset failsafe"),
                            )
                            .child(if self.cdn_fallback_enabled {
                                Pill::primary().small().child("Fallback enabled")
                            } else {
                                Pill::secondary().small().child("Strict local 404")
                            }),
                    )
                    .child(
                        Form::new()
                            .label_layout(Axis::Vertical)
                            .columns(form_cols)
                            .child(
                                Field::new()
                                    .label("Redirect or proxy missing local packs")
                                    .description("Useful when local storage lacks a pack (for example absent JP packs)")
                                    .col_span(form_cols as u16)
                                    .child(
                                        Switch::new("cdn-fallback-switch")
                                            .checked(self.cdn_fallback_enabled)
                                            .label(if self.cdn_fallback_enabled {
                                                "Fallback to failsafe CDN"
                                            } else {
                                                "Disabled (return 404 when missing locally)"
                                            })
                                            .on_change(cx.listener(|this, checked: &bool, window, cx| {
                                                this.toggle_cdn_fallback(*checked, window, cx);
                                            })),
                                    ),
                            )
                            .children(self.cdn_fallback_enabled.then(|| {
                                let opt = failsafe_cdn_option(self.selected_failsafe_cdn_id);
                                Field::new()
                                    .label("Failsafe CDN provider")
                                    .description(opt.detail)
                                    .col_span(
                                        if compact
                                            || self.selected_failsafe_cdn_id
                                                == FailsafeCdnId::Custom
                                        {
                                            1
                                        } else {
                                            2
                                        },
                                    )
                                    .child(
                                        v_flex()
                                            .min_w_0()
                                            .gap_1()
                                            .child(
                                                Select::new(&self.failsafe_cdn_select)
                                                    .id("failsafe-cdn-select")
                                                    .small()
                                                    .placeholder("Choose failsafe CDN"),
                                            )
                                            .when(
                                                self.selected_failsafe_cdn_id
                                                    != FailsafeCdnId::Custom,
                                                |el| {
                                                    el.child(
                                                        div()
                                                            .min_w_0()
                                                            .text_xs()
                                                            .font_family(
                                                                theme.mono_font_family.clone(),
                                                            )
                                                            .text_color(theme.muted_foreground)
                                                            .truncate()
                                                            .child(format!(
                                                                "Fallback target: {}",
                                                                opt.url
                                                            )),
                                                    )
                                                },
                                            ),
                                    )
                            }))
                            .children(
                                (self.cdn_fallback_enabled
                                    && self.selected_failsafe_cdn_id == FailsafeCdnId::Custom)
                                    .then(|| {
                                        Field::new()
                                            .label("Custom failsafe CDN URL")
                                            .description("HTTP(S) base URL ending in /static/")
                                            .child(
                                                Input::new(&self.failsafe_cdn_url_input).small(),
                                            )
                                    }),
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
                                v_flex()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_semibold()
                                            .text_color(theme.foreground)
                                            .child("Advanced slice delivery"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_family(theme.mono_font_family.clone())
                                            .text_color(theme.muted_foreground)
                                            .child(format!(
                                                "Auto-selected mode: {}",
                                                current_cap
                                            )),
                                    ),
                            )
                            .child(
                                Button::new("toggle-advanced-cdn-btn")
                                    .outline()
                                    .xsmall()
                                    .label(if self.show_advanced_cdn {
                                        "Hide options"
                                    } else {
                                        "Override mode"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_advanced_cdn = !this.show_advanced_cdn;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .when(self.show_advanced_cdn, |el| {
                        el.child(
                            v_flex()
                                .min_w_0()
                                .pt_3()
                                .gap_2()
                                .border_t_1()
                                .border_color(theme.border)
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(cap_help),
                                )
                                .child(
                                    RadioGroup::vertical("cdn-capability-radio")
                                        .children([
                                            "Server range proxy (nothing): external mirrors",
                                            "Mapped local slice (mapped_file): local .tar or folder",
                                            "Query range API (has_range_api): custom range mirrors",
                                            "Standalone files (static_file): pre-extracted static hosts",
                                        ])
                                        .selected_index(Some(self.cdn_capability_idx))
                                        .on_change(cx.listener(|this, ix: &usize, _, cx| {
                                            this.cdn_capability_idx = *ix;
                                            this.dirty = true;
                                            cx.notify();
                                        })),
                                ),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_tab_gameplay_pass(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let form_cols = if compact { 1 } else { 2 };
        let is_exchange_mode = self.subscription_mode_idx == 1;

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
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(theme.foreground)
                            .child("Gameplay & progression"),
                    )
                    .child(
                        Form::new()
                            .label_layout(Axis::Vertical)
                            .columns(form_cols)
                            .child(
                                Field::new()
                                    .label("Resource consumption preset")
                                    .description("Controls LP, AP, gacha currency, and item usage")
                                    .col_span(form_cols as u16)
                                    .child(
                                        if compact {
                                            RadioGroup::vertical("resource-preset-radio")
                                        } else {
                                            RadioGroup::horizontal("resource-preset-radio")
                                        }
                                            .children([
                                                "Comfortable (free LP/gacha)",
                                                "Free (unlimited)",
                                                "Original (authentic)",
                                            ])
                                            .selected_index(Some(self.resource_mode_idx))
                                            .on_change(cx.listener(|this, ix: &usize, _, cx| {
                                                this.resource_mode_idx = *ix;
                                                this.dirty = true;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(
                                Field::new()
                                    .label("Tap bond gain")
                                    .description("Bond points granted per Home partner tap")
                                    .child(Input::new(&self.tap_bond_input).small()),
                            )
                            .child(
                                Field::new()
                                    .label("Mission multiplier")
                                    .description("Progress multiplier for daily and free missions (1 = normal)")
                                    .child(Input::new(&self.mission_mult_input).small()),
                            )
                            .child(
                                Field::new()
                                    .label("New-player tutorial")
                                    .description("When disabled, new accounts skip straight to the Home screen")
                                    .col_span(form_cols as u16)
                                    .child(
                                        Switch::new("tutorial-enabled-switch")
                                            .checked(self.tutorial_enabled)
                                            .label(if self.tutorial_enabled {
                                                "Enabled for new accounts"
                                            } else {
                                                "Skipped for new accounts"
                                            })
                                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                                this.tutorial_enabled = *checked;
                                                this.dirty = true;
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    ),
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
                                    .child("All Stars Pass economy"),
                            )
                            .child(if is_exchange_mode {
                                Pill::primary().small().child("In-Game Exchange")
                            } else {
                                Pill::success().small().child("Free Auto")
                            }),
                    )
                    .child(
                        Form::new()
                            .label_layout(Axis::Vertical)
                            .columns(form_cols)
                            .child(
                                Field::new()
                                    .label("Membership distribution mode")
                                    .description("Choose automatic free passes or in-game Exchange renewals")
                                    .col_span(form_cols as u16)
                                    .child(
                                        RadioGroup::vertical("subscription-mode-radio")
                                            .children([
                                                "Free Auto (Default): active automatically with +50 daily Member Coins",
                                                "In-Game Exchange: buy or renew 30-day passes with Gold or Member Coins",
                                            ])
                                            .selected_index(Some(self.subscription_mode_idx))
                                            .on_change(cx.listener(|this, ix: &usize, _, cx| {
                                                this.subscription_mode_idx = *ix;
                                                this.dirty = true;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .children(is_exchange_mode.then(|| {
                                Field::new()
                                    .label("Gold Exchange price (30 days)")
                                    .description("Gold cost for Pass + Ticket #9034 (default 10,000,000)")
                                    .child(Input::new(&self.sub_gold_price_input).small())
                            }))
                            .children(is_exchange_mode.then(|| {
                                Field::new()
                                    .label("Member Coin renewal price (30 days)")
                                    .description("Member Coin cost for Pass + Ticket #9034 (default 500)")
                                    .child(Input::new(&self.sub_coin_price_input).small())
                            })),
                    )
                    .when(!is_exchange_mode, |el| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("Exchange prices are hidden while Free Auto is active. Switch to In-Game Exchange to customize Gold and Member Coin pass pricing."),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_tab_telemetry_notice(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let form_cols = if compact { 1 } else { 2 };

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
                                    .child("Local crash collector (/telemetry/*)"),
                            )
                            .child(if self.telemetry_collect_enabled {
                                Pill::primary().small().child(format!(
                                    "Collecting ({} stored)",
                                    self.total_crash_count
                                ))
                            } else {
                                Pill::success().small().child("Sink only (zero storage)")
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Redirected APK telemetry stays on this server with zero external Google traffic."),
                    )
                    .child(
                        Form::new()
                            .label_layout(Axis::Vertical)
                            .columns(form_cols)
                            .child(
                                Field::new()
                                    .label("Crash collection")
                                    .description("OFF returns 204/200 without storing payloads; ON saves incoming Crashlytics and SmartBeat reports locally")
                                    .col_span(if self.telemetry_collect_enabled && !compact {
                                        1
                                    } else {
                                        form_cols as u16
                                    })
                                    .child(
                                        Switch::new("telemetry-collect-switch")
                                            .checked(self.telemetry_collect_enabled)
                                            .label(if self.telemetry_collect_enabled {
                                                "Store crash reports locally"
                                            } else {
                                                "Sink only (no disk storage)"
                                            })
                                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                                this.telemetry_collect_enabled = *checked;
                                                this.dirty = true;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .children(self.telemetry_collect_enabled.then(|| {
                                Field::new()
                                    .label("Retention (days)")
                                    .description("Auto-prune reports older than N days (1 to 365)")
                                    .child(Input::new(&self.crash_retention_input).small())
                            })),
                    )
                    .when(
                        self.telemetry_collect_enabled
                            || self.total_crash_count > 0
                            || !self.recent_crashes.is_empty(),
                        |el| {
                            let selected_record = self.selected_crash_id.and_then(|sid| {
                                self.recent_crashes.iter().find(|r| r.id == sid).cloned()
                            });
                            let selected_insp = self.selected_crash_inspection.clone();
                            let view_hex = self.crash_view_hex;

                            el.child(
                                v_flex()
                                    .min_w_0()
                                    .pt_3()
                                    .gap_3()
                                    .border_t_1()
                                    .border_color(theme.border)
                                    .child(
                                        h_flex()
                                            .min_w_0()
                                            .flex_wrap()
                                            .justify_between()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_semibold()
                                                    .text_color(theme.muted_foreground)
                                                    .child(format!(
                                                        "Stored crash reports ({} total, showing latest {})",
                                                        format_commas(
                                                            self.total_crash_count
                                                                .clamp(0, i32::MAX as i64)
                                                                as i32
                                                        ),
                                                        self.recent_crashes.len()
                                                    )),
                                            )
                                            .child(
                                                h_flex()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(
                                                        Button::new("refresh-crashes-btn")
                                                            .ghost()
                                                            .xsmall()
                                                            .icon(IconName::Undo2)
                                                            .label("Refresh")
                                                            .on_click(cx.listener(|this, _, _, cx| {
                                                                this.refresh_crash_reports(cx);
                                                            })),
                                                    )
                                                    .child(
                                                        Button::new("open-crashes-dir-btn")
                                                            .outline()
                                                            .xsmall()
                                                            .icon(IconName::FolderOpen)
                                                            .label("Open folder")
                                                            .on_click(cx.listener(|this, _, window, cx| {
                                                                this.open_crashes_folder(window, cx);
                                                            })),
                                                    )
                                                    .child(
                                                        Button::new("purge-crashes-btn")
                                                            .danger()
                                                            .xsmall()
                                                            .disabled(self.total_crash_count == 0)
                                                            .label("Purge all")
                                                            .on_click(cx.listener(|this, _, window, cx| {
                                                                this.purge_crash_reports(window, cx);
                                                            })),
                                                    ),
                                            ),
                                    )
                                    .when(self.recent_crashes.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .p_3()
                                                .rounded(theme.radius)
                                                .border_1()
                                                .border_color(theme.border)
                                                .bg(theme.secondary)
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .child("No crash reports stored yet. Redirected Crashlytics and SmartBeat uploads will appear here once clients send a crash report."),
                                        )
                                    })
                                    .when(!self.recent_crashes.is_empty(), |el| {
                                        el.child(
                                            v_flex()
                                                .id("settings-crash-list-scroll")
                                                .min_w_0()
                                                .max_h(px(240.0))
                                                .overflow_y_scrollbar()
                                                .gap_1p5()
                                                .children(self.recent_crashes.iter().map(|c| {
                                                    let cid = c.id;
                                                    let is_selected = self.selected_crash_id == Some(cid);
                                                    let src_tag = match c.source.as_str() {
                                                        "crashlytics_report" | "crashlytics_minidump" | "unity_error" => {
                                                            Pill::danger().small().child(c.source.clone())
                                                        }
                                                        "smartbeat_error" | "smartbeat_crash" | "smartbeat_minidump" => {
                                                            Pill::warning().small().child(c.source.clone())
                                                        }
                                                        _ => Pill::secondary().small().child(c.source.clone()),
                                                    };
                                                    let ip_label = if c.client_ip.trim().is_empty() {
                                                        "-".to_string()
                                                    } else {
                                                        c.client_ip.trim().to_string()
                                                    };
                                                    h_flex()
                                                        .id(("crash-row", cid as usize))
                                                        .min_w_0()
                                                        .px_2p5()
                                                        .py_1p5()
                                                        .gap_2()
                                                        .items_center()
                                                        .cursor_pointer()
                                                        .rounded(theme.radius)
                                                        .border_1()
                                                        .border_color(if is_selected {
                                                            theme.primary
                                                        } else {
                                                            theme.border
                                                        })
                                                        .bg(if is_selected {
                                                            theme.secondary
                                                        } else {
                                                            theme.background
                                                        })
                                                        .hover(|s| s.bg(theme.secondary))
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            this.select_crash_report(cid, cx);
                                                        }))
                                                        .child(
                                                            div()
                                                                .flex_shrink_0()
                                                                .text_xs()
                                                                .font_family(theme.mono_font_family.clone())
                                                                .font_semibold()
                                                                .text_color(theme.foreground)
                                                                .child(format!("#{}", cid)),
                                                        )
                                                        .child(div().flex_shrink_0().child(src_tag))
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .text_xs()
                                                                .text_color(theme.foreground)
                                                                .truncate()
                                                                .child(if c.summary.trim().is_empty() {
                                                                    "(no summary)".to_string()
                                                                } else {
                                                                    c.summary.trim().to_string()
                                                                }),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_shrink_0()
                                                                .text_xs()
                                                                .font_family(theme.mono_font_family.clone())
                                                                .text_color(theme.muted_foreground)
                                                                .child(format!(
                                                                    "{} | {} B | {}",
                                                                    ip_label,
                                                                    format_commas(
                                                                        c.payload_size.clamp(0, i32::MAX as i64) as i32
                                                                    ),
                                                                    format_unix_utc(c.received_at)
                                                                )),
                                                        )
                                                })),
                                        )
                                        .child(
                                            if let (Some(rec), Some(insp)) = (selected_record, selected_insp) {
                                                let rec_id = rec.id;
                                                let payload_heading = if view_hex {
                                                    "Hex dump (first 2,048 bytes)".to_string()
                                                } else if insp.file_exists {
                                                    if insp.is_mostly_text {
                                                        if insp.truncated {
                                                            format!(
                                                                "Payload text (first {} of {} bytes)",
                                                                format_commas(insp.preview_bytes_read as i32),
                                                                format_commas(insp.file_size.min(i32::MAX as u64) as i32),
                                                            )
                                                        } else {
                                                            format!(
                                                                "Payload text ({} bytes)",
                                                                format_commas(insp.preview_bytes_read as i32),
                                                            )
                                                        }
                                                    } else if insp.truncated {
                                                        format!(
                                                            "Extracted readable strings (from first {} of {} binary bytes)",
                                                            format_commas(insp.preview_bytes_read as i32),
                                                            format_commas(insp.file_size.min(i32::MAX as u64) as i32),
                                                        )
                                                    } else {
                                                        format!(
                                                            "Extracted readable strings ({} binary bytes)",
                                                            format_commas(insp.preview_bytes_read as i32),
                                                        )
                                                    }
                                                } else {
                                                    "Stored database preview (raw .bin file not on disk)".to_string()
                                                };
                                                let viewer_body = if view_hex {
                                                    if insp.hex_preview.is_empty() {
                                                        "(No raw bytes available for hex dump.)".to_string()
                                                    } else {
                                                        insp.hex_preview.clone()
                                                    }
                                                } else if insp.text_preview.trim().is_empty() {
                                                    "(No printable UTF-8 or ASCII strings found. Switch to Hex view or open the .bin file.)".to_string()
                                                } else {
                                                    insp.text_preview.clone()
                                                };
                                                let copy_payload = viewer_body.clone();
                                                let meta_line = format!(
                                                    "Received: {}  |  IP: {}  |  App: {}  |  Type: {}  |  Size: {} B",
                                                    format_unix_utc(rec.received_at),
                                                    if rec.client_ip.trim().is_empty() { "-" } else { rec.client_ip.trim() },
                                                    if rec.app_id.trim().is_empty() { "-" } else { rec.app_id.trim() },
                                                    if rec.content_type.trim().is_empty() { "-" } else { rec.content_type.trim() },
                                                    format_commas(rec.payload_size.clamp(0, i32::MAX as i64) as i32),
                                                );
                                                v_flex()
                                                    .min_w_0()
                                                    .p_3()
                                                    .gap_2()
                                                    .rounded(theme.radius)
                                                    .border_1()
                                                    .border_color(theme.primary)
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
                                                                    .items_center()
                                                                    .gap_2()
                                                                    .child(
                                                                        div()
                                                                            .text_sm()
                                                                            .font_semibold()
                                                                            .text_color(theme.foreground)
                                                                            .child(format!("Crash Report #{}", rec_id)),
                                                                    )
                                                                    .child(Pill::secondary().small().child(rec.source.clone()))
                                                                    .child(if insp.file_exists {
                                                                        Pill::success().small().child("On disk")
                                                                    } else {
                                                                        Pill::secondary().small().child("Metadata only")
                                                                    }),
                                                            )
                                                            .child(
                                                                h_flex()
                                                                    .items_center()
                                                                    .gap_2()
                                                                    .child(
                                                                        TabBar::new("crash-view-mode-tabs")
                                                                            .segmented()
                                                                            .small()
                                                                            .selected_index(if view_hex { 1 } else { 0 })
                                                                            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                                                                                this.crash_view_hex = *ix == 1;
                                                                                cx.notify();
                                                                            }))
                                                                            .child(Tab::new().label("Text"))
                                                                            .child(Tab::new().label("Hex")),
                                                                    )
                                                                    .child(
                                                                        Button::new("copy-crash-payload-btn")
                                                                            .outline()
                                                                            .xsmall()
                                                                            .label("Copy")
                                                                            .on_click(cx.listener(move |_, _, window, cx| {
                                                                                cx.write_to_clipboard(ClipboardItem::new_string(copy_payload.clone()));
                                                                                window.push_notification(
                                                                                    Notification::info(format!("Copied crash #{} payload to clipboard", rec_id)),
                                                                                    cx,
                                                                                );
                                                                            })),
                                                                    )
                                                                    .child(
                                                                        Button::new("delete-single-crash-btn")
                                                                            .danger()
                                                                            .xsmall()
                                                                            .label("Delete")
                                                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                                                this.delete_crash_report(rec_id, window, cx);
                                                                            })),
                                                                    )
                                                                    .child(
                                                                        Button::new("close-crash-inspector-btn")
                                                                            .ghost()
                                                                            .xsmall()
                                                                            .label("Close")
                                                                            .on_click(cx.listener(|this, _, _, cx| {
                                                                                this.selected_crash_id = None;
                                                                                this.selected_crash_inspection = None;
                                                                                cx.notify();
                                                                            })),
                                                                    ),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(theme.muted_foreground)
                                                            .child(meta_line),
                                                    )
                                                    .when(!rec.file_path.trim().is_empty(), |el| {
                                                        el.child(
                                                            div()
                                                                .text_xs()
                                                                .font_family(theme.mono_font_family.clone())
                                                                .text_color(theme.muted_foreground)
                                                                .child(format!("File: {}", rec.file_path.trim())),
                                                        )
                                                    })
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .font_semibold()
                                                            .text_color(theme.muted_foreground)
                                                            .child(payload_heading),
                                                    )
                                                    .child(
                                                        div()
                                                            .id("settings-crash-payload-scroll")
                                                            .min_w_0()
                                                            .max_h(px(300.0))
                                                            .overflow_y_scrollbar()
                                                            .p_3()
                                                            .rounded(theme.radius)
                                                            .border_1()
                                                            .border_color(theme.border)
                                                            .bg(theme.secondary)
                                                            .text_xs()
                                                            .font_family(theme.mono_font_family.clone())
                                                            .text_color(theme.foreground)
                                                            .child(viewer_body),
                                                    )
                                                    .into_any_element()
                                            } else {
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .child("Click any crash report row above to inspect its metadata, readable payload, and hex dump.")
                                                    .into_any_element()
                                            }
                                        )
                                    }),
                            )
                        },
                    ),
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
                                    .child("First-login server notice (CautionOnly)"),
                            )
                            .child(if self.server_notice_enabled {
                                Pill::primary().small().child("Enabled")
                            } else {
                                Pill::secondary().small().child("Disabled")
                            }),
                    )
                    .child(
                        Form::new()
                            .label_layout(Axis::Vertical)
                            .columns(form_cols)
                            .child(
                                Field::new()
                                    .label("Show notice on first login")
                                    .description("Displays a native in-game popup with an Understood checkbox once per version")
                                    .col_span(if self.server_notice_enabled && !compact {
                                        1
                                    } else {
                                        form_cols as u16
                                    })
                                    .child(
                                        Switch::new("server-notice-switch")
                                            .checked(self.server_notice_enabled)
                                            .label(if self.server_notice_enabled {
                                                "Enabled on login"
                                            } else {
                                                "Disabled"
                                            })
                                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                                this.server_notice_enabled = *checked;
                                                this.dirty = true;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .children(self.server_notice_enabled.then(|| {
                                Field::new()
                                    .label("Notice version")
                                    .description("Incrementing shows the notice once again to all accounts")
                                    .child(
                                        Input::new(&self.server_notice_version_input).small(),
                                    )
                            }))
                            .children(self.server_notice_enabled.then(|| {
                                Field::new()
                                    .label("Notice title")
                                    .child(Input::new(&self.server_notice_title_input).small())
                            }))
                            .children(self.server_notice_enabled.then(|| {
                                Field::new()
                                    .label("Notice message")
                                    .description("Welcome text, rules, or local crash collection disclosure")
                                    .child(
                                        Input::new(&self.server_notice_message_input).small(),
                                    )
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_tab_web_admin(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let web_admin_configured = self
            .loaded_config
            .as_ref()
            .is_some_and(RuntimeConfig::is_web_admin_configured);
        let configured_user = self
            .loaded_config
            .as_ref()
            .map(|c| c.effective_admin_username().to_string())
            .unwrap_or_else(|| "admin".to_string());
        let active_clients = self.authorized_clients.active_count();
        let server_fp = self
            .server_control_identity
            .as_ref()
            .map(|id| id.fingerprint.clone())
            .unwrap_or_else(|| "Pending workspace load".to_string());
        let current_ctrl_bind = self.control_rpc_address_input.read(cx).value().trim().to_string();
        let current_pair_host = self.pair_client_host_input.read(cx).value().trim().to_string();
        let ctrl_is_loopback = current_ctrl_bind.starts_with("127.")
            || current_ctrl_bind.starts_with("localhost:")
            || current_ctrl_bind.starts_with("[::1]:");
        let pair_is_non_loopback = !current_pair_host.is_empty()
            && current_pair_host != "127.0.0.1"
            && current_pair_host != "localhost"
            && current_pair_host != "::1";
        let lan_ip_for_btn = self.detected_lan_ip.clone();

        v_flex()
            .min_w_0()
            .gap_4()
            // Card 1: Encrypted Remote Mobile Clients (Recommended)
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
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(theme.foreground)
                                    .child("Encrypted Remote Mobile Clients (Noise_IKpsk2, Recommended)"),
                            )
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .gap_1p5()
                                    .child(if self.control_rpc_enabled {
                                        Pill::success().small().child("Control RPC ON")
                                    } else {
                                        Pill::secondary().small().child("Control RPC OFF")
                                    })
                                    .child(Pill::info().small().child(format!(
                                        "{} active device(s)",
                                        active_clients
                                    ))),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Allows the Android APK (Client Mode) to control this server over a WireGuard-style Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s tunnel with per-client 256-bit PSK. Unauthenticated scanners, crawlers, or revoked keys receive 0 bytes and are silently dropped."),
                    )
                    .child(
                        Form::new()
                            .label_layout(Axis::Vertical)
                            .columns(if compact { 1 } else { 2 })
                            .child(
                                Field::new()
                                    .label("Encrypted control RPC listener")
                                    .description("Click Save settings above after toggling or changing bind address (restart server to rebind)")
                                    .child(
                                        Switch::new("settings-control-rpc-switch")
                                            .checked(self.control_rpc_enabled)
                                            .label(if self.control_rpc_enabled {
                                                "Enabled (silent-drop Noise_IKpsk2)"
                                            } else {
                                                "Disabled"
                                            })
                                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                                this.control_rpc_enabled = *checked;
                                                this.dirty = true;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(
                                Field::new()
                                    .label("Control bind address")
                                    .description("Use 0.0.0.0:8081 for Wi-Fi / WLAN access, or 127.0.0.1:8081 for USB ADB / SSH only")
                                    .child(Input::new(&self.control_rpc_address_input).small()),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                Button::new("ctrl-preset-wlan-btn")
                                    .outline()
                                    .small()
                                    .label(match &lan_ip_for_btn {
                                        Some(ip) => format!("Use WLAN (0.0.0.0:8081 / {})", ip),
                                        None => "Use WLAN (0.0.0.0:8081)".to_string(),
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.control_rpc_enabled = true;
                                        this.control_rpc_address_input.update(cx, |s, cx| {
                                            s.set_value("0.0.0.0:8081".to_string(), window, cx)
                                        });
                                        if let Some(ip) = this.detected_lan_ip.clone() {
                                            this.pair_client_host_input.update(cx, |s, cx| {
                                                s.set_value(ip, window, cx)
                                            });
                                        }
                                        this.save_config(window, cx);
                                        window.push_notification(
                                            Notification::info(
                                                "Saved Control RPC bind 0.0.0.0:8081. Click Restart in Overview to accept WLAN handshakes.",
                                            )
                                            .title("Restart server to apply WLAN bind"),
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                Button::new("ctrl-preset-usb-btn")
                                    .outline()
                                    .small()
                                    .label("Use USB / Localhost (127.0.0.1:8081)")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.control_rpc_enabled = true;
                                        this.control_rpc_address_input.update(cx, |s, cx| {
                                            s.set_value("127.0.0.1:8081".to_string(), window, cx)
                                        });
                                        this.pair_client_host_input.update(cx, |s, cx| {
                                            s.set_value("127.0.0.1".to_string(), window, cx)
                                        });
                                        this.save_config(window, cx);
                                        window.push_notification(
                                            Notification::info(
                                                "Saved Control RPC bind 127.0.0.1:8081. Click Restart in Overview to apply.",
                                            )
                                            .title("Restart server to apply USB bind"),
                                            cx,
                                        );
                                    })),
                            ),
                    )
                    .when(ctrl_is_loopback && pair_is_non_loopback, |el| {
                        el.child(
                            Alert::warning(
                                "ctrl-wlan-bind-warn",
                                "Control bind address is 127.0.0.1:8081 (loopback only), so phones on Wi-Fi / WLAN cannot connect. Click 'Use WLAN (0.0.0.0:8081)', click Save settings above, restart the server, and allow TCP 8081 in your PC firewall.",
                            )
                            .title("WLAN Handshake Requires 0.0.0.0:8081"),
                        )
                    })
                    .child(
                        h_flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .p_2p5()
                            .rounded(theme.radius)
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.group_box)
                            .child(
                                v_flex()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_semibold()
                                            .text_color(theme.muted_foreground)
                                            .child("Server Curve25519 fingerprint"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_family(theme.mono_font_family.clone())
                                            .text_color(theme.foreground)
                                            .child(server_fp),
                                    ),
                            ),
                    )
                    // Primary: Wireless LAN Handshake Pair (Zero copy-paste, key-pinned trust)
                    .child(
                        v_flex()
                            .gap_2p5()
                            .p_3()
                            .rounded(theme.radius)
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.group_box)
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .justify_between()
                                    .items_center()
                                    .gap_2()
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
                                                    .child("Wireless LAN Handshake Pair (Zero Copy-Paste)"),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .child("Tap 'Ready to Pair on WLAN' on your Android APK, then scan here and click Pair. Exchanges keys + 256-bit PSK inside an encrypted Noise_IK handshake so future IP changes or tunnels stay trusted by key."),
                                            ),
                                    )
                                    .child(
                                        Button::new("scan-wlan-apks-btn")
                                            .primary()
                                            .small()
                                            .icon(IconName::RefreshCw)
                                            .label(if self.lan_scan_busy {
                                                "Sniffing WLAN..."
                                            } else {
                                                "Scan WLAN for Android APKs"
                                            })
                                            .disabled(self.lan_scan_busy || self.lan_pair_busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.scan_wlan_apk_clients(window, cx);
                                            })),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_semibold()
                                            .text_color(theme.muted_foreground)
                                            .child("Grant scope:"),
                                    )
                                    .child(
                                        RadioGroup::horizontal("lan-pair-scope-radio")
                                            .children(["Admin (full control)", "Read-only"])
                                            .selected_index(Some(self.pair_client_scope_idx))
                                            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                                                this.pair_client_scope_idx = *ix;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .when_some(self.lan_pair_active_sas.clone(), |el, sas| {
                                el.child(
                                    Alert::info(
                                        "lan-pair-sas-banner",
                                        format!(
                                            "Confirm verification code {} on your phone and tap 'Trust & Accept'.",
                                            sas
                                        ),
                                    )
                                    .title("Waiting for Phone Approval"),
                                )
                            })
                            .when_some(self.lan_pair_status.as_ref(), |el, (is_err, msg)| {
                                let alert = if *is_err {
                                    Alert::warning("lan-pair-status-alert", msg.clone())
                                        .title("Wireless LAN Pair")
                                } else {
                                    Alert::success("lan-pair-status-alert", msg.clone())
                                        .title("Wireless LAN Pair")
                                };
                                el.child(alert)
                            })
                            .when(!self.discovered_apks.is_empty(), |el| {
                                el.child(
                                    v_flex()
                                        .gap_1p5()
                                        .children(self.discovered_apks.iter().enumerate().map(|(ix, apk)| {
                                            let apk_for_pair = apk.clone();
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
                                                .bg(theme.background)
                                                .child(
                                                    v_flex()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .gap_0p5()
                                                        .child(
                                                            h_flex()
                                                                .flex_wrap()
                                                                .items_center()
                                                                .gap_1p5()
                                                                .child(
                                                                    div()
                                                                        .text_xs()
                                                                        .font_semibold()
                                                                        .text_color(theme.foreground)
                                                                        .child(apk.device_name.clone()),
                                                                )
                                                                .child(
                                                                    Pill::info()
                                                                        .small()
                                                                        .child(format!(
                                                                            "{}:{}",
                                                                            apk.ip, apk.pair_tcp_port
                                                                        )),
                                                                ),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .font_family(theme.mono_font_family.clone())
                                                                .text_color(theme.muted_foreground)
                                                                .child(format!(
                                                                    "Key: {}",
                                                                    apk.fingerprint
                                                                )),
                                                        ),
                                                )
                                                .child(
                                                    Button::new(SharedString::from(format!(
                                                        "lan-pair-apk-{}",
                                                        ix
                                                    )))
                                                    .primary()
                                                    .small()
                                                    .icon(IconName::Check)
                                                    .label("Pair & Handshake")
                                                    .disabled(self.lan_pair_busy)
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.handshake_pair_discovered_apk(
                                                                apk_for_pair.clone(),
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    )),
                                                )
                                        })),
                                )
                            }),
                    )
                    // Collapsible manual fallback (for headless/non-LAN pairing)
                    .child(
                        h_flex().child(
                            Button::new("toggle-manual-pair-fallback-btn")
                                .outline()
                                .small()
                                .label(if self.show_manual_pair_fallback {
                                    "Hide manual key pairing fallback"
                                } else {
                                    "Advanced: Manual key paste fallback"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_manual_pair_fallback = !this.show_manual_pair_fallback;
                                    cx.notify();
                                })),
                        ),
                    )
                    .when(self.show_manual_pair_fallback, |el| {
                        el.child(
                            Form::new()
                                .label_layout(Axis::Vertical)
                                .columns(if compact { 1 } else { 2 })
                                .child(
                                    Field::new()
                                        .label("Device label")
                                        .child(Input::new(&self.pair_client_name_input).small()),
                                )
                                .child(
                                    Field::new()
                                        .label("Reachable server host (for pairing blob)")
                                        .child(Input::new(&self.pair_client_host_input).small()),
                                )
                                .child(
                                    Field::new()
                                        .label("Android APK public key (idolfestive-pub-v1:...)")
                                        .col_span(if compact { 1 } else { 2 })
                                        .child(Input::new(&self.pair_client_pubkey_input).small()),
                                )
                                .footer(
                                    h_flex().gap_2().child(
                                        Button::new("authorize-mobile-client-btn")
                                            .primary()
                                            .small()
                                            .icon(IconName::Check)
                                            .label("Authorize & generate pairing blob")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.authorize_remote_client(window, cx);
                                            })),
                                    ),
                                ),
                        )
                    })
                    .when_some(self.last_pairing_blob.clone(), |el, blob| {
                        let blob_copy = blob.clone();
                        el.child(
                            v_flex()
                                .gap_2()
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
                                                .child("One-time pairing blob (paste into Android APK -> Remote Host)"),
                                        )
                                        .child(
                                            Button::new("copy-pairing-blob-btn")
                                                .outline()
                                                .small()
                                                .icon(IconName::Copy)
                                                .label("Copy pairing blob")
                                                .on_click(cx.listener(move |_, _, window, cx| {
                                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                                        blob_copy.clone(),
                                                    ));
                                                    window.push_notification(
                                                        Notification::success(
                                                            "Pairing blob copied to clipboard",
                                                        )
                                                        .title("Copied"),
                                                        cx,
                                                    );
                                                })),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(theme.mono_font_family.clone())
                                        .text_color(theme.muted_foreground)
                                        .child(blob),
                                ),
                        )
                    })
                    .child(
                        v_flex()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(theme.muted_foreground)
                                    .child("Authorized mobile clients (revocations apply immediately)"),
                            )
                            .child(if self.authorized_clients.clients.is_empty() {
                                div()
                                    .p_3()
                                    .rounded(theme.radius)
                                    .border_1()
                                    .border_color(theme.border)
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("No mobile clients paired yet. Open Remote Host Mode in the Android APK to copy its idolfestive-pub-v1 key.")
                                    .into_any_element()
                            } else {
                                v_flex()
                                    .gap_1p5()
                                    .children(self.authorized_clients.clients.iter().map(|c| {
                                        let cid_revoke = c.id.clone();
                                        let cid_remove = c.id.clone();
                                        let last_seen = c
                                            .last_seen_at
                                            .as_deref()
                                            .unwrap_or("never connected");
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
                                                        h_flex()
                                                            .flex_wrap()
                                                            .items_center()
                                                            .gap_1p5()
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .font_semibold()
                                                                    .text_color(theme.foreground)
                                                                    .child(c.name.clone()),
                                                            )
                                                            .child(if c.revoked {
                                                                Pill::danger().small().child("Revoked")
                                                            } else if c.scope.allows_admin() {
                                                                Pill::primary().small().child("Admin")
                                                            } else {
                                                                Pill::secondary().small().child("Read-only")
                                                            }),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .font_family(theme.mono_font_family.clone())
                                                            .text_color(theme.muted_foreground)
                                                            .child(format!(
                                                                "{} | last seen: {}",
                                                                c.fingerprint, last_seen
                                                            )),
                                                    ),
                                            )
                                            .child(
                                                h_flex()
                                                    .gap_1p5()
                                                    .when(!c.revoked, |btns| {
                                                        btns.child(
                                                            Button::new(SharedString::from(format!(
                                                                "revoke-cli-{}",
                                                                c.id
                                                            )))
                                                            .outline()
                                                            .small()
                                                            .label("Revoke")
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    this.revoke_remote_client(
                                                                        cid_revoke.clone(),
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            )),
                                                        )
                                                    })
                                                    .child(
                                                        Button::new(SharedString::from(format!(
                                                            "remove-cli-{}",
                                                            c.id
                                                        )))
                                                        .danger()
                                                        .small()
                                                        .label("Remove")
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.remove_remote_client(
                                                                    cid_remove.clone(),
                                                                    window,
                                                                    cx,
                                                                );
                                                            },
                                                        )),
                                                    ),
                                            )
                                    }))
                                    .into_any_element()
                            }),
                    ),
            )
            // Card 2: Browser Web Admin Panel (Opt-in, Not Recommended)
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
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(theme.foreground)
                                    .child("Browser Web Admin panel (Opt-in, Not Recommended)"),
                            )
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .gap_1p5()
                                    .child(if self.web_admin_enabled {
                                        Pill::warning().small().child("Opted in (HTTP exposed)")
                                    } else {
                                        Pill::success().small().child("Disabled (404, Recommended)")
                                    })
                                    .child(if web_admin_configured {
                                        Pill::info()
                                            .small()
                                            .child(format!("Credentials ({})", configured_user))
                                    } else {
                                        Pill::secondary().small().child("No password")
                                    }),
                            ),
                    )
                    .child(
                        Alert::warning(
                            "web-admin-ai-warning",
                            "Enabling the browser Web Admin panel is NOT recommended. Automated AI-driven exploit scanners, credential-stuffing bots, and coordinated web crawlers aggressively target exposed HTTP admin endpoints. If your server is ever reachable outside localhost, keeping Web Admin OFF (returning bare 404) and managing locally via this Desktop GUI or via the encrypted Noise_IKpsk2 Android client above is strongly advised.",
                        )
                        .title("Security Warning: Exposed HTTP Admin Risk"),
                    )
                    .child(
                        Switch::new("settings-web-admin-enabled-switch")
                            .checked(self.web_admin_enabled)
                            .label(if self.web_admin_enabled {
                                "Browser Web Admin ENABLED (click Save settings above & restart server)"
                            } else {
                                "Browser Web Admin DISABLED (all /webui/* routes return bare 404)"
                            })
                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                this.web_admin_enabled = *checked;
                                this.dirty = true;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!(
                                "If you opt in, Browser Web Admin still stays locked until Argon2id credentials are set below or via CLI (idolfestive --set-webadmin-password). Passwords require at least {} characters and immediately revoke active browser sessions.",
                                MIN_ADMIN_PASSWORD_LEN
                            )),
                    )
                    .child(
                        Form::new()
                            .label_layout(Axis::Vertical)
                            .columns(if compact { 1 } else { 3 })
                            .child(
                                Field::new()
                                    .label("Admin username")
                                    .child(Input::new(&self.webadmin_user_input).small()),
                            )
                            .child(
                                Field::new()
                                    .label("New password")
                                    .child(
                                        Input::new(&self.webadmin_pass_input)
                                            .small()
                                            .mask_toggle(),
                                    ),
                            )
                            .child(
                                Field::new()
                                    .label("Confirm password")
                                    .child(
                                        Input::new(&self.webadmin_confirm_input)
                                            .small()
                                            .mask_toggle(),
                                    ),
                            )
                            .footer(
                                h_flex()
                                    .flex_wrap()
                                    .gap_2()
                                    .child(
                                        Button::new("save-webadmin-btn")
                                            .primary()
                                            .small()
                                            .icon(IconName::Check)
                                            .label(if web_admin_configured {
                                                "Reset password"
                                            } else {
                                                "Set password"
                                            })
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.save_webadmin_credentials(window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("clear-webadmin-btn")
                                            .danger()
                                            .small()
                                            .disabled(!web_admin_configured)
                                            .label("Lock Web Admin")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.clear_webadmin_credentials(window, cx);
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Credential changes save immediately; the enable/disable toggles save with the Save settings button above."),
                    ),
            )
            .into_any_element()
    }
}

impl Render for SettingsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let compact = window.viewport_size().width < window.rem_size() * 72.0;

        if self.loading {
            let theme = cx.theme();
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
                        .child("Reading config.json..."),
                )
                .into_any_element();
        }

        if self.loaded_config.is_none()
            && let Some(err) = self.load_error.clone()
        {
            return div()
                .p_6()
                .child(Alert::error("settings-load-err", err).title("Configuration unavailable"))
                .into_any_element();
        }

        let config_path_label = self
            .config_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "config.json".to_string());

        let has_changes = self.has_unsaved_changes(cx);
        let show_global_save = self.active_tab != SettingsTab::WebAdmin || has_changes;
        let tab_body = match self.active_tab {
            SettingsTab::General => self.render_tab_general(compact, cx),
            SettingsTab::DataPaths => self.render_tab_data_paths(compact, cx),
            SettingsTab::AssetsCdn => self.render_tab_assets_cdn(compact, cx),
            SettingsTab::GameplayPass => self.render_tab_gameplay_pass(compact, cx),
            SettingsTab::TelemetryNotice => self.render_tab_telemetry_notice(compact, cx),
            SettingsTab::WebAdmin => self.render_tab_web_admin(compact, cx),
        };
        let theme = cx.theme();
        let load_err_banner = self.load_error.clone();

        div()
            .id("settings-scroll")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .min_w_0()
                    .p_5()
                    .gap_4()
                    .when_some(load_err_banner, |el, err| {
                        el.child(
                            Alert::warning(
                                "settings-missing-dirs-banner",
                                format!(
                                    "Required server directories were not found in the default workspace. Configure where your files are stored in the Data Paths tab below and click Save settings to reload.\n\nDetails: {}",
                                    err
                                ),
                            )
                            .title("Server directories need to be configured"),
                        )
                    })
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
                                                    .text_lg()
                                                    .font_semibold()
                                                    .text_color(theme.foreground)
                                                    .child("Settings"),
                                            )
                                            .when(has_changes, |el| {
                                                el.child(
                                                    Pill::warning()
                                                        .small()
                                                        .child("Unsaved changes"),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_family(theme.mono_font_family.clone())
                                            .text_color(theme.muted_foreground)
                                            .truncate()
                                            .child(config_path_label),
                                    ),
                            )
                            .when(show_global_save, |el| {
                                el.child(
                                    h_flex()
                                        .flex_shrink_0()
                                        .gap_2()
                                        .child(
                                            Button::new("reset-settings-btn")
                                                .outline()
                                                .small()
                                                .disabled(!has_changes)
                                                .label("Revert")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.reset_form(window, cx);
                                                })),
                                        )
                                        .child(
                                            Button::new("save-settings-btn")
                                                .primary()
                                                .small()
                                                .icon(IconName::Check)
                                                .label("Save settings")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.save_config(window, cx);
                                                })),
                                        ),
                                )
                            }),
                    )
                    .child(
                        TabBar::new("settings-section-tabs")
                            .segmented()
                            .w_full()
                            .min_w_0()
                            .menu(true)
                            .selected_index(self.active_tab.to_ix())
                            .on_click(cx.listener(|this, ix, _, cx| {
                                this.active_tab = SettingsTab::from_ix(*ix);
                                cx.notify();
                            }))
                            .child(Tab::new().label("General"))
                            .child(Tab::new().label("Data Paths"))
                            .child(Tab::new().label("Assets & CDN"))
                            .child(Tab::new().label("Gameplay & Pass"))
                            .child(Tab::new().label("Telemetry & Notice"))
                            .child(Tab::new().label("Remote & Web Admin")),
                    )
                    .child(tab_body),
            )
            .into_any_element()
    }
}

#[cfg(target_os = "linux")]
fn fallback_pick_local_cdn(
    initial_dir: &Path,
    pick_directory: bool,
) -> anyhow::Result<Option<PathBuf>> {
    let start_arg = format!("{}/", initial_dir.display());
    let mut zenity_args = vec![
        "--file-selection".to_string(),
        format!("--filename={}", start_arg),
    ];
    if pick_directory {
        zenity_args.push("--directory".to_string());
        zenity_args.push("--title=Select Local CDN Folder".to_string());
    } else {
        zenity_args.push("--title=Select Local CDN Archive (.tar)".to_string());
        zenity_args.push("--file-filter=TAR archives (*.tar) | *.tar *.TAR".to_string());
        zenity_args.push("--file-filter=All files | *".to_string());
    }
    if let Ok(out) = Command::new("zenity").args(&zenity_args).output() {
        if out.status.success() {
            let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return Ok((!p.is_empty()).then(|| PathBuf::from(p)));
        }
        if out.status.code() == Some(1) {
            return Ok(None);
        }
    }
    let kdialog_res = if pick_directory {
        Command::new("kdialog")
            .args(["--getexistingdirectory", &initial_dir.display().to_string()])
            .output()
    } else {
        Command::new("kdialog")
            .args([
                "--getopenfilename",
                &initial_dir.display().to_string(),
                "*.tar|TAR archive",
            ])
            .output()
    };
    if let Ok(out) = kdialog_res {
        if out.status.success() {
            let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return Ok((!p.is_empty()).then(|| PathBuf::from(p)));
        }
        if out.status.code() == Some(1) {
            return Ok(None);
        }
    }
    anyhow::bail!("No desktop file picker (portal, zenity, or kdialog) available")
}

#[cfg(not(target_os = "linux"))]
fn fallback_pick_local_cdn(
    _initial_dir: &Path,
    _pick_directory: bool,
) -> anyhow::Result<Option<PathBuf>> {
    anyhow::bail!("Native file dialog returned an error")
}

#[cfg(test)]
mod tests {
    use super::{FailsafeCdnId, TrustedCdnId, classify_cdn_url, classify_failsafe_cdn_url};

    #[test]
    fn classify_cdn_url_distinguishes_local_tls_and_custom() {
        assert_eq!(
            classify_cdn_url("idolfestive"),
            (false, TrustedCdnId::Custom)
        );
        assert_eq!(classify_cdn_url(""), (false, TrustedCdnId::Custom));
        assert_eq!(
            classify_cdn_url("idolfestive_tls"),
            (true, TrustedCdnId::LocalTls)
        );
        assert_eq!(
            classify_cdn_url("https://mirror.example.org/sifas/static/"),
            (true, TrustedCdnId::Custom)
        );
    }

    #[test]
    fn classify_failsafe_cdn_url_uses_custom_mode() {
        assert_eq!(classify_failsafe_cdn_url(""), FailsafeCdnId::Custom);
        assert_eq!(
            classify_failsafe_cdn_url("https://mirror.example.org/static/"),
            FailsafeCdnId::Custom
        );
    }
}
