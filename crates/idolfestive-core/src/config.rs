use anyhow::{Context, Result};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use tracing::info;

pub const SERVER_EVENT_RECEIVER_KEY_HEX: &str =
    "4924c4421e9e3a287dc31e2ff241a8fb46389c7f30bafee791bb06c9ae3b6c82";
pub const DEFAULT_SESSION_KEY: &[u8] = b"12345678123456781234567812345678";
pub const GL_STARTUP_KEY: &[u8] = b"TxQFwgNcKDlesb93";
pub const JP_STARTUP_KEY: &[u8] = b"5f7IZY1QrAX0D49g";
pub const DEFAULT_MASTER_VERSION_GL: &str = "2d61e7b4e89961c7";
pub const DEFAULT_MASTER_VERSION_JP: &str = "b66ec2295e9a00aa";

pub const PLATFORMS: &[&str] = &["a", "i"];
pub const GL_LANGUAGES: &[&str] = &["en", "ko", "zh"];
pub const JP_LANGUAGES: &[&str] = &["ja"];

pub const DEFAULT_CDN_URL: &str = "";

pub const DEFAULT_SUBSCRIPTION_GOLD_PRICE: i32 = 10_000_000;
pub const DEFAULT_SUBSCRIPTION_COIN_PRICE: i32 = 500;

/// Controls how players obtain and renew the All Stars Pass (Membership Card).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubscriptionMode {
    /// Automatically activate All Stars Pass for every account (with real persisted join date).
    #[default]
    FreeAuto,
    /// Strict in-game currency mode: players buy/renew 30-day passes in the Exchange Shop
    /// using Gold (Gold Exchange #1200) or Member Coins (#40001), earning Veteran Bonuses
    /// and progressing from Bronze up to Rainbow.
    InGameExchange,
}

impl SubscriptionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FreeAuto => "free_auto",
            Self::InGameExchange => "in_game_exchange",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::FreeAuto => "Free Auto (all players)",
            Self::InGameExchange => "In-Game Exchange (Gold / Member Coins)",
        }
    }

    pub fn parse_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "in_game_exchange" | "exchange" | "currency" | "ingame" => Self::InGameExchange,
            _ => Self::FreeAuto,
        }
    }
}

/// Official All Stars Pass visual tier name from `m_subscription_pass` / `m_subscription_pass_grade_setting`.
pub fn subscription_tier_name(continue_count: i32) -> &'static str {
    match continue_count {
        n if n >= 30 => "Rainbow",
        n if n >= 24 => "Star",
        n if n >= 18 => "Diamond",
        n if n >= 12 => "Platinum",
        n if n >= 6 => "Gold",
        n if n >= 2 => "Silver",
        _ => "Bronze",
    }
}

/// Explicit file and directory overrides configured via the Setup Wizard or config.json.
/// Empty fields keep the standard workspace defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExplicitPathsConfig {
    /// Directory where writable runtime databases (userdata.db, serverdata.db, serverstate.db, backup/) live.
    #[serde(default)]
    pub db_dir: String,
    /// Path to static/ folder containing encrypted client databases and static manifests.
    #[serde(default)]
    pub static_dir: String,
    /// Path to Global (GL/EN/KO/ZH) masterdata directory (typically assets/db/gl).
    #[serde(default)]
    pub gl_db_dir: String,
    /// Path to Japan (JP/JA) masterdata directory (typically assets/db/jp).
    #[serde(default)]
    pub jp_db_dir: String,
    /// Path to server init jsons directory.
    #[serde(default)]
    pub server_init_jsons_dir: String,
    /// Directory containing privatekey.pem and publickey.pem.
    #[serde(default)]
    pub keys_dir: String,
}

impl ExplicitPathsConfig {
    pub fn has_any(&self) -> bool {
        !self.db_dir.trim().is_empty()
            || !self.static_dir.trim().is_empty()
            || !self.gl_db_dir.trim().is_empty()
            || !self.jp_db_dir.trim().is_empty()
            || !self.server_init_jsons_dir.trim().is_empty()
            || !self.keys_dir.trim().is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeConfig {
    #[serde(default = "default_server_address")]
    pub server_address: String,
    #[serde(default = "default_cdn_server")]
    pub cdn_server: String,
    #[serde(default = "default_cdn_partial_file_capability")]
    pub cdn_partial_file_capability: String,
    #[serde(default)]
    pub local_cdn_path: String,
    /// When true, missing local assets (such as absent JP packs) redirect or proxy to `cdn_fallback_url`.
    /// When false, missing local resources strictly return 404 without making external CDN requests.
    #[serde(default)]
    pub cdn_fallback_enabled: bool,
    #[serde(default = "default_cdn_fallback_url")]
    pub cdn_fallback_url: String,
    /// Web Admin username (defaults to "admin" when `admin_password` holds an Argon2id PHC hash).
    #[serde(default)]
    pub admin_username: String,
    /// Web Admin Argon2id PHC password hash (`$argon2id$...`). Set or reset strictly via CLI or GUI.
    #[serde(default)]
    pub admin_password: String,
    #[serde(default = "default_tap_bond_gain")]
    pub tap_bond_gain: i32,
    #[serde(default = "default_auto_judge_type")]
    pub auto_judge_type: i32,
    #[serde(default = "default_tutorial")]
    pub tutorial: bool,
    #[serde(default = "default_login_bonus_second")]
    pub login_bonus_second: i32,
    #[serde(default = "default_timezone")]
    pub timezone: String,
    #[serde(default = "default_content_amount")]
    pub default_content_amount: i32,
    #[serde(default = "default_mission_multiplier")]
    pub mission_multiplier: i32,
    #[serde(default = "default_resource_config_type")]
    pub resource_config_type: String,
    #[serde(default = "default_event_auto_scheduler_period")]
    pub event_auto_scheduler_period: String,
    #[serde(default = "default_maintenance_url")]
    pub maintenance_url: String,
    #[serde(default)]
    pub region_init_mode: crate::resolver::RegionInitMode,
    /// Local telemetry endpoint policy for redirected APK telemetry calls: "sink" (204/200, zero storage) or "collect" (store crash reports locally).
    #[serde(default = "default_telemetry_mode")]
    pub telemetry_mode: String,
    /// Retention window in days for locally collected crash reports (1..365).
    #[serde(default = "default_crash_retention_days")]
    pub crash_retention_days: i32,
    /// Optional server-wide first-login CautionOnly (caution_type=10) notice shown once per account.
    #[serde(default)]
    pub server_notice_enabled: bool,
    /// Incrementing this version re-displays the server-wide CautionOnly notice once to all players.
    #[serde(default = "default_server_notice_version")]
    pub server_notice_version: i32,
    #[serde(default = "default_server_notice_title")]
    pub server_notice_title: String,
    #[serde(default)]
    pub server_notice_message: String,
    /// Preferred server execution mode for GUI and helper tools: "auto", "daemon", or "foreground".
    #[serde(default = "default_server_run_mode")]
    pub server_run_mode: String,
    /// Opt-in flag for the browser Web Admin panel (/webui/admin and /api/admin/*).
    /// Disabled by default (recommended) to avoid exposing HTTP admin endpoints to automated scanners and AI crawlers.
    #[serde(default)]
    pub web_admin_enabled: bool,
    /// Enable the encrypted Noise_IKpsk2 native remote control listener for authorized mobile clients.
    #[serde(default)]
    pub control_rpc_enabled: bool,
    /// Listen address for the silent-drop encrypted Noise_IKpsk2 control channel (defaults to 127.0.0.1:8081).
    #[serde(default = "default_control_rpc_address")]
    pub control_rpc_address: String,
    /// Require self-hosted ALTCHA Proof-of-Work verification on WebUI sign-in to deter bots.
    #[serde(default = "default_web_admin_altcha_enabled")]
    pub web_admin_altcha_enabled: bool,
    /// Upper search bound for ALTCHA SHA-256 Proof-of-Work challenges (5,000..=500,000).
    #[serde(default = "default_web_admin_altcha_max_number")]
    pub web_admin_altcha_max_number: u64,
    /// All Stars Pass acquisition policy: `free_auto` or `in_game_exchange`.
    #[serde(default)]
    pub subscription_mode: SubscriptionMode,
    /// Gold cost for a 30-day All Stars Pass + Pass Scouting Ticket in Gold Exchange (#1200).
    #[serde(default = "default_subscription_gold_price")]
    pub subscription_gold_price: i32,
    /// Member Coin cost for a 30-day All Stars Pass renewal + Pass Ticket in Member Coin Exchange (#40001).
    #[serde(default = "default_subscription_coin_price")]
    pub subscription_coin_price: i32,
    #[serde(default)]
    pub adb: crate::adb::AdbConfig,
    /// Whether the guided GUI Setup Wizard has been completed.
    #[serde(default)]
    pub setup_completed: bool,
    /// Explicit user opt-in acknowledging non-monetization and sole legal responsibility for EOS copyright compliance.
    #[serde(default)]
    pub setup_non_monetization_agreed: bool,
    /// UTC timestamp when the non-monetization agreement was accepted.
    #[serde(default)]
    pub setup_non_monetization_agreed_at: String,
    /// Explicit user opt-in acknowledging Android SDK and personal APK modification legal terms.
    #[serde(default)]
    pub setup_android_terms_agreed: bool,
    /// UTC timestamp when Android SDK legal terms were accepted.
    #[serde(default)]
    pub setup_android_terms_agreed_at: String,
    /// Persisted GUI skin preference: "light", "dark", or "" (follow default).
    #[serde(default)]
    pub gui_theme: String,
    /// Preferred data source resolution mode selected in Setup Wizard.
    #[serde(default)]
    pub preferred_data_mode: Option<crate::resolver::DataSourceMode>,
    /// Explicit directory and file overrides configured in Setup Wizard.
    #[serde(default)]
    pub paths: ExplicitPathsConfig,
}

fn default_server_address() -> String {
    "0.0.0.0:8080".to_string()
}
fn default_cdn_server() -> String {
    DEFAULT_CDN_URL.to_string()
}
fn default_cdn_fallback_url() -> String {
    DEFAULT_CDN_URL.to_string()
}
fn default_cdn_partial_file_capability() -> String {
    "nothing".to_string()
}
fn default_tap_bond_gain() -> i32 {
    20
}
fn default_auto_judge_type() -> i32 {
    crate::enums::JUDGE_TYPE_GREAT
}
fn default_tutorial() -> bool {
    true
}
fn default_login_bonus_second() -> i32 {
    crate::enums::HOUR_SECOND_COUNT * 4
}
fn default_timezone() -> String {
    "Asia/Tokyo".to_string()
}
fn default_content_amount() -> i32 {
    10_000_000
}
fn default_mission_multiplier() -> i32 {
    1
}
fn default_resource_config_type() -> String {
    "comfortable".to_string()
}
fn default_event_auto_scheduler_period() -> String {
    "7_days".to_string()
}
fn default_maintenance_url() -> String {
    "http://127.0.0.1:8080/webui/admin/".to_string()
}
fn default_telemetry_mode() -> String {
    "sink".to_string()
}
fn default_crash_retention_days() -> i32 {
    14
}
fn default_server_notice_version() -> i32 {
    1
}
fn default_server_notice_title() -> String {
    "Server Notice".to_string()
}
fn default_server_run_mode() -> String {
    "auto".to_string()
}
fn default_control_rpc_address() -> String {
    "127.0.0.1:8081".to_string()
}
fn default_web_admin_altcha_enabled() -> bool {
    true
}
fn default_web_admin_altcha_max_number() -> u64 {
    crate::altcha::DEFAULT_ALTCHA_MAX_NUMBER
}
fn default_subscription_gold_price() -> i32 {
    DEFAULT_SUBSCRIPTION_GOLD_PRICE
}
fn default_subscription_coin_price() -> i32 {
    DEFAULT_SUBSCRIPTION_COIN_PRICE
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            server_address: default_server_address(),
            cdn_server: default_cdn_server(),
            cdn_partial_file_capability: default_cdn_partial_file_capability(),
            local_cdn_path: String::new(),
            cdn_fallback_enabled: false,
            cdn_fallback_url: default_cdn_fallback_url(),
            admin_username: String::new(),
            admin_password: String::new(),
            tap_bond_gain: default_tap_bond_gain(),
            auto_judge_type: default_auto_judge_type(),
            tutorial: default_tutorial(),
            login_bonus_second: default_login_bonus_second(),
            timezone: default_timezone(),
            default_content_amount: default_content_amount(),
            mission_multiplier: default_mission_multiplier(),
            resource_config_type: default_resource_config_type(),
            event_auto_scheduler_period: default_event_auto_scheduler_period(),
            maintenance_url: default_maintenance_url(),
            region_init_mode: crate::resolver::RegionInitMode::All,
            telemetry_mode: default_telemetry_mode(),
            crash_retention_days: default_crash_retention_days(),
            server_notice_enabled: false,
            server_notice_version: default_server_notice_version(),
            server_notice_title: default_server_notice_title(),
            server_notice_message: String::new(),
            server_run_mode: default_server_run_mode(),
            web_admin_enabled: false,
            control_rpc_enabled: false,
            control_rpc_address: default_control_rpc_address(),
            web_admin_altcha_enabled: default_web_admin_altcha_enabled(),
            web_admin_altcha_max_number: default_web_admin_altcha_max_number(),
            subscription_mode: SubscriptionMode::default(),
            subscription_gold_price: default_subscription_gold_price(),
            subscription_coin_price: default_subscription_coin_price(),
            adb: crate::adb::AdbConfig::default(),
            setup_completed: false,
            setup_non_monetization_agreed: false,
            setup_non_monetization_agreed_at: String::new(),
            setup_android_terms_agreed: false,
            setup_android_terms_agreed_at: String::new(),
            gui_theme: String::new(),
            preferred_data_mode: None,
            paths: ExplicitPathsConfig::default(),
        }
    }
}

impl RuntimeConfig {
    pub fn load_or_create(path: &Path) -> Result<Self> {
        if !path.exists() {
            let cfg = Self::default();
            cfg.save(path)?;
            info!(path = %path.display(), "Created default runtime config");
            return Ok(cfg);
        }

        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read config file {}", path.display()))?;
        let cfg: Self = serde_json::from_str(&raw)
            .with_context(|| format!("invalid JSON in config file {}", path.display()))?;
        Ok(cfg)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let serialized = serde_json::to_string_pretty(self)?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, serialized)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn parse_timezone(&self) -> Result<Tz> {
        self.timezone
            .parse::<Tz>()
            .map_err(|e| anyhow::anyhow!("invalid timezone '{}': {}", self.timezone, e))
    }

    pub fn resource_config(&self) -> ResourceConfig {
        ResourceConfig::from_name(&self.resource_config_type)
    }

    /// True when the primary CDN setting points to this local server rather than an external mirror.
    pub fn is_local_cdn(&self) -> bool {
        let trimmed = self.cdn_server.trim();
        trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("idolfestive")
            || trimmed.eq_ignore_ascii_case("idolfestive_tls")
    }

    /// Returns the normalized external failsafe CDN base URL (without trailing slash) when enabled
    /// and configured with an `http://` or `https://` URL.
    pub fn resolved_fallback_cdn_url(&self) -> Option<String> {
        if !self.cdn_fallback_enabled {
            return None;
        }
        let trimmed = self.cdn_fallback_url.trim().trim_end_matches('/');
        if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            Some(trimmed.to_string())
        } else {
            None
        }
    }

    /// True only when Web Admin credentials have been initialized with a valid Argon2id hash.
    pub fn is_web_admin_configured(&self) -> bool {
        crate::web_auth::is_argon2id_hash(&self.admin_password)
    }

    pub fn effective_admin_username(&self) -> &str {
        let trimmed = self.admin_username.trim();
        if trimmed.is_empty() {
            crate::web_auth::DEFAULT_ADMIN_USERNAME
        } else {
            trimmed
        }
    }

    pub fn set_web_admin_credentials(&mut self, username: &str, new_password: &str) -> Result<()> {
        let clean_user = crate::web_auth::validate_web_admin_credentials(username, new_password)?;
        let hash = crate::web_auth::hash_password_argon2id(new_password)?;
        self.admin_username = clean_user;
        self.admin_password = hash;
        Ok(())
    }

    pub fn verify_web_admin_credentials(&self, username: &str, password: &str) -> bool {
        if !self.is_web_admin_configured() {
            return false;
        }
        let expected_user = self.effective_admin_username();
        let user_ok = crate::web_auth::constant_time_eq(
            username.trim().as_bytes(),
            expected_user.as_bytes(),
        );
        let pass_ok = crate::web_auth::verify_argon2id_password(password, &self.admin_password);
        user_ok && pass_ok
    }

    pub fn clear_web_admin_credentials(&mut self) {
        self.admin_username.clear();
        self.admin_password.clear();
    }

    pub fn is_crash_collection_enabled(&self) -> bool {
        self.telemetry_mode.trim().eq_ignore_ascii_case("collect")
    }

    /// Reads an existing config file without creating or mutating it.
    pub fn load_existing(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read config file {}", path.display()))?;
        let cfg: Self = serde_json::from_str(&raw)
            .with_context(|| format!("invalid JSON in config file {}", path.display()))?;
        Ok(cfg)
    }

    pub fn normalized_gui_theme(&self) -> Option<&'static str> {
        match self.gui_theme.trim().to_ascii_lowercase().as_str() {
            "dark" => Some("dark"),
            "light" => Some("light"),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResourceConfig {
    pub consume_lp: bool,
    pub consume_ap: bool,
    pub consume_gacha_currency: bool,
    pub consume_navi_tap: bool,
    pub consume_daily_live_limit: bool,
    pub consume_skip_ticket: bool,
    pub consume_practice_items: bool,
    pub consume_exchange_currency: bool,
    pub consume_member_cheer_item: bool,
    pub consume_misc_items: bool,
}

impl ResourceConfig {
    pub fn from_name(name: &str) -> Self {
        match name {
            "free" => Self {
                consume_lp: false,
                consume_ap: false,
                consume_gacha_currency: false,
                consume_navi_tap: false,
                consume_daily_live_limit: false,
                consume_skip_ticket: false,
                consume_practice_items: false,
                consume_exchange_currency: false,
                consume_member_cheer_item: false,
                consume_misc_items: false,
            },
            "original" => Self {
                consume_lp: true,
                consume_ap: true,
                consume_gacha_currency: true,
                consume_navi_tap: true,
                consume_daily_live_limit: true,
                consume_skip_ticket: true,
                consume_practice_items: true,
                consume_exchange_currency: true,
                consume_member_cheer_item: true,
                consume_misc_items: true,
            },
            _ => Self {
                consume_lp: false,
                consume_ap: false,
                consume_gacha_currency: false,
                consume_navi_tap: false,
                consume_daily_live_limit: false,
                consume_skip_ticket: true,
                consume_practice_items: true,
                consume_exchange_currency: true,
                consume_member_cheer_item: true,
                consume_misc_items: true,
            },
        }
    }
}
