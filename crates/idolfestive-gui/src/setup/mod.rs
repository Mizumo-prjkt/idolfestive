pub mod android_legal;

use crate::pill::Pill;
use crate::app_state::{LoadStatus, RuntimeSnapshot};
use chrono::Utc;
use idolfestive_clientdb::{
    ApkBaseKind, ApkInspectionReport, ApkPatchReport, ApkPatchRequest, HostSigningTools,
    build_bridge_config_json, detect_billing_overlay_dex, detect_rust_bridge_artifacts,
    detect_rust_main_shim, discover_workspace_apks, inspect_apk_with_workspace, patch_apk,
};
use idolfestive_core::{
    DEFAULT_CDN_URL, DataSourceMode, ExplicitPathsConfig, RegionInitMode, RsaKeys, RuntimeConfig,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, Theme, ThemeMode,
    WindowExt as _,
    alert::Alert,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    form::Field,
    h_flex,
    input::{Input, InputState},
    notification::Notification,
    radio::RadioGroup,
    scroll::ScrollableElement as _,
    spinner::Spinner,
    switch::Switch,

    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, ElementId, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, ParentElement as _, PathPromptOptions, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Task, Window, div, px, rgb,
};
use std::net::{SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(usize)]
pub enum SetupStep {
    Welcome = 0,
    Agreement = 1,
    AndroidLegal = 2,
    FilesAndDirs = 3,
    Network = 4,
    Telemetry = 5,
    PatchApk = 6,
    TweakApk = 7,
    Skin = 8,
}

impl SetupStep {
    pub const ALL: [SetupStep; 9] = [
        SetupStep::Welcome,
        SetupStep::Agreement,
        SetupStep::AndroidLegal,
        SetupStep::FilesAndDirs,
        SetupStep::Network,
        SetupStep::Telemetry,
        SetupStep::PatchApk,
        SetupStep::TweakApk,
        SetupStep::Skin,
    ];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn number(self) -> usize {
        self.index() + 1
    }

    pub fn from_index(ix: usize) -> Self {
        Self::ALL.get(ix).copied().unwrap_or(Self::Welcome)
    }

    pub fn next(self) -> Option<Self> {
        Self::ALL.get(self.index() + 1).copied()
    }

    pub fn prev(self) -> Option<Self> {
        if self.index() == 0 {
            None
        } else {
            Self::ALL.get(self.index() - 1).copied()
        }
    }

    pub fn next_with_apk_skip(self, skip_tweak_apk: bool) -> Option<Self> {
        match self {
            Self::PatchApk if skip_tweak_apk => Some(Self::Skin),
            _ => self.next(),
        }
    }

    pub fn prev_with_apk_skip(self, skip_tweak_apk: bool) -> Option<Self> {
        match self {
            Self::Skin if skip_tweak_apk => Some(Self::PatchApk),
            _ => self.prev(),
        }
    }

    pub fn is_optional(self) -> bool {
        matches!(self, Self::PatchApk | Self::TweakApk)
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Welcome => "Welcome",
            Self::Agreement => "Agreement",
            Self::AndroidLegal => "Android Legal",
            Self::FilesAndDirs => "Files & Folders",
            Self::Network => "Network",
            Self::Telemetry => "Local Telemetry",
            Self::PatchApk => "Patch APK",
            Self::TweakApk => "Tweak APK",
            Self::Skin => "Skin",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Welcome => "Welcome to IdolFestive",
            Self::Agreement => "Non-monetization agreement",
            Self::AndroidLegal => "Android SDK legal terms",
            Self::FilesAndDirs => "Files and directories",
            Self::Network => "Network configuration",
            Self::Telemetry => "Local telemetry",
            Self::PatchApk => "Source APK (APKPure)",
            Self::TweakApk => "Tweak and patch APK",
            Self::Skin => "Choose your skin",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::Welcome => "A short step-by-step setup to prepare your private server and desktop control panel.",
            Self::Agreement => "Confirm how this self-hosted utility may be used before continuing.",
            Self::AndroidLegal => "Review the Android SDK terms that apply when modifying and signing APKs.",
            Self::FilesAndDirs => "Review where configuration, databases, GL/JP game files, and encrypted assets live.",
            Self::Network => "Set your server bind address, asset delivery mode, and server timezone.",
            Self::Telemetry => "Decide whether redirected crash and Unity error reports are kept locally on disk.",
            Self::PatchApk => "Select your own Love Live! School Idol Festival ALL STARS base APK from APKPure.",
            Self::TweakApk => "Pick the client tweaks you want applied and optionally build your patched APK now.",
            Self::Skin => "Pick light or dark mode and finish setup. You can change any setting later.",
        }
    }
}

#[derive(Debug, Clone)]
pub enum SetupEvent {
    Completed {
        config: RuntimeConfig,
        preferred_mode: DataSourceMode,
    },
    Skipped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PathPickerTarget {
    DbDir,
    StaticDir,
    GlDbDir,
    JpDbDir,
    InitJsonsDir,
    KeysDir,
    LocalCdnFile,
    LocalCdnDir,
}

pub struct SetupWizardPanel {
    workspace_root: PathBuf,
    config_json_path: PathBuf,
    public_key_pem: Option<PathBuf>,
    config_base: RuntimeConfig,
    initialized_from_snapshot: bool,
    first_time_mode: bool,

    step: SetupStep,
    highest_reached: usize,
    apk_patch_skipped: bool,

    // Step 2 & 3
    non_monetization_agreed: bool,
    android_terms_agreed: bool,

    // Step 4: Files & directories
    db_dir_input: Entity<InputState>,
    static_dir_input: Entity<InputState>,
    gl_db_dir_input: Entity<InputState>,
    jp_db_dir_input: Entity<InputState>,
    init_jsons_dir_input: Entity<InputState>,
    keys_dir_input: Entity<InputState>,
    local_cdn_path_input: Entity<InputState>,
    region_init_mode: RegionInitMode,
    data_source_mode: DataSourceMode,
    show_advanced_paths: bool,

    // Step 5: Network
    server_address_input: Entity<InputState>,
    detected_lan_ip: Option<String>,
    use_local_cdn: bool,
    cdn_fallback_enabled: bool,
    timezone_input: Entity<InputState>,

    // Step 6: Local telemetry
    allow_local_telemetry: bool,
    crash_retention_input: Entity<InputState>,

    // Step 7 & 8: Patch & Tweak APK
    tools: HostSigningTools,
    discovered_apks: Vec<PathBuf>,
    source_apk_path: Option<PathBuf>,
    inspected_path: Option<PathBuf>,
    inspection: Option<ApkInspectionReport>,
    apk_server_url_input: Entity<InputState>,
    apk_url_customized: bool,
    apk_redirect_telemetry: bool,
    apk_replace_rsa_key: bool,
    apk_inject_rust_bridge: bool,
    apk_inject_billing_overlay: bool,
    bridge_lib_so: Option<PathBuf>,
    unpack_lib_so: Option<PathBuf>,
    main_shim_so: Option<PathBuf>,
    billing_overlay_dex: Option<PathBuf>,
    output_apk_path: PathBuf,
    output_customized: bool,
    last_patch_report: Option<ApkPatchReport>,
    apk_busy: bool,
    apk_busy_label: &'static str,
    apk_error: Option<String>,

    // Step 9: Skin
    selected_dark: bool,
    saving: bool,
    validation_error: Option<String>,

    picker_task: Option<Task<()>>,
    worker_task: Option<Task<()>>,
    keygen_busy: bool,
    keygen_task: Option<Task<()>>,
}

impl EventEmitter<SetupEvent> for SetupWizardPanel {}

impl SetupWizardPanel {
    pub fn new(
        workspace_root: PathBuf,
        initial_mode: DataSourceMode,
        initial_region: RegionInitMode,
        first_time_mode: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let config_json_path = workspace_root.join("config.json");
        let existing_cfg = RuntimeConfig::load_existing(&config_json_path).unwrap_or_default();
        let detected_lan_ip = detect_local_lan_ip();

        let default_url = suggest_client_server_url(
            &existing_cfg.server_address,
            detected_lan_ip.as_deref(),
        );
        let (bridge_lib_so, unpack_lib_so) = detect_rust_bridge_artifacts(&workspace_root);
        let main_shim_so = detect_rust_main_shim(&workspace_root);
        let billing_overlay_dex = detect_billing_overlay_dex(&workspace_root);
        let bridge_ready =
            bridge_lib_so.is_some() && (unpack_lib_so.is_some() || main_shim_so.is_some());
        let billing_ready = bridge_ready && billing_overlay_dex.is_some();
        let discovered_apks = discover_workspace_apks(&workspace_root);
        let output_apk_path = workspace_root.join("backup/LLAS_patched.apk");

        let selected_dark = match existing_cfg.normalized_gui_theme() {
            Some("dark") => true,
            Some("light") => false,
            _ => cx.theme().mode.is_dark(),
        };

        let effective_mode = existing_cfg.preferred_data_mode.unwrap_or(initial_mode);
        let effective_region = if existing_cfg.setup_completed {
            existing_cfg.region_init_mode
        } else {
            initial_region
        };

        let db_dir_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Default: workspace root (userdata.db, serverdata.db, backup/)")
                .default_value(existing_cfg.paths.db_dir.clone())
        });
        let static_dir_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Default: <workspace>/static")
                .default_value(existing_cfg.paths.static_dir.clone())
        });
        let gl_db_dir_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Default: <workspace>/assets/db/gl")
                .default_value(existing_cfg.paths.gl_db_dir.clone())
        });
        let jp_db_dir_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Optional: <workspace>/assets/db/jp")
                .default_value(existing_cfg.paths.jp_db_dir.clone())
        });
        let init_jsons_dir_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Default: <workspace>/server init jsons")
                .default_value(existing_cfg.paths.server_init_jsons_dir.clone())
        });
        let keys_dir_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Default: <workspace> (privatekey.pem, publickey.pem)")
                .default_value(existing_cfg.paths.keys_dir.clone())
        });
        let local_cdn_path_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Optional: path to encrypted assets .tar or meta*/ folder")
                .default_value(existing_cfg.local_cdn_path.clone())
        });
        let server_address_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("0.0.0.0:8080")
                .default_value(existing_cfg.server_address.clone())
        });
        let timezone_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Asia/Tokyo")
                .default_value(existing_cfg.timezone.clone())
        });
        let crash_retention_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("14")
                .default_value(existing_cfg.crash_retention_days.clamp(1, 365).to_string())
        });
        let apk_server_url_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("http://192.168.1.50:8080")
                .default_value(default_url)
        });

        let use_local_cdn = existing_cfg.is_local_cdn();
        let allow_local_telemetry = existing_cfg.is_crash_collection_enabled();
        let non_monetization_agreed = existing_cfg.setup_non_monetization_agreed;
        let android_terms_agreed = existing_cfg.setup_android_terms_agreed;
        let cdn_fallback_enabled = existing_cfg.cdn_fallback_enabled;

        Self {
            workspace_root,
            config_json_path,
            public_key_pem: None,
            config_base: existing_cfg,
            initialized_from_snapshot: false,
            first_time_mode,
            step: SetupStep::Welcome,
            highest_reached: 0,
            apk_patch_skipped: false,
            non_monetization_agreed,
            android_terms_agreed,
            db_dir_input,
            static_dir_input,
            gl_db_dir_input,
            jp_db_dir_input,
            init_jsons_dir_input,
            keys_dir_input,
            local_cdn_path_input,
            region_init_mode: effective_region,
            data_source_mode: effective_mode,
            show_advanced_paths: false,
            server_address_input,
            detected_lan_ip,
            use_local_cdn,
            cdn_fallback_enabled,
            timezone_input,
            allow_local_telemetry,
            crash_retention_input,
            tools: HostSigningTools::detect(),
            discovered_apks,
            source_apk_path: None,
            inspected_path: None,
            inspection: None,
            apk_server_url_input,
            apk_url_customized: false,
            apk_redirect_telemetry: true,
            apk_replace_rsa_key: true,
            apk_inject_rust_bridge: bridge_ready,
            apk_inject_billing_overlay: billing_ready,
            bridge_lib_so,
            unpack_lib_so,
            main_shim_so,
            billing_overlay_dex,
            output_apk_path,
            output_customized: false,
            last_patch_report: None,
            apk_busy: false,
            apk_busy_label: "",
            apk_error: None,
            selected_dark,
            saving: false,
            validation_error: None,
            picker_task: None,
            worker_task: None,
            keygen_busy: false,
            keygen_task: None,
        }
    }

    pub fn set_first_time_mode(&mut self, first_time_mode: bool, cx: &mut Context<Self>) {
        self.first_time_mode = first_time_mode;
        cx.notify();
    }

    pub fn reset_to_start(&mut self, cx: &mut Context<Self>) {
        self.step = SetupStep::Welcome;
        self.validation_error = None;
        self.tools = HostSigningTools::detect();
        self.discovered_apks = discover_workspace_apks(&self.workspace_root);
        self.selected_dark = cx.theme().mode.is_dark();
        cx.notify();
    }

    pub fn set_status(
        &mut self,
        status: &LoadStatus,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let LoadStatus::Loaded(snap) = status {
            let snap: &RuntimeSnapshot = snap.as_ref();
            self.workspace_root = snap.paths.workspace_root.clone();
            self.config_json_path = snap.paths.config_json.clone();
            self.public_key_pem = Some(snap.paths.public_key_pem.canonical_path.clone());
            self.config_base = snap.config.clone();

            let (bridge_so, unpack_so) = detect_rust_bridge_artifacts(&self.workspace_root);
            self.bridge_lib_so = bridge_so;
            self.unpack_lib_so = unpack_so;
            self.main_shim_so = detect_rust_main_shim(&self.workspace_root);
            self.billing_overlay_dex = detect_billing_overlay_dex(&self.workspace_root);
            self.discovered_apks = discover_workspace_apks(&self.workspace_root);

            if !self.initialized_from_snapshot {
                self.initialized_from_snapshot = true;
                self.sync_inputs_from_config(&snap.config, snap.paths.requested_mode, window, cx);
            }
            cx.notify();
        }
    }

    fn sync_inputs_from_config(
        &mut self,
        cfg: &RuntimeConfig,
        active_mode: DataSourceMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.non_monetization_agreed = cfg.setup_non_monetization_agreed;
        self.android_terms_agreed = cfg.setup_android_terms_agreed;
        self.region_init_mode = cfg.region_init_mode;
        self.data_source_mode = cfg.preferred_data_mode.unwrap_or(active_mode);
        self.use_local_cdn = cfg.is_local_cdn();
        self.cdn_fallback_enabled = cfg.cdn_fallback_enabled;
        self.allow_local_telemetry = cfg.is_crash_collection_enabled();

        if let Some(theme_str) = cfg.normalized_gui_theme() {
            self.selected_dark = theme_str == "dark";
        } else {
            self.selected_dark = cx.theme().mode.is_dark();
        }

        let db_dir = cfg.paths.db_dir.clone();
        let static_dir = cfg.paths.static_dir.clone();
        let gl_dir = cfg.paths.gl_db_dir.clone();
        let jp_dir = cfg.paths.jp_db_dir.clone();
        let init_dir = cfg.paths.server_init_jsons_dir.clone();
        let keys_dir = cfg.paths.keys_dir.clone();
        let local_cdn = cfg.local_cdn_path.clone();
        let server_addr = cfg.server_address.clone();
        let tz = cfg.timezone.clone();
        let retention = cfg.crash_retention_days.clamp(1, 365).to_string();
        let suggested_url =
            suggest_client_server_url(&server_addr, self.detected_lan_ip.as_deref());

        self.db_dir_input
            .update(cx, |s, cx| s.set_value(db_dir, window, cx));
        self.static_dir_input
            .update(cx, |s, cx| s.set_value(static_dir, window, cx));
        self.gl_db_dir_input
            .update(cx, |s, cx| s.set_value(gl_dir, window, cx));
        self.jp_db_dir_input
            .update(cx, |s, cx| s.set_value(jp_dir, window, cx));
        self.init_jsons_dir_input
            .update(cx, |s, cx| s.set_value(init_dir, window, cx));
        self.keys_dir_input
            .update(cx, |s, cx| s.set_value(keys_dir, window, cx));
        self.local_cdn_path_input
            .update(cx, |s, cx| s.set_value(local_cdn, window, cx));
        self.server_address_input
            .update(cx, |s, cx| s.set_value(server_addr, window, cx));
        self.timezone_input
            .update(cx, |s, cx| s.set_value(tz, window, cx));
        self.crash_retention_input
            .update(cx, |s, cx| s.set_value(retention, window, cx));
        if !self.apk_url_customized {
            self.apk_server_url_input
                .update(cx, |s, cx| s.set_value(suggested_url, window, cx));
        }
    }

    fn can_jump_to_step(&self, target: SetupStep) -> bool {
        if target == SetupStep::TweakApk
            && (self.apk_patch_skipped || self.source_apk_path.is_none())
        {
            return false;
        }
        if target.index() <= self.step.index() {
            return true;
        }
        if target.index() > self.highest_reached {
            return false;
        }
        if target.index() > SetupStep::Agreement.index() && !self.non_monetization_agreed {
            return false;
        }
        if target.index() > SetupStep::AndroidLegal.index() && !self.android_terms_agreed {
            return false;
        }
        true
    }

    fn can_advance_current_step(&self) -> bool {
        match self.step {
            SetupStep::Agreement => self.non_monetization_agreed,
            SetupStep::AndroidLegal => self.android_terms_agreed,
            _ => !self.apk_busy && !self.saving,
        }
    }

    fn validate_current_step(&self, cx: &Context<Self>) -> Result<(), String> {
        match self.step {
            SetupStep::Agreement => {
                if !self.non_monetization_agreed {
                    return Err(
                        "Please confirm the non-monetization agreement before continuing."
                            .to_string(),
                    );
                }
            }
            SetupStep::AndroidLegal => {
                if !self.android_terms_agreed {
                    return Err(
                        "Please acknowledge the Android SDK legal terms before continuing."
                            .to_string(),
                    );
                }
            }
            SetupStep::Network => {
                let addr = self.server_address_input.read(cx).value().trim().to_string();
                if addr.parse::<SocketAddr>().is_err() {
                    return Err(format!(
                        "Enter a valid host:port bind address such as 0.0.0.0:8080 (got '{}').",
                        addr
                    ));
                }
                let tz = self.timezone_input.read(cx).value().trim().to_string();
                if tz.is_empty() || tz.contains(char::is_whitespace) {
                    return Err(
                        "Enter a valid IANA timezone such as Asia/Tokyo or UTC.".to_string()
                    );
                }
            }
            SetupStep::Telemetry => {
                if self.allow_local_telemetry {
                    let raw = self.crash_retention_input.read(cx).value().trim().to_string();
                    let parsed = raw.parse::<i32>().ok().filter(|v| (1..=365).contains(v));
                    if parsed.is_none() {
                        return Err("Retention days must be a number between 1 and 365.".to_string());
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn go_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.validation_error = None;
        if let Err(msg) = self.validate_current_step(cx) {
            self.validation_error = Some(msg);
            cx.notify();
            return;
        }

        // If the user continues past Patch APK without selecting an APK, treat Patch APK as skipped
        // and skip Tweak APK as well.
        if self.step == SetupStep::PatchApk && self.source_apk_path.is_none() {
            self.apk_patch_skipped = true;
        } else if self.step == SetupStep::PatchApk && self.source_apk_path.is_some() {
            self.apk_patch_skipped = false;
        }

        if let Some(next) = self.step.next_with_apk_skip(self.apk_patch_skipped) {
            // Sync suggested client URL from Step 5 into Step 8 before showing Tweak APK.
            if next == SetupStep::TweakApk && !self.apk_url_customized {
                let bind = self.server_address_input.read(cx).value().trim().to_string();
                let suggested =
                    suggest_client_server_url(&bind, self.detected_lan_ip.as_deref());
                self.apk_server_url_input
                    .update(cx, |s, cx| s.set_value(suggested, window, cx));
            }
            self.step = next;
            self.highest_reached = self.highest_reached.max(next.index());
            cx.notify();
        } else {
            self.finish_setup(window, cx);
        }
    }

    fn go_prev(&mut self, cx: &mut Context<Self>) {
        self.validation_error = None;
        if let Some(prev) = self.step.prev_with_apk_skip(self.apk_patch_skipped) {
            self.step = prev;
            cx.notify();
        }
    }

    fn skip_optional_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.step.is_optional() {
            return;
        }
        self.validation_error = None;
        if self.step == SetupStep::PatchApk {
            // Skipping Patch APK also skips Tweak APK and lands directly on Skin.
            self.apk_patch_skipped = true;
            self.step = SetupStep::Skin;
            self.highest_reached = self.highest_reached.max(SetupStep::Skin.index());
            cx.notify();
            return;
        }
        if let Some(next) = self.step.next() {
            if next == SetupStep::TweakApk && !self.apk_url_customized {
                let bind = self.server_address_input.read(cx).value().trim().to_string();
                let suggested =
                    suggest_client_server_url(&bind, self.detected_lan_ip.as_deref());
                self.apk_server_url_input
                    .update(cx, |s, cx| s.set_value(suggested, window, cx));
            }
            self.step = next;
            self.highest_reached = self.highest_reached.max(next.index());
            cx.notify();
        }
    }

    fn select_theme(&mut self, dark: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_dark = dark;
        let mode = if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        };
        Theme::change(mode, Some(window), cx);
        cx.notify();
    }

    fn finish_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.non_monetization_agreed || !self.android_terms_agreed {
            self.validation_error = Some(
                "Both legal agreements (Steps 2 and 3) must be accepted before finishing setup."
                    .to_string(),
            );
            cx.notify();
            return;
        }

        self.saving = true;
        self.validation_error = None;

        let mut cfg = self.config_base.clone();
        let now_iso = Utc::now().to_rfc3339();

        cfg.setup_completed = true;
        cfg.setup_non_monetization_agreed = true;
        if cfg.setup_non_monetization_agreed_at.trim().is_empty() {
            cfg.setup_non_monetization_agreed_at = now_iso.clone();
        }
        cfg.setup_android_terms_agreed = true;
        if cfg.setup_android_terms_agreed_at.trim().is_empty() {
            cfg.setup_android_terms_agreed_at = now_iso;
        }

        cfg.paths = ExplicitPathsConfig {
            db_dir: self.db_dir_input.read(cx).value().trim().to_string(),
            static_dir: self.static_dir_input.read(cx).value().trim().to_string(),
            gl_db_dir: self.gl_db_dir_input.read(cx).value().trim().to_string(),
            jp_db_dir: self.jp_db_dir_input.read(cx).value().trim().to_string(),
            server_init_jsons_dir: self.init_jsons_dir_input.read(cx).value().trim().to_string(),
            keys_dir: self.keys_dir_input.read(cx).value().trim().to_string(),
        };
        cfg.local_cdn_path = self.local_cdn_path_input.read(cx).value().trim().to_string();
        cfg.region_init_mode = self.region_init_mode;
        cfg.preferred_data_mode = Some(self.data_source_mode);

        let bind_addr = self.server_address_input.read(cx).value().trim().to_string();
        if !bind_addr.is_empty() {
            cfg.server_address = bind_addr;
        }
        if self.use_local_cdn {
            cfg.cdn_server = "idolfestive".to_string();
            cfg.cdn_partial_file_capability = "mapped_file".to_string();
            cfg.cdn_fallback_enabled = self.cdn_fallback_enabled;
        } else {
            if cfg.is_local_cdn() {
                cfg.cdn_server = DEFAULT_CDN_URL.to_string();
                cfg.cdn_partial_file_capability = "nothing".to_string();
            }
            cfg.cdn_fallback_enabled = false;
        }

        let tz = self.timezone_input.read(cx).value().trim().to_string();
        if !tz.is_empty() {
            cfg.timezone = tz;
        }

        cfg.telemetry_mode = if self.allow_local_telemetry {
            "collect".to_string()
        } else {
            "sink".to_string()
        };
        if let Ok(days) = self.crash_retention_input.read(cx).value().trim().parse::<i32>() {
            cfg.crash_retention_days = days.clamp(1, 365);
        }

        cfg.gui_theme = if self.selected_dark {
            "dark".to_string()
        } else {
            "light".to_string()
        };

        let save_target = self.workspace_root.join("config.json");
        match cfg.save(&save_target) {
            Ok(()) => {
                self.config_base = cfg.clone();
                self.saving = false;
                window.push_notification(
                    Notification::success(format!(
                        "Saved configuration to {}",
                        save_target.display()
                    ))
                    .title("Setup complete"),
                    cx,
                );
                cx.emit(SetupEvent::Completed {
                    config: cfg,
                    preferred_mode: self.data_source_mode,
                });
            }
            Err(err) => {
                self.saving = false;
                self.validation_error = Some(format!("Failed to save config.json: {}", err));
                window.push_notification(
                    Notification::error(err.to_string()).title("Could not save setup"),
                    cx,
                );
            }
        }
        cx.notify();
    }

    fn browse_path(
        &mut self,
        target: PathPickerTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pick_dir = target != PathPickerTarget::LocalCdnFile;
        let prompt_title = match target {
            PathPickerTarget::DbDir => "Select runtime database folder",
            PathPickerTarget::StaticDir => "Select static folder",
            PathPickerTarget::GlDbDir => "Select GL (Global) masterdata folder",
            PathPickerTarget::JpDbDir => "Select JP masterdata folder",
            PathPickerTarget::InitJsonsDir => "Select server init jsons folder",
            PathPickerTarget::KeysDir => "Select RSA keys folder",
            PathPickerTarget::LocalCdnFile => "Select encrypted assets archive (.tar)",
            PathPickerTarget::LocalCdnDir => "Select encrypted assets folder",
        };
        let initial_dir = self.workspace_root.clone();
        let prompt_rx = cx.prompt_for_paths(PathPromptOptions {
            files: !pick_dir,
            directories: pick_dir,
            multiple: false,
            prompt: Some(prompt_title.into()),
        });

        self.picker_task = Some(cx.spawn_in(window, async move |this, cx| {
            let picked = match prompt_rx.await {
                Ok(Ok(Some(mut paths))) => Ok(paths.pop()),
                Ok(Ok(None)) => Ok(None),
                Ok(Err(_)) | Err(_) => {
                    cx.background_spawn(async move {
                        fallback_pick_path(&initial_dir, pick_dir, prompt_title)
                    })
                    .await
                }
            };
            let _ = this.update_in(cx, |this, window, cx| {
                match picked {
                    Ok(Some(path)) => {
                        let text = path.to_string_lossy().into_owned();
                        let input = match target {
                            PathPickerTarget::DbDir => &this.db_dir_input,
                            PathPickerTarget::StaticDir => &this.static_dir_input,
                            PathPickerTarget::GlDbDir => &this.gl_db_dir_input,
                            PathPickerTarget::JpDbDir => &this.jp_db_dir_input,
                            PathPickerTarget::InitJsonsDir => &this.init_jsons_dir_input,
                            PathPickerTarget::KeysDir => &this.keys_dir_input,
                            PathPickerTarget::LocalCdnFile | PathPickerTarget::LocalCdnDir => {
                                &this.local_cdn_path_input
                            }
                        };
                        input.update(cx, |s, cx| s.set_value(text, window, cx));
                    }
                    Ok(None) => {}
                    Err(err) => {
                        window.push_notification(
                            Notification::warning(err.to_string())
                                .title("File picker unavailable"),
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
        let raw_dir = self.keys_dir_input.read(cx).value().trim().to_string();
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
                            " Previous keys were backed up."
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

    fn browse_source_apk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let initial_dir = self
            .source_apk_path
            .as_ref()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.workspace_root.clone());
        let prompt_rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select SIFAS APK from APKPure".into()),
        });

        self.picker_task = Some(cx.spawn_in(window, async move |this, cx| {
            let picked = match prompt_rx.await {
                Ok(Ok(Some(mut paths))) => Ok(paths.pop()),
                Ok(Ok(None)) => Ok(None),
                Ok(Err(_)) | Err(_) => {
                    cx.background_spawn(async move { fallback_pick_open_apk(&initial_dir) }).await
                }
            };
            let _ = this.update_in(cx, |this, window, cx| {
                match picked {
                    Ok(Some(path)) => {
                        if !has_apk_extension(&path) {
                            window.push_notification(
                                Notification::warning("Please choose an Android .apk file.")
                                    .title("Unsupported file"),
                                cx,
                            );
                            return;
                        }
                        this.select_and_inspect_apk(path, window, cx);
                    }
                    Ok(None) => {}
                    Err(err) => {
                        window.push_notification(
                            Notification::warning(err.to_string())
                                .title("File picker unavailable"),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    fn browse_output_apk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let out_dir = self
            .output_apk_path
            .parent()
            .filter(|p| p.exists())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.workspace_root.clone());
        let suggested = self
            .output_apk_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("LLAS_patched.apk")
            .to_string();

        let prompt_rx = cx.prompt_for_new_path(&out_dir, Some(&suggested));
        let fb_dir = out_dir.clone();
        let fb_name = suggested.clone();

        self.picker_task = Some(cx.spawn_in(window, async move |this, cx| {
            let picked = match prompt_rx.await {
                Ok(Ok(Some(path))) => Ok(Some(path)),
                Ok(Ok(None)) => Ok(None),
                Ok(Err(_)) | Err(_) => {
                    cx.background_spawn(async move { fallback_pick_save_apk(&fb_dir, &fb_name) })
                        .await
                }
            };
            let _ = this.update_in(cx, |this, window, cx| {
                match picked {
                    Ok(Some(raw)) => {
                        let chosen = ensure_apk_extension(raw);
                        if this.source_apk_path.as_ref() == Some(&chosen) {
                            window.push_notification(
                                Notification::warning(
                                    "Choose a different filename so the source APK is not overwritten.",
                                )
                                .title("Output path conflict"),
                                cx,
                            );
                            return;
                        }
                        this.output_apk_path = chosen;
                        this.output_customized = true;
                    }
                    Ok(None) => {}
                    Err(err) => {
                        window.push_notification(
                            Notification::warning(err.to_string())
                                .title("Save dialog unavailable"),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    fn select_and_inspect_apk(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.output_customized {
            self.output_apk_path = suggest_output_apk_path(&self.workspace_root, &path);
        }
        self.source_apk_path = Some(path.clone());
        self.apk_patch_skipped = false;
        self.last_patch_report = None;
        self.apk_error = None;
        self.inspect_apk(path, window, cx);
    }

    fn inspect_apk(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.apk_busy = true;
        self.apk_busy_label = "Inspecting APK...";
        self.apk_error = None;
        let ws = self.workspace_root.clone();
        let pub_pem = self.public_key_pem.clone();
        cx.notify();

        self.worker_task = Some(cx.spawn_in(window, async move |this, cx| {
            let inspect_path = path.clone();
            let res = cx
                .background_spawn(async move {
                    inspect_apk_with_workspace(&inspect_path, pub_pem.as_deref(), Some(&ws))
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.apk_busy = false;
                this.apk_busy_label = "";
                match res {
                    Ok(report) => {
                        this.inspected_path = Some(path);
                        this.inspection = Some(report);
                    }
                    Err(err) => {
                        this.apk_error = Some(err.to_string());
                        window.push_notification(
                            Notification::error(err.to_string()).title("APK inspection failed"),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    fn run_apk_patch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(source_apk) = self.source_apk_path.clone() else {
            window.push_notification(
                Notification::warning("Select a source APK in Step 7 first.")
                    .title("No source APK"),
                cx,
            );
            return;
        };
        let new_server_url = self.apk_server_url_input.read(cx).value().trim().to_string();
        if new_server_url.is_empty() {
            self.apk_error =
                Some("Enter at least one server URL (e.g. http://192.168.1.50:8080).".to_string());
            cx.notify();
            return;
        }
        if self.output_apk_path == source_apk {
            self.apk_error =
                Some("Output APK path must be different from the source APK.".to_string());
            cx.notify();
            return;
        }

        let (bridge_so, unpack_so) = detect_rust_bridge_artifacts(&self.workspace_root);
        self.bridge_lib_so = bridge_so;
        self.unpack_lib_so = unpack_so;
        self.main_shim_so = detect_rust_main_shim(&self.workspace_root);
        self.billing_overlay_dex = detect_billing_overlay_dex(&self.workspace_root);

        let bridge_available = self.bridge_lib_so.is_some()
            && (self.unpack_lib_so.is_some() || self.main_shim_so.is_some());
        let inject_bridge = self.apk_inject_rust_bridge && bridge_available;
        let inject_billing = inject_bridge
            && self.apk_inject_billing_overlay
            && self.billing_overlay_dex.is_some();

        let req = ApkPatchRequest {
            source_apk,
            output_apk: self.output_apk_path.clone(),
            workspace_root: self.workspace_root.clone(),
            new_server_url: new_server_url.clone(),
            server_public_key_pem: self.public_key_pem.clone(),
            replace_rsa_key: self.apk_replace_rsa_key,
            strip_embedded_server_zip: true,
            strip_stock_incompatible_libs: true,
            apply_stock_delta: true,
            redirect_telemetry_to_server: self.apk_redirect_telemetry,
            inject_rust_bridge: inject_bridge,
            bridge_lib_so: self.bridge_lib_so.clone(),
            unpack_lib_so: self.unpack_lib_so.clone(),
            main_shim_so: self.main_shim_so.clone(),
            bridge_config_json: if inject_bridge {
                Some(build_bridge_config_json(&new_server_url))
            } else {
                None
            },
            inject_billing_overlay: inject_billing,
            billing_overlay_dex: self.billing_overlay_dex.clone(),
        };

        self.apk_busy = true;
        self.apk_busy_label = "Patching and signing APK...";
        self.apk_error = None;
        cx.notify();

        self.worker_task = Some(cx.spawn_in(window, async move |this, cx| {
            let res = cx.background_spawn(async move { patch_apk(&req) }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.apk_busy = false;
                this.apk_busy_label = "";
                match res {
                    Ok(report) => {
                        window.push_notification(
                            Notification::success(format!(
                                "Saved {} ({:.1} MiB) in {:.1}s.",
                                report
                                    .output_apk
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .unwrap_or("patched.apk"),
                                report.output_size_bytes as f64 / (1024.0 * 1024.0),
                                report.elapsed_ms / 1000.0,
                            ))
                            .title("Patched APK ready"),
                            cx,
                        );
                        this.last_patch_report = Some(report);
                    }
                    Err(err) => {
                        this.apk_error = Some(err.to_string());
                        window.push_notification(
                            Notification::error(err.to_string()).title("APK patching failed"),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    fn render_step_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let muted_fg = cx.theme().muted_foreground;
        let fg = cx.theme().foreground;
        let secondary_bg = cx.theme().secondary;
        let radius = cx.theme().radius;
        let success_fg = cx.theme().success;

        let mut rail = v_flex()
            .w(px(224.))
            .flex_shrink_0()
            .border_r_1()
            .border_color(border)
            .p_4()
            .gap_1()
            .child(
                div()
                    .px_2()
                    .pb_2()
                    .text_xs()
                    .font_semibold()
                    .text_color(muted_fg)
                    .child("SETUP STEPS"),
            );

        for s in SetupStep::ALL {
            let active = s == self.step;
            let skipped = s == SetupStep::TweakApk && self.apk_patch_skipped;
            let completed = s.index() < self.step.index() && !skipped;
            let clickable = self.can_jump_to_step(s);

            let badge = if skipped {
                div()
                    .w(px(20.))
                    .h(px(20.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(muted_fg)
                    .child("-")
            } else if completed {
                div()
                    .w(px(20.))
                    .h(px(20.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Icon::new(IconName::Check).size_3p5().text_color(success_fg))
            } else {
                div()
                    .w(px(20.))
                    .h(px(20.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .font_medium()
                    .text_color(if active { fg } else { muted_fg })
                    .child(format!("{}", s.number()))
            };

            let label_text: SharedString = if skipped {
                SharedString::from(format!("{} (skipped)", s.short_label()))
            } else {
                SharedString::from(s.short_label())
            };

            let item_id = SharedString::from(format!("setup-rail-step-{}", s.number()));
            let row = h_flex()
                .id(ElementId::Name(item_id))
                .w_full()
                .min_w_0()
                .items_center()
                .gap_2()
                .px_2p5()
                .py_2()
                .rounded(radius)
                .when(active, |el| el.bg(secondary_bg))
                .when(clickable && !active, |el| {
                    el.cursor_pointer().hover(|h| h.bg(secondary_bg))
                })
                .when(clickable, |el| {
                    el.on_click(cx.listener(move |this, _, _, cx| {
                        this.validation_error = None;
                        this.step = s;
                        cx.notify();
                    }))
                })
                .child(badge)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .truncate()
                        .when(active, |d| d.font_semibold().text_color(fg))
                        .when(!active && completed, |d| d.text_color(fg))
                        .when(!active && !completed, |d| d.text_color(muted_fg))
                        .child(label_text),
                );

            rail = rail.child(row);
        }

        rail
    }

    fn render_step_body(&self, cx: &mut Context<Self>) -> AnyElement {
        match self.step {
            SetupStep::Welcome => self.render_step_welcome(cx),
            SetupStep::Agreement => self.render_step_agreement(cx),
            SetupStep::AndroidLegal => self.render_step_android_legal(cx),
            SetupStep::FilesAndDirs => self.render_step_files(cx),
            SetupStep::Network => self.render_step_network(cx),
            SetupStep::Telemetry => self.render_step_telemetry(cx),
            SetupStep::PatchApk => self.render_step_patch_apk(cx),
            SetupStep::TweakApk => self.render_step_tweak_apk(cx),
            SetupStep::Skin => self.render_step_skin(cx),
        }
    }

    fn render_step_welcome(&self, cx: &mut Context<Self>) -> AnyElement {
        let border = cx.theme().border;
        let card = cx.theme().group_box;
        let muted = cx.theme().muted_foreground;
        let fg = cx.theme().foreground;
        let mono = cx.theme().mono_font_family.clone();
        let radius = cx.theme().radius_lg;

        let checklist = [
            (
                IconName::ShieldCheck,
                "Review terms",
                "Confirm non-monetization and Android SDK responsibilities.",
            ),
            (
                IconName::Folder,
                "Set folders and network",
                "Choose where databases, GL/JP game files, assets, and server ports live.",
            ),
            (
                IconName::Smartphone,
                "Prepare your APK and skin",
                "Optionally inspect and tweak your APKPure APK, then pick light or dark mode.",
            ),
        ];

        let mut list = v_flex().gap_3();
        for (icon, heading, desc) in checklist {
            list = list.child(
                h_flex()
                    .min_w_0()
                    .items_start()
                    .gap_3()
                    .p_3p5()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .bg(card)
                    .child(
                        div()
                            .pt_0p5()
                            .flex_shrink_0()
                            .child(Icon::new(icon).size_4().text_color(fg)),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(div().text_sm().font_medium().text_color(fg).child(heading))
                            .child(div().text_xs().text_color(muted).child(desc)),
                    ),
            );
        }

        v_flex()
            .min_w_0()
            .gap_5()
            .child(list)
            .child(
                v_flex()
                    .min_w_0()
                    .gap_1()
                    .p_3p5()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(muted)
                            .child("Active workspace"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_family(mono)
                            .text_color(fg)
                            .truncate()
                            .child(self.workspace_root.display().to_string()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("Nothing is written to disk until you finish setup or run the APK patcher."),
                    ),
            )
            .into_any_element()
    }

    fn render_step_agreement(&self, cx: &mut Context<Self>) -> AnyElement {
        let border = cx.theme().border;
        let card = cx.theme().group_box;
        let muted = cx.theme().muted_foreground;
        let fg = cx.theme().foreground;
        let radius = cx.theme().radius_lg;

        v_flex()
            .min_w_0()
            .gap_5()
            .child(
                v_flex()
                    .min_w_0()
                    .gap_3()
                    .p_5()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .bg(card)
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(fg)
                            .child("Private non-commercial use only"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(fg)
                            .child("You are hosting a private server for a copyrighted game service that reached End of Service (EOS). You agree that you will not monetize this service in any way, including paid access, paid in-game currency, subscriptions, ads, or donations exchanged for perks."),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(fg)
                            .child("Failing to follow these rules means you agree that you alone will face any copyright or legal actions resulting from your server, and not the writers or contributors of this utility."),
                    ),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .gap_2()
                    .p_4()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .child(
                        Checkbox::new("setup-non-monetization-chk")
                            .checked(self.non_monetization_agreed)
                            .label("I agree not to monetize this service and accept sole legal responsibility if I violate these rules.")
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.non_monetization_agreed = *checked;
                                this.validation_error = None;
                                cx.notify();
                            })),
                    )
                    .when(!self.non_monetization_agreed, |el| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child("Check the box above to unlock Continue."),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_step_android_legal(&self, cx: &mut Context<Self>) -> AnyElement {
        let border = cx.theme().border;
        let card = cx.theme().group_box;
        let bg = cx.theme().background;
        let muted = cx.theme().muted_foreground;
        let fg = cx.theme().foreground;
        let radius = cx.theme().radius_lg;

        let mut license_body = v_flex().min_w_0().gap_2p5().p_4();
        for (idx, para) in android_legal::android_sdk_license_paragraphs()
            .into_iter()
            .enumerate()
        {
            let is_heading = idx == 0
                || para
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_digit())
                    && !para.contains(". ")
                    || (para.len() < 72
                        && para
                            .split_once(". ")
                            .is_some_and(|(num, _)| num.chars().all(|c| c.is_ascii_digit())));
            license_body = license_body.child(
                div()
                    .min_w_0()
                    .text_xs()
                    .when(is_heading, |d| d.font_semibold().text_color(fg))
                    .when(!is_heading, |d| d.text_color(muted))
                    .child(para),
            );
        }

        v_flex()
            .min_w_0()
            .gap_4()
            .child(
                v_flex()
                    .min_w_0()
                    .gap_2()
                    .p_4()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .bg(card)
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(fg)
                            .child("Why Android SDK terms apply"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("Patching, aligning, and signing Android APKs uses Android SDK Build-Tools (zipalign and apksigner), Java keytool, and optionally ADB. Review the embedded Android Software Development Kit License Agreement below before continuing."),
                    ),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .bg(bg)
                    .overflow_hidden()
                    .child(
                        h_flex()
                            .min_w_0()
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .px_4()
                            .py_2p5()
                            .border_b_1()
                            .border_color(border)
                            .bg(card)
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_semibold()
                                            .text_color(fg)
                                            .child("Android Software Development Kit License Agreement"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .truncate()
                                            .child(android_legal::ANDROID_SDK_LICENSE_SOURCE_URL),
                                    ),
                            )
                            .child(Pill::secondary().small().child("Embedded copy")),
                    )
                    .child(
                        div()
                            .id("setup-android-legal-scroll")
                            .w_full()
                            .h(px(250.))
                            .overflow_y_scrollbar()
                            .child(license_body),
                    ),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .gap_2()
                    .p_4()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .child(
                        Checkbox::new("setup-android-terms-chk")
                            .checked(self.android_terms_agreed)
                            .label("I have read and agree to the Android SDK License Agreement and accept responsibility for personal APK modification.")
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.android_terms_agreed = *checked;
                                this.validation_error = None;
                                cx.notify();
                            })),
                    )
                    .when(!self.android_terms_agreed, |el| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child("Check the box above to unlock Continue."),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_path_row(
        &self,
        id_prefix: &'static str,
        label: &'static str,
        description: &'static str,
        input: &Entity<InputState>,
        default_check: PathBuf,
        target: PathPickerTarget,
        optional: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let raw_val = input.read(cx).value().trim().to_string();
        let resolved_check = if raw_val.is_empty() {
            default_check
        } else {
            let p = PathBuf::from(&raw_val);
            if p.is_absolute() {
                p
            } else {
                self.workspace_root.join(p)
            }
        };
        let exists = if target == PathPickerTarget::KeysDir {
            let key_dir = if raw_val.is_empty() {
                self.workspace_root.clone()
            } else {
                resolved_check.clone()
            };
            key_dir.join("privatekey.pem").is_file() && key_dir.join("publickey.pem").is_file()
        } else {
            resolved_check.exists()
        };
        let badge = if exists {
            if raw_val.is_empty() {
                Pill::success().small().child("Default found")
            } else {
                Pill::success().small().child("Found")
            }
        } else if optional && raw_val.is_empty() {
            Pill::secondary().small().child("Optional")
        } else if raw_val.is_empty() {
            Pill::secondary().small().child("Workspace default")
        } else {
            Pill::warning().small().child("Not found")
        };

        let border = cx.theme().border;
        let card = cx.theme().group_box;
        let muted = cx.theme().muted_foreground;
        let fg = cx.theme().foreground;
        let radius = cx.theme().radius_lg;

        v_flex()
            .min_w_0()
            .gap_2()
            .p_3p5()
            .rounded(radius)
            .border_1()
            .border_color(border)
            .bg(card)
            .child(
                h_flex()
                    .min_w_0()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(div().text_sm().font_medium().text_color(fg).child(label))
                    .child(badge),
            )
            .child(div().text_xs().text_color(muted).child(description))
            .child(
                h_flex()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(Input::new(input)))
                    .child(
                        Button::new(SharedString::from(format!("setup-browse-{}", id_prefix)))
                            .outline()
                            .small()
                            .icon(IconName::FolderOpen)
                            .label("Browse")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.browse_path(target, window, cx);
                            })),
                    )
                    .when(target == PathPickerTarget::KeysDir, |el| {
                        el.child(
                            Button::new("setup-generate-rsa-keys")
                                .outline()
                                .small()
                                .icon(IconName::ShieldCheck)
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
                    }),
            )
    }

    fn render_step_files(&self, cx: &mut Context<Self>) -> AnyElement {
        let border = cx.theme().border;
        let card = cx.theme().group_box;
        let muted = cx.theme().muted_foreground;
        let fg = cx.theme().foreground;
        let mono = cx.theme().mono_font_family.clone();
        let radius = cx.theme().radius_lg;

        let region_ix = match self.region_init_mode {
            RegionInitMode::All => 0,
            RegionInitMode::EnOnly => 1,
            RegionInitMode::JpOnly => 2,
        };
        let mode_ix = match self.data_source_mode {
            DataSourceMode::SymlinkRef => 1,
            DataSourceMode::RealStatic | DataSourceMode::Auto => 0,
        };

        let local_cdn_raw = self.local_cdn_path_input.read(cx).value().trim().to_string();
        let local_cdn_badge = if local_cdn_raw.is_empty() {
            Pill::secondary().small().child("Optional")
        } else if Path::new(&local_cdn_raw).exists() {
            Pill::success().small().child("Found")
        } else {
            Pill::warning().small().child("Not found")
        };

        v_flex()
            .min_w_0()
            .gap_4()
            .child(
                // Config file location (transparent read-only card)
                v_flex()
                    .min_w_0()
                    .gap_1()
                    .p_3p5()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .bg(card)
                    .child(
                        h_flex()
                            .min_w_0()
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_medium()
                                    .text_color(fg)
                                    .child("Configuration file (config.json)"),
                            )
                            .child(Pill::secondary().small().child("Workspace root")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_family(mono)
                            .text_color(fg)
                            .truncate()
                            .child(self.config_json_path.display().to_string()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("All settings from this setup wizard are saved here."),
                    ),
            )
            .child(self.render_path_row(
                "db-dir",
                "Runtime databases folder",
                "Where userdata.db, serverdata.db, serverstate.db, and backup/ are stored. Leave blank for workspace root.",
                &self.db_dir_input,
                self.workspace_root.join("userdata.db"),
                PathPickerTarget::DbDir,
                true,
                cx,
            ))
            .child(self.render_path_row(
                "gl-db",
                "GL (Global) game files folder",
                "Contains GL masterdata and dictionary databases (usually assets/db/gl).",
                &self.gl_db_dir_input,
                self.workspace_root.join("assets/db/gl"),
                PathPickerTarget::GlDbDir,
                false,
                cx,
            ))
            .child(self.render_path_row(
                "jp-db",
                "JP game files folder",
                "Contains JP masterdata databases (usually assets/db/jp). Optional if running GL/EN only.",
                &self.jp_db_dir_input,
                self.workspace_root.join("assets/db/jp"),
                PathPickerTarget::JpDbDir,
                true,
                cx,
            ))
            .child(
                // Encrypted assets / Local CDN (file OR folder picker)
                v_flex()
                    .min_w_0()
                    .gap_2()
                    .p_3p5()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .bg(card)
                    .child(
                        h_flex()
                            .min_w_0()
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_medium()
                                    .text_color(fg)
                                    .child("Encrypted game assets / Local CDN"),
                            )
                            .child(local_cdn_badge),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("Point to your offline assets .tar archive or unpacked meta*/ folder for local asset delivery."),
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
                                    .min_w(px(220.))
                                    .child(Input::new(&self.local_cdn_path_input)),
                            )
                            .child(
                                Button::new("setup-browse-cdn-file")
                                    .outline()
                                    .small()
                                    .icon(IconName::File)
                                    .label("Archive")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.browse_path(
                                            PathPickerTarget::LocalCdnFile,
                                            window,
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                Button::new("setup-browse-cdn-dir")
                                    .outline()
                                    .small()
                                    .icon(IconName::FolderOpen)
                                    .label("Folder")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.browse_path(
                                            PathPickerTarget::LocalCdnDir,
                                            window,
                                            cx,
                                        );
                                    })),
                            ),
                    ),
            )
            .child(
                // Progressive disclosure for extra static/init/keys folders
                v_flex()
                    .min_w_0()
                    .gap_3()
                    .child(
                        h_flex().items_center().child(
                            Button::new("setup-toggle-advanced-paths")
                                .ghost()
                                .small()
                                .icon(if self.show_advanced_paths {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .label(if self.show_advanced_paths {
                                    "Hide extra folders (static, init JSONs, RSA keys)"
                                } else {
                                    "Configure extra folders (static, init JSONs, RSA keys)"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_advanced_paths = !this.show_advanced_paths;
                                    cx.notify();
                                })),
                        ),
                    )
                    .when(self.show_advanced_paths, |el| {
                        el.child(self.render_path_row(
                            "static-dir",
                            "Static folder",
                            "Encrypted client manifests and static web files (default: <workspace>/static).",
                            &self.static_dir_input,
                            self.workspace_root.join("static"),
                            PathPickerTarget::StaticDir,
                            true,
                            cx,
                        ))
                        .child(self.render_path_row(
                            "init-jsons",
                            "Server init JSONs folder (Optional)",
                            "Optional custom gacha.json / trade.json / wordlist_*.json override; built-in clean-room defaults are used when unset.",
                            &self.init_jsons_dir_input,
                            self.workspace_root.join("server init jsons"),
                            PathPickerTarget::InitJsonsDir,
                            false,
                            cx,
                        ))
                        .child(self.render_path_row(
                            "keys-dir",
                            "RSA keys folder",
                            "Folder containing privatekey.pem and publickey.pem (default: workspace root).",
                            &self.keys_dir_input,
                            self.workspace_root.join("privatekey.pem"),
                            PathPickerTarget::KeysDir,
                            true,
                            cx,
                        ))
                    }),
            )
            .child(
                // Region & Data source strategy (with Auto clearly marked LEGACY)
                v_flex()
                    .min_w_0()
                    .gap_4()
                    .p_4()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .bg(card)
                    .child(
                        Field::new()
                            .label("Active game regions")
                            .description("Choose which regional databases the server loads at startup.")
                            .child(
                                RadioGroup::horizontal("setup-region-radio")
                                    .children(["All (GL + JP)", "GL / EN only", "JP only"])
                                    .selected_index(Some(region_ix))
                                    .on_change(cx.listener(|this, ix, _, cx| {
                                        this.region_init_mode = match *ix {
                                            1 => RegionInitMode::EnOnly,
                                            2 => RegionInitMode::JpOnly,
                                            _ => RegionInitMode::All,
                                        };
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        Field::new()
                            .label("Data source mode")
                            .description("Auto path search is deprecated. Select explicit folder paths above or anytime in Settings -> Data Paths.")
                            .child(
                                RadioGroup::vertical("setup-data-mode-radio")
                                    .children([
                                        "Configured / local folders (Recommended)",
                                        "Symlink / reference read",
                                    ])
                                    .selected_index(Some(mode_ix))
                                    .on_change(cx.listener(|this, ix, _, cx| {
                                        this.data_source_mode = match *ix {
                                            1 => DataSourceMode::SymlinkRef,
                                            _ => DataSourceMode::RealStatic,
                                        };
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_step_network(&self, cx: &mut Context<Self>) -> AnyElement {
        let border = cx.theme().border;
        let card = cx.theme().group_box;
        let muted = cx.theme().muted_foreground;
        let fg = cx.theme().foreground;
        let mono = cx.theme().mono_font_family.clone();
        let radius = cx.theme().radius_lg;

        let current_bind = self.server_address_input.read(cx).value().trim().to_string();
        let port = current_bind
            .rsplit(':')
            .next()
            .filter(|p| p.parse::<u16>().is_ok())
            .unwrap_or("8080");
        let lan_hint = self
            .detected_lan_ip
            .as_ref()
            .map(|ip| format!("http://{}:{}", ip, port))
            .unwrap_or_else(|| format!("http://127.0.0.1:{}", port));

        v_flex()
            .min_w_0()
            .gap_4()
            .child(
                v_flex()
                    .min_w_0()
                    .gap_3()
                    .p_4()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .bg(card)
                    .child(
                        Field::new()
                            .label("Server listen address")
                            .description("Use 0.0.0.0:8080 to accept phones on your local Wi-Fi, or 127.0.0.1:8080 for local ADB reverse only.")
                            .child(Input::new(&self.server_address_input)),
                    )
                    .child(
                        h_flex()
                            .min_w_0()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child("Detected LAN endpoint for Android devices:"),
                            )
                            .child(
                                Pill::secondary()
                                    .small()
                                    .child(SharedString::from(lan_hint)),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .gap_3()
                    .p_4()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .bg(card)
                    .child(
                        Field::new()
                            .label("Asset delivery")
                            .description("Choose whether the game downloads encrypted assets from your own machine or the community mirror.")
                            .child(
                                RadioGroup::vertical("setup-cdn-mode-radio")
                                    .children([
                                        "Local offline CDN (serve assets from this computer)",
                                        "External community CDN (default mirror)",
                                    ])
                                    .selected_index(Some(if self.use_local_cdn { 0 } else { 1 }))
                                    .on_change(cx.listener(|this, ix, _, cx| {
                                        this.use_local_cdn = *ix == 0;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .when(self.use_local_cdn, |el| {
                        el.child(
                            h_flex()
                                .min_w_0()
                                .justify_between()
                                .items_center()
                                .gap_3()
                                .pt_2()
                                .border_t_1()
                                .border_color(border)
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_0p5()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_medium()
                                                .text_color(fg)
                                                .child("Missing-asset failsafe"),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(muted)
                                                .child("If a local pack is missing, fall back to the external mirror instead of returning 404."),
                                        ),
                                )
                                .child(
                                    Switch::new("setup-cdn-fallback-switch")
                                        .checked(self.cdn_fallback_enabled)
                                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                            this.cdn_fallback_enabled = *checked;
                                            cx.notify();
                                        })),
                                ),
                        )
                    }),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .gap_2()
                    .p_4()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .bg(card)
                    .child(
                        Field::new()
                            .label("Server timezone")
                            .description("Controls daily reset boundaries and login bonus rollover (e.g. Asia/Tokyo or UTC).")
                            .child(
                                div()
                                    .font_family(mono)
                                    .child(Input::new(&self.timezone_input)),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_step_telemetry(&self, cx: &mut Context<Self>) -> AnyElement {
        let border = cx.theme().border;
        let card = cx.theme().group_box;
        let muted = cx.theme().muted_foreground;
        let fg = cx.theme().foreground;
        let radius = cx.theme().radius_lg;

        v_flex()
            .min_w_0()
            .gap_4()
            .child(
                v_flex()
                    .min_w_0()
                    .gap_2()
                    .p_4()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .bg(card)
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(fg)
                            .child("How local telemetry works"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child("Patched clients redirect Firebase Crashlytics, SmartBeat, and Unity error callbacks away from external servers to your own local IdolFestive instance. Nothing is ever uploaded off your machine."),
                    ),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .gap_4()
                    .p_4()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .bg(card)
                    .child(
                        h_flex()
                            .min_w_0()
                            .justify_between()
                            .items_center()
                            .gap_4()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_medium()
                                            .text_color(fg)
                                            .child("Allow local crash and Unity error telemetry"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(if self.allow_local_telemetry {
                                                "Collect mode: saves crash dumps and Unity stack traces to local userdata.db for debugging in Settings and Web Admin."
                                            } else {
                                                "Sink mode: accepts and immediately discards redirected telemetry with zero disk storage."
                                            }),
                                    ),
                            )
                            .child(
                                Switch::new("setup-telemetry-switch")
                                    .checked(self.allow_local_telemetry)
                                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                        this.allow_local_telemetry = *checked;
                                        this.validation_error = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .when(self.allow_local_telemetry, |el| {
                        el.child(
                            div()
                                .pt_3()
                                .border_t_1()
                                .border_color(border)
                                .child(
                                    Field::new()
                                        .label("Retention window (days)")
                                        .description("Older local crash reports are pruned automatically (1 to 365 days).")
                                        .child(
                                            div()
                                                .w(px(140.))
                                                .child(Input::new(&self.crash_retention_input)),
                                        ),
                                ),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_step_patch_apk(&self, cx: &mut Context<Self>) -> AnyElement {
        let border = cx.theme().border;
        let card = cx.theme().group_box;
        let muted = cx.theme().muted_foreground;
        let fg = cx.theme().foreground;
        let mono = cx.theme().mono_font_family.clone();
        let radius = cx.theme().radius_lg;

        let tool_tag = |name: &'static str, found: bool| {
            if found {
                Pill::success().small().child(format!("{}: ready", name))
            } else {
                Pill::warning().small().child(format!("{}: missing", name))
            }
        };

        let mut quick_apks = h_flex().flex_wrap().gap_2();
        for (ix, apk) in self.discovered_apks.iter().take(4).enumerate() {
            let file_name = apk
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("app.apk")
                .to_string();
            let chosen = self.source_apk_path.as_ref() == Some(apk);
            let path_clone = apk.clone();
            quick_apks = quick_apks.child(
                Button::new(SharedString::from(format!("setup-quick-apk-{}", ix)))
                    .outline()
                    .small()
                    .when(chosen, |b| b.primary())
                    .label(file_name)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_and_inspect_apk(path_clone.clone(), window, cx);
                    })),
            );
        }

        let mut body = v_flex()
            .min_w_0()
            .gap_4()
            .child(
                v_flex()
                    .min_w_0()
                    .gap_2()
                    .p_4()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .bg(card)
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(fg)
                            .child("Where to get the base APK"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child("Find the Love Live! School Idol Festival ALL STARS base APK on APKPure yourself. We do not provide download links. Once downloaded, pick the .apk file below to verify it before tweaking."),
                    ),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .gap_2()
                    .p_4()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .bg(card)
                    .child(
                        h_flex()
                            .min_w_0()
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_medium()
                                    .text_color(fg)
                                    .child("Android signing tools"),
                            )
                            .child(
                                Button::new("setup-recheck-tools")
                                    .ghost()
                                    .small()
                                    .icon(IconName::RefreshCw)
                                    .label("Re-check")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.tools = HostSigningTools::detect();
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .child(tool_tag("zipalign", self.tools.zipalign.is_some()))
                            .child(tool_tag("apksigner", self.tools.apksigner.is_some()))
                            .child(tool_tag("keytool", self.tools.keytool.is_some()))
                            .child(if self.tools.adb.is_some() {
                                Pill::secondary().small().child("adb: ready")
                            } else {
                                Pill::secondary().small().child("adb: optional")
                            }),
                    ),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .gap_3()
                    .p_4()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .bg(card)
                    .child(
                        h_flex()
                            .min_w_0()
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_medium()
                                    .text_color(fg)
                                    .child("Source APK file"),
                            )
                            .child(
                                Button::new("setup-choose-apk")
                                    .outline()
                                    .small()
                                    .icon(IconName::FolderOpen)
                                    .label("Choose APK...")
                                    .disabled(self.apk_busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.browse_source_apk(window, cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_family(mono.clone())
                            .text_color(if self.source_apk_path.is_some() {
                                fg
                            } else {
                                muted
                            })
                            .truncate()
                            .child(
                                self.source_apk_path
                                    .as_ref()
                                    .map(|p| p.display().to_string())
                                    .unwrap_or_else(|| {
                                        "No APK selected yet (you can also skip and patch later in APK Patcher).".to_string()
                                    }),
                            ),
                    )
                    .when(!self.discovered_apks.is_empty(), |el| {
                        el.child(
                            v_flex()
                                .min_w_0()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child("Detected in workspace:"),
                                )
                                .child(quick_apks),
                        )
                    }),
            );

        if self.apk_busy {
            body = body.child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .p_3()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .child(Spinner::new().small())
                    .child(div().text_sm().text_color(muted).child(self.apk_busy_label)),
            );
        } else if let Some(report) = &self.inspection {
            let base_label = match report.structure.base_kind {
                ApkBaseKind::StockOfficial => "Stock KLab / APKPure",
                ApkBaseKind::PrePatchedEmbedded => "Pre-patched (embedded)",
                ApkBaseKind::PrePatchedExternal => "Pre-patched (external)",
                ApkBaseKind::UnknownCustom => "Custom / unknown base",
            };
            let current_url = if report.current_server_url.trim().is_empty() {
                "Not found"
            } else {
                report.current_server_url.as_str()
            };
            body = body.child(
                v_flex()
                    .min_w_0()
                    .gap_2()
                    .p_4()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .bg(card)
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
                                    .text_color(fg)
                                    .child("Inspection summary"),
                            )
                            .child(Pill::success().small().child(base_label)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(format!(
                                "Size: {:.1} MiB | Entries: {} | Current server: {}",
                                report.apk_size_bytes as f64 / (1024.0 * 1024.0),
                                report.entry_count,
                                current_url
                            )),
                    ),
            );
        }

        if let Some(err) = &self.apk_error {
            body = body.child(Alert::error("setup-apk-inspect-err", err.clone()));
        }

        body.into_any_element()
    }

    fn render_step_tweak_apk(&self, cx: &mut Context<Self>) -> AnyElement {
        let border = cx.theme().border;
        let card = cx.theme().group_box;
        let muted = cx.theme().muted_foreground;
        let fg = cx.theme().foreground;
        let mono = cx.theme().mono_font_family.clone();
        let radius = cx.theme().radius_lg;

        let bridge_available = self.bridge_lib_so.is_some()
            && (self.unpack_lib_so.is_some() || self.main_shim_so.is_some());
        let billing_available = bridge_available && self.billing_overlay_dex.is_some();
        let tools_ready = self.tools.zipalign.is_some()
            && self.tools.apksigner.is_some()
            && self.tools.keytool.is_some();
        let can_patch = self.source_apk_path.is_some() && tools_ready && !self.apk_busy;

        let mut body = v_flex().min_w_0().gap_4();

        if let Some(src) = &self.source_apk_path {
            body = body.child(
                h_flex()
                    .min_w_0()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .p_3p5()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .bg(card)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(div().text_xs().text_color(muted).child("Source APK"))
                            .child(
                                div()
                                    .text_xs()
                                    .font_family(mono.clone())
                                    .text_color(fg)
                                    .truncate()
                                    .child(src.display().to_string()),
                            ),
                    )
                    .child(
                        Button::new("setup-tweak-change-src")
                            .ghost()
                            .small()
                            .label("Change")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.step = SetupStep::PatchApk;
                                cx.notify();
                            })),
                    ),
            );
        } else {
            body = body.child(
                Alert::info(
                    "setup-tweak-no-apk",
                    "No source APK was selected in Step 7. You can skip this step now and patch anytime from the APK Patcher tab.",
                )
                .title("APK patching is optional right now"),
            );
        }

        body = body.child(
            v_flex()
                .min_w_0()
                .gap_3()
                .p_4()
                .rounded(radius)
                .border_1()
                .border_color(border)
                .bg(card)
                .child(
                    Field::new()
                        .label("Target server URL")
                        .description("Pre-filled from your Network step. Separate multiple fallback URLs with commas.")
                        .child(Input::new(&self.apk_server_url_input)),
                )
                .child(
                    h_flex()
                        .min_w_0()
                        .justify_between()
                        .items_center()
                        .gap_3()
                        .pt_2()
                        .border_t_1()
                        .border_color(border)
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_0p5()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_medium()
                                        .text_color(fg)
                                        .child("Redirect telemetry to local server"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child("Routes Firebase Crashlytics and SmartBeat endpoints to your private server."),
                                ),
                        )
                        .child(
                            Switch::new("setup-tweak-telemetry")
                                .checked(self.apk_redirect_telemetry)
                                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                    this.apk_redirect_telemetry = *checked;
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    h_flex()
                        .min_w_0()
                        .justify_between()
                        .items_center()
                        .gap_3()
                        .pt_2()
                        .border_t_1()
                        .border_color(border)
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_0p5()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_medium()
                                        .text_color(fg)
                                        .child("Inject Rust native bridge & 16 KB Android shim"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(if bridge_available {
                                            "Embeds libIdolFestive.so for Unity error capture and modern Android 15/16 compatibility."
                                        } else {
                                            "Native bridge .so artifacts not built in this workspace yet."
                                        }),
                                ),
                        )
                        .child(
                            Switch::new("setup-tweak-bridge")
                                .checked(self.apk_inject_rust_bridge && bridge_available)
                                .disabled(!bridge_available)
                                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                    this.apk_inject_rust_bridge = *checked;
                                    cx.notify();
                                })),
                        ),
                )
                .when(self.apk_inject_rust_bridge && bridge_available, |el| {
                    el.child(
                        h_flex()
                            .min_w_0()
                            .justify_between()
                            .items_center()
                            .gap_3()
                            .pt_2()
                            .border_t_1()
                            .border_color(border)
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_medium()
                                            .text_color(fg)
                                            .child("Private Exchange billing overlay"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(if billing_available {
                                                "Replaces Google Play Billing popups with local in-game exchange dialogs."
                                            } else {
                                                "idolfestive_billing.dex not present in workspace."
                                            }),
                                    ),
                            )
                            .child(
                                Switch::new("setup-tweak-billing")
                                    .checked(self.apk_inject_billing_overlay && billing_available)
                                    .disabled(!billing_available)
                                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                        this.apk_inject_billing_overlay = *checked;
                                        cx.notify();
                                    })),
                            ),
                    )
                })
                .child(
                    h_flex()
                        .min_w_0()
                        .justify_between()
                        .items_center()
                        .gap_3()
                        .pt_2()
                        .border_t_1()
                        .border_color(border)
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_0p5()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_medium()
                                        .text_color(fg)
                                        .child("Replace server RSA public key"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child("Embeds your workspace publickey.pem so client requests authenticate with your server."),
                                ),
                        )
                        .child(
                            Switch::new("setup-tweak-rsa")
                                .checked(self.apk_replace_rsa_key)
                                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                    this.apk_replace_rsa_key = *checked;
                                    cx.notify();
                                })),
                        ),
                ),
        );

        body = body.child(
            v_flex()
                .min_w_0()
                .gap_3()
                .p_4()
                .rounded(radius)
                .border_1()
                .border_color(border)
                .bg(card)
                .child(
                    h_flex()
                        .min_w_0()
                        .justify_between()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .font_medium()
                                .text_color(fg)
                                .child("Output patched APK"),
                        )
                        .child(
                            Button::new("setup-tweak-output-btn")
                                .outline()
                                .small()
                                .icon(IconName::FolderOpen)
                                .label("Save as...")
                                .disabled(self.apk_busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.browse_output_apk(window, cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .font_family(mono)
                        .text_color(muted)
                        .truncate()
                        .child(self.output_apk_path.display().to_string()),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap_3()
                        .child(
                            Button::new("setup-run-patch-btn")
                                .primary()
                                .icon(IconName::Zap)
                                .label(if self.apk_busy {
                                    "Patching..."
                                } else {
                                    "Patch & sign APK now"
                                })
                                .disabled(!can_patch)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.run_apk_patch(window, cx);
                                })),
                        )
                        .when(self.apk_busy, |el| {
                            el.child(Spinner::new().small())
                                .child(div().text_xs().text_color(muted).child(self.apk_busy_label))
                        }),
                ),
        );

        if let Some(report) = &self.last_patch_report {
            body = body.child(
                Alert::success(
                    "setup-patch-ok",
                    format!(
                        "Patched APK saved to {} ({:.1} MiB in {:.1}s).",
                        report.output_apk.display(),
                        report.output_size_bytes as f64 / (1024.0 * 1024.0),
                        report.elapsed_ms / 1000.0,
                    ),
                )
                .title("APK ready"),
            );
        }

        if let Some(err) = &self.apk_error {
            body = body.child(Alert::error("setup-patch-err", err.clone()));
        }

        body.into_any_element()
    }

    fn render_theme_card(
        &self,
        id: &'static str,
        title: &'static str,
        desc: &'static str,
        dark_card: bool,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let primary = cx.theme().primary;
        let border = cx.theme().border;
        let card = cx.theme().group_box;
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let radius = cx.theme().radius_lg;

        let (preview_bg, preview_sidebar, preview_surface, preview_bar, preview_line) = if dark_card
        {
            (
                rgb(0x13161b),
                rgb(0x1b1f26),
                rgb(0x222730),
                rgb(0x4f8cff),
                rgb(0x3a414d),
            )
        } else {
            (
                rgb(0xf6f7f9),
                rgb(0xedeff3),
                rgb(0xffffff),
                rgb(0x2563eb),
                rgb(0xd4d9e2),
            )
        };

        v_flex()
            .id(ElementId::Name(SharedString::from(id)))
            .flex_1()
            .min_w(px(220.))
            .gap_3()
            .p_4()
            .rounded(radius)
            .border_1()
            .border_color(if selected { primary } else { border })
            .bg(card)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select_theme(dark_card, window, cx);
            }))
            .child(
                // Miniature live-style preview swatch
                h_flex()
                    .w_full()
                    .h(px(92.))
                    .rounded(cx.theme().radius)
                    .overflow_hidden()
                    .border_1()
                    .border_color(border)
                    .bg(preview_bg)
                    .child(div().w(px(44.)).h_full().bg(preview_sidebar))
                    .child(
                        v_flex()
                            .flex_1()
                            .p_2p5()
                            .gap_2()
                            .child(div().w(px(56.)).h(px(8.)).rounded_sm().bg(preview_bar))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .rounded_sm()
                                    .bg(preview_surface)
                                    .p_2()
                                    .gap_1p5()
                                    .child(div().w_full().h(px(6.)).rounded_sm().bg(preview_line))
                                    .child(div().w(px(84.)).h(px(6.)).rounded_sm().bg(preview_line)),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Icon::new(if dark_card {
                                    IconName::Moon
                                } else {
                                    IconName::Sun
                                })
                                .size_4()
                                .text_color(fg),
                            )
                            .child(div().text_sm().font_semibold().text_color(fg).child(title)),
                    )
                    .when(selected, |el| el.child(Pill::success().small().child("Active"))),
            )
            .child(div().text_xs().text_color(muted).child(desc))
    }

    fn render_step_skin(&self, cx: &mut Context<Self>) -> AnyElement {
        let border = cx.theme().border;
        let card = cx.theme().group_box;
        let muted = cx.theme().muted_foreground;
        let fg = cx.theme().foreground;
        let radius = cx.theme().radius_lg;

        let addr = self.server_address_input.read(cx).value().trim().to_string();
        let telemetry_text = if self.allow_local_telemetry {
            "Local crash & Unity error collection enabled"
        } else {
            "Sink only (no telemetry stored)"
        };
        let skin_text = if self.selected_dark { "Dark" } else { "Light" };

        v_flex()
            .min_w_0()
            .gap_5()
            .child(
                h_flex()
                    .min_w_0()
                    .flex_wrap()
                    .gap_4()
                    .child(self.render_theme_card(
                        "setup-skin-light",
                        "Light",
                        "Bright neutral canvas for daytime use.",
                        false,
                        !self.selected_dark,
                        cx,
                    ))
                    .child(self.render_theme_card(
                        "setup-skin-dark",
                        "Dark",
                        "Low-glare dark canvas for evening sessions.",
                        true,
                        self.selected_dark,
                        cx,
                    )),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .gap_2()
                    .p_4()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .bg(card)
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(fg)
                            .child("Ready to save"),
                    )
                    .child(summary_row(
                        "Agreements",
                        "Non-monetization & Android SDK accepted",
                        fg,
                        muted,
                    ))
                    .child(summary_row(
                        "Data source",
                        &format!(
                            "{} ({})",
                            self.data_source_mode.ui_label(),
                            self.region_init_mode
                        ),
                        fg,
                        muted,
                    ))
                    .child(summary_row("Server address", &addr, fg, muted))
                    .child(summary_row("Local telemetry", telemetry_text, fg, muted))
                    .child(summary_row("Skin", skin_text, fg, muted)),
            )
            .into_any_element()
    }
}

fn summary_row(
    label: &str,
    value: &str,
    fg: gpui_kit::Hsla,
    muted: gpui_kit::Hsla,
) -> impl IntoElement {
    h_flex()
        .min_w_0()
        .justify_between()
        .items_center()
        .gap_3()
        .child(div().text_xs().text_color(muted).child(label.to_string()))
        .child(
            div()
                .text_xs()
                .font_medium()
                .text_color(fg)
                .truncate()
                .child(value.to_string()),
        )
}

impl Render for SetupWizardPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let show_rail = window.viewport_size().width >= window.rem_size() * 72.0;

        let bg = cx.theme().background;
        let border = cx.theme().border;
        let primary = cx.theme().primary;
        let secondary = cx.theme().secondary;
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;

        let step = self.step;
        let progress_frac = step.number() as f32 / SetupStep::ALL.len() as f32;
        let can_advance = self.can_advance_current_step();

        let primary_label = match step {
            SetupStep::Welcome => "Begin setup",
            SetupStep::PatchApk => {
                if self.source_apk_path.is_some() {
                    "Continue to Tweak APK"
                } else {
                    "Skip APK & Tweak"
                }
            }
            SetupStep::Skin => {
                if self.saving {
                    "Saving..."
                } else {
                    "Finish & open Control Panel"
                }
            }
            _ => "Continue",
        };
        let show_secondary_skip = match step {
            SetupStep::PatchApk => self.source_apk_path.is_some(),
            SetupStep::TweakApk => true,
            _ => false,
        };
        let secondary_skip_label = match step {
            SetupStep::PatchApk => "Skip APK & Tweak",
            SetupStep::TweakApk => "Skip tweaking",
            _ => "Skip this step",
        };

        let body = self.render_step_body(cx);

        h_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .items_stretch()
            .bg(bg)
            .when(show_rail, |el| el.child(self.render_step_rail(cx)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(
                        // Top progress header
                        v_flex()
                            .w_full()
                            .border_b_1()
                            .border_color(border)
                            .child(
                                h_flex()
                                    .w_full()
                                    .px_6()
                                    .py_3()
                                    .justify_between()
                                    .items_center()
                                    .gap_3()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_medium()
                                            .text_color(muted)
                                            .child(format!(
                                                "Step {} of {} : {}",
                                                step.number(),
                                                SetupStep::ALL.len(),
                                                step.short_label()
                                            )),
                                    )
                                    .when(!self.first_time_mode, |el| {
                                        el.child(
                                            Button::new("setup-exit-top-btn")
                                                .ghost()
                                                .small()
                                                .label("Exit setup")
                                                .on_click(cx.listener(|_, _, _, cx| {
                                                    cx.emit(SetupEvent::Skipped);
                                                })),
                                        )
                                    })
                                    .when(self.first_time_mode, |el| {
                                        el.child(
                                            Pill::secondary()
                                                .small()
                                                .child("First-time setup"),
                                        )
                                    }),
                            )
                            .child(
                                // Slim progress track
                                div()
                                    .w_full()
                                    .h(px(3.))
                                    .bg(secondary)
                                    .child(div().h_full().w(gpui_kit::relative(progress_frac)).bg(primary)),
                            ),
                    )
                    .child(
                        // Centered generous scrollable step canvas
                        v_flex()
                            .id("setup-wizard-scroll")
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .overflow_y_scrollbar()
                            .child(
                                v_flex()
                                    .w_full()
                                    .max_w(px(680.))
                                    .mx_auto()
                                    .px_6()
                                    .py_8()
                                    .gap_6()
                                    .child(
                                        v_flex()
                                            .min_w_0()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .text_2xl()
                                                    .font_semibold()
                                                    .text_color(fg)
                                                    .child(step.title()),
                                            )
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .text_color(muted)
                                                    .child(step.subtitle()),
                                            ),
                                    )
                                    .when_some(self.validation_error.clone(), |el, err| {
                                        el.child(Alert::warning("setup-step-validation", err))
                                    })
                                    .child(body),
                            ),
                    )
                    .child(
                        // Sticky bottom action footer
                        div()
                            .w_full()
                            .border_t_1()
                            .border_color(border)
                            .bg(bg)
                            .px_6()
                            .py_4()
                            .child(
                                h_flex()
                                    .w_full()
                                    .max_w(px(680.))
                                    .mx_auto()
                                    .justify_between()
                                    .items_center()
                                    .gap_3()
                                    .child(if step.prev().is_some() {
                                        Button::new("setup-back-btn")
                                            .outline()
                                            .icon(IconName::ArrowLeft)
                                            .label("Back")
                                            .disabled(self.apk_busy || self.saving)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.go_prev(cx);
                                            }))
                                            .into_any_element()
                                    } else if !self.first_time_mode {
                                        Button::new("setup-skip-all-btn")
                                            .ghost()
                                            .label("Return to Control Panel")
                                            .on_click(cx.listener(|_, _, _, cx| {
                                                cx.emit(SetupEvent::Skipped);
                                            }))
                                            .into_any_element()
                                    } else {
                                        div().into_any_element()
                                    })
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap_2()
                                            .when(show_secondary_skip, |el| {
                                                el.child(
                                                    Button::new("setup-skip-step-btn")
                                                        .ghost()
                                                        .label(secondary_skip_label)
                                                        .disabled(self.apk_busy)
                                                        .on_click(cx.listener(|this, _, window, cx| {
                                                            this.skip_optional_step(window, cx);
                                                        })),
                                                )
                                            })
                                            .child(
                                                Button::new("setup-next-btn")
                                                    .primary()
                                                    .label(primary_label)
                                                    .disabled(!can_advance)
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.go_next(window, cx);
                                                    })),
                                            ),
                                    ),
                            ),
                    ),
            )
    }
}

fn detect_local_lan_ip() -> Option<String> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    let local = sock.local_addr().ok()?;
    let ip = local.ip();
    if ip.is_loopback() || ip.is_unspecified() {
        None
    } else {
        Some(ip.to_string())
    }
}

fn suggest_client_server_url(server_address: &str, lan_ip: Option<&str>) -> String {
    let port = server_address
        .trim()
        .rsplit(':')
        .next()
        .filter(|p| p.parse::<u16>().is_ok())
        .unwrap_or("8080");
    if let Some(ip) = lan_ip {
        format!("http://{}:{}", ip, port)
    } else {
        format!("http://127.0.0.1:{}", port)
    }
}

fn has_apk_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("apk"))
        .unwrap_or(false)
}

fn ensure_apk_extension(path: PathBuf) -> PathBuf {
    if has_apk_extension(&path) {
        path
    } else {
        path.with_extension("apk")
    }
}

fn suggest_output_apk_path(workspace_root: &Path, source_apk: &Path) -> PathBuf {
    let stem = source_apk
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("LLAS");
    let clean_stem = stem.trim_end_matches("_patched").trim_end_matches("-patched");
    let out_dir = workspace_root.join("backup");
    if out_dir.exists() {
        out_dir.join(format!("{}_patched.apk", clean_stem))
    } else {
        workspace_root.join(format!("{}_patched.apk", clean_stem))
    }
}

fn fallback_pick_path(
    initial_dir: &Path,
    pick_directory: bool,
    title: &str,
) -> anyhow::Result<Option<PathBuf>> {
    let mut zenity_args = vec![
        "--file-selection".to_string(),
        format!("--title={}", title),
        format!("--filename={}/", initial_dir.display()),
    ];
    if pick_directory {
        zenity_args.push("--directory".to_string());
    } else {
        zenity_args.push("--file-filter=TAR archives (*.tar) | *.tar *.TAR".to_string());
        zenity_args.push("--file-filter=All files | *".to_string());
    }
    if let Ok(out) = Command::new("zenity").args(&zenity_args).output() {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return Ok((!text.is_empty()).then(|| PathBuf::from(text)));
        }
        return Ok(None);
    }

    let kdialog_res = if pick_directory {
        Command::new("kdialog")
            .args([
                "--getexistingdirectory",
                &initial_dir.display().to_string(),
                "--title",
                title,
            ])
            .output()
    } else {
        Command::new("kdialog")
            .args([
                "--getopenfilename",
                &initial_dir.display().to_string(),
                "*.tar *.TAR|TAR archives",
                "--title",
                title,
            ])
            .output()
    };
    if let Ok(out) = kdialog_res {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return Ok((!text.is_empty()).then(|| PathBuf::from(text)));
        }
        return Ok(None);
    }

    anyhow::bail!("No desktop file picker (portal, zenity, or kdialog) available; type the path directly.")
}

fn fallback_pick_open_apk(initial_dir: &Path) -> anyhow::Result<Option<PathBuf>> {
    if let Ok(out) = Command::new("zenity")
        .args([
            "--file-selection",
            "--title=Select SIFAS APK",
            &format!("--filename={}/", initial_dir.display()),
            "--file-filter=Android APK (*.apk) | *.apk *.APK",
            "--file-filter=All files | *",
        ])
        .output()
    {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return Ok((!text.is_empty()).then(|| PathBuf::from(text)));
        }
        return Ok(None);
    }
    if let Ok(out) = Command::new("kdialog")
        .args([
            "--getopenfilename",
            &initial_dir.display().to_string(),
            "*.apk *.APK|Android APK",
            "--title",
            "Select SIFAS APK",
        ])
        .output()
    {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return Ok((!text.is_empty()).then(|| PathBuf::from(text)));
        }
        return Ok(None);
    }
    anyhow::bail!("No desktop file picker found; place the APK in your workspace folder.")
}

fn fallback_pick_save_apk(initial_dir: &Path, suggested_name: &str) -> anyhow::Result<Option<PathBuf>> {
    let default_target = initial_dir.join(suggested_name);
    if let Ok(out) = Command::new("zenity")
        .args([
            "--file-selection",
            "--save",
            "--confirm-overwrite",
            "--title=Save patched APK as",
            &format!("--filename={}", default_target.display()),
            "--file-filter=Android APK (*.apk) | *.apk",
        ])
        .output()
    {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return Ok((!text.is_empty()).then(|| PathBuf::from(text)));
        }
        return Ok(None);
    }
    if let Ok(out) = Command::new("kdialog")
        .args([
            "--getsavefilename",
            &default_target.display().to_string(),
            "*.apk|Android APK",
            "--title",
            "Save patched APK as",
        ])
        .output()
    {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return Ok((!text.is_empty()).then(|| PathBuf::from(text)));
        }
        return Ok(None);
    }
    anyhow::bail!("No desktop save dialog found.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_steps_follow_exact_nine_step_order() {
        assert_eq!(SetupStep::ALL.len(), 9);
        assert_eq!(SetupStep::Welcome.number(), 1);
        assert_eq!(SetupStep::Agreement.number(), 2);
        assert_eq!(SetupStep::AndroidLegal.number(), 3);
        assert_eq!(SetupStep::FilesAndDirs.number(), 4);
        assert_eq!(SetupStep::Network.number(), 5);
        assert_eq!(SetupStep::Telemetry.number(), 6);
        assert_eq!(SetupStep::PatchApk.number(), 7);
        assert_eq!(SetupStep::TweakApk.number(), 8);
        assert_eq!(SetupStep::Skin.number(), 9);

        assert!(SetupStep::Welcome.prev().is_none());
        assert_eq!(SetupStep::Welcome.next(), Some(SetupStep::Agreement));
        assert!(SetupStep::Skin.next().is_none());
        assert!(SetupStep::PatchApk.is_optional());
        assert!(SetupStep::TweakApk.is_optional());
        assert!(!SetupStep::Agreement.is_optional());
        assert!(!SetupStep::AndroidLegal.is_optional());

        // Skipping Patch APK must also skip Tweak APK in both forward and back navigation.
        assert_eq!(SetupStep::PatchApk.next_with_apk_skip(true), Some(SetupStep::Skin));
        assert_eq!(SetupStep::Skin.prev_with_apk_skip(true), Some(SetupStep::PatchApk));
        assert_eq!(SetupStep::PatchApk.next_with_apk_skip(false), Some(SetupStep::TweakApk));
        assert_eq!(SetupStep::Skin.prev_with_apk_skip(false), Some(SetupStep::TweakApk));
    }

    #[test]
    fn client_server_url_suggestion_extracts_port() {
        assert_eq!(
            suggest_client_server_url("0.0.0.0:9090", Some("192.168.1.42")),
            "http://192.168.1.42:9090"
        );
        assert_eq!(
            suggest_client_server_url("127.0.0.1:8080", None),
            "http://127.0.0.1:8080"
        );
    }
}
