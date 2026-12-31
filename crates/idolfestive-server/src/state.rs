use idolfestive_clientdb::{AssetIndex, LocalCdnStore, RegionSyncReport};
use idolfestive_core::{
    AltchaChallenge, AltchaError, AltchaService, DEFAULT_ALTCHA_TTL_SECS, HttpRequestLog,
    PhaseReport, RegionInitMode, ResolvedPaths, RsaKeys, RuntimeConfig, constant_time_eq,
    generate_random_token_hex,
};
use idolfestive_gamedata::{LocaleRegistry, ServerStateStore};
use idolfestive_userdata::UserDataStore;
use parking_lot::{Mutex, RwLock};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

pub const WEB_SESSION_COOKIE_NAME: &str = "idolfestive_admin_session";
pub const WEB_SESSION_TTL: Duration = Duration::from_secs(12 * 60 * 60);
pub const LOGIN_MAX_FAILURES: u32 = 5;
pub const LOGIN_LOCKOUT_DURATION: Duration = Duration::from_secs(60);
pub const TAKEOVER_MAX_FAILURES: u32 = 5;
pub const TAKEOVER_LOCKOUT_DURATION: Duration = Duration::from_secs(120);

#[derive(Debug, Clone)]
struct WebAdminSession {
    username: String,
    password_hash_snapshot: String,
    expires_at: Instant,
}

#[derive(Debug, Clone)]
struct LoginFailureTracker {
    failures: u32,
    locked_until: Option<Instant>,
}

#[derive(Default)]
pub struct WebAuthRuntime {
    sessions: Mutex<HashMap<String, WebAdminSession>>,
    failures_by_ip: Mutex<HashMap<String, LoginFailureTracker>>,
    takeover_failures: Mutex<HashMap<String, LoginFailureTracker>>,
    altcha: AltchaService,
}

impl WebAuthRuntime {
    pub fn create_altcha_challenge(&self, max_number: u64) -> AltchaChallenge {
        self.altcha
            .create_challenge(max_number, DEFAULT_ALTCHA_TTL_SECS)
    }

    pub fn verify_altcha_payload(&self, payload_b64: &str) -> Result<(), AltchaError> {
        self.altcha.verify_payload_base64(payload_b64)
    }
    pub fn check_rate_limit(&self, client_key: &str) -> Option<u64> {
        let mut guard = self.failures_by_ip.lock();
        let now = Instant::now();
        if let Some(entry) = guard.get_mut(client_key) {
            if let Some(until) = entry.locked_until {
                if until > now {
                    return Some((until - now).as_secs().max(1));
                }
                entry.failures = 0;
                entry.locked_until = None;
            }
        }
        None
    }

    pub fn record_failure(&self, client_key: &str) -> Option<u64> {
        let mut guard = self.failures_by_ip.lock();
        let entry = guard
            .entry(client_key.to_string())
            .or_insert(LoginFailureTracker {
                failures: 0,
                locked_until: None,
            });
        entry.failures = entry.failures.saturating_add(1);
        if entry.failures >= LOGIN_MAX_FAILURES {
            entry.locked_until = Some(Instant::now() + LOGIN_LOCKOUT_DURATION);
            return Some(LOGIN_LOCKOUT_DURATION.as_secs());
        }
        None
    }

    pub fn clear_failures(&self, client_key: &str) {
        self.failures_by_ip.lock().remove(client_key);
    }

    /// Security best practice: rate-limit `/takeOver/*` failures per IP and target account ID
    /// to prevent online brute-forcing of transfer passwords over the public `startup_key`.
    pub fn check_takeover_rate_limit(&self, key: &str) -> Option<u64> {
        let mut guard = self.takeover_failures.lock();
        let now = Instant::now();
        if let Some(entry) = guard.get_mut(key)
            && let Some(until) = entry.locked_until
        {
            if until > now {
                return Some((until - now).as_secs().max(1));
            }
            entry.failures = 0;
            entry.locked_until = None;
        }
        None
    }

    pub fn record_takeover_failure(&self, key: &str) -> Option<u64> {
        let mut guard = self.takeover_failures.lock();
        let entry = guard
            .entry(key.to_string())
            .or_insert(LoginFailureTracker {
                failures: 0,
                locked_until: None,
            });
        entry.failures = entry.failures.saturating_add(1);
        if entry.failures >= TAKEOVER_MAX_FAILURES {
            entry.locked_until = Some(Instant::now() + TAKEOVER_LOCKOUT_DURATION);
            return Some(TAKEOVER_LOCKOUT_DURATION.as_secs());
        }
        None
    }

    pub fn clear_takeover_failures(&self, key: &str) {
        self.takeover_failures.lock().remove(key);
    }

    pub fn create_session(&self, username: String, password_hash_snapshot: String) -> String {
        let token = generate_random_token_hex(32);
        let now = Instant::now();
        let mut guard = self.sessions.lock();
        guard.retain(|_, s| s.expires_at > now);
        guard.insert(
            token.clone(),
            WebAdminSession {
                username,
                password_hash_snapshot,
                expires_at: now + WEB_SESSION_TTL,
            },
        );
        token
    }

    pub fn validate_session(&self, token: &str, active_hash: &str) -> Option<String> {
        let now = Instant::now();
        let mut guard = self.sessions.lock();
        let session = guard.get(token)?;
        if session.expires_at <= now
            || !constant_time_eq(
                session.password_hash_snapshot.as_bytes(),
                active_hash.as_bytes(),
            )
        {
            guard.remove(token);
            return None;
        }
        Some(session.username.clone())
    }

    pub fn revoke_session(&self, token: &str) {
        self.sessions.lock().remove(token);
    }

    pub fn revoke_all_sessions(&self) {
        self.sessions.lock().clear();
    }
}

pub struct AppState {
    pub started_at: Instant,
    pub region_init_mode: RegionInitMode,
    pub paths: Arc<ResolvedPaths>,
    pub config: RwLock<RuntimeConfig>,
    pub config_mtime: Mutex<Option<SystemTime>>,
    pub rsa: Arc<RsaKeys>,
    pub locales: Arc<LocaleRegistry>,
    pub asset_index: Arc<AssetIndex>,
    pub local_cdn: Arc<LocalCdnStore>,
    pub userdata: Arc<UserDataStore>,
    pub serverstate: Arc<ServerStateStore>,
    pub region_reports: HashMap<String, RegionSyncReport>,
    pub startup_phases: Vec<PhaseReport>,
    pub http_log: Arc<HttpRequestLog>,
    pub http_client: reqwest::Client,
    pub web_auth: Arc<WebAuthRuntime>,
    pub local_ipc_token: String,
    pub run_mode: String,
    pub shutdown_notify: Arc<tokio::sync::Notify>,
}

impl AppState {
    /// Hot-reloads runtime configuration from `config.json` whenever its file mtime changes
    /// (for example when saved from the Desktop GUI or CLI), so Pass mode, pricing, resource
    /// policy, notices, and Web Admin credentials take effect immediately without restart.
    pub fn sync_runtime_config_from_disk(&self) {
        let disk_mtime = std::fs::metadata(&self.paths.config_json)
            .and_then(|m| m.modified())
            .ok();
        {
            let guard = self.config_mtime.lock();
            if *guard == disk_mtime {
                return;
            }
        }
        let Ok(disk_cfg) = RuntimeConfig::load_or_create(&self.paths.config_json) else {
            return;
        };
        let mut cfg = self.config.write();
        let creds_changed = cfg.admin_password != disk_cfg.admin_password
            || cfg.admin_username != disk_cfg.admin_username;
        *cfg = disk_cfg;
        drop(cfg);
        *self.config_mtime.lock() = disk_mtime;
        if creds_changed {
            self.web_auth.revoke_all_sessions();
        }
    }

    /// Refreshes Web Admin credentials from `config.json` on disk so passwords set or reset
    /// through the CLI or desktop GUI take effect immediately without restarting `idolfestive`.
    pub fn sync_web_admin_from_disk(&self) {
        self.sync_runtime_config_from_disk();
    }

    pub fn verify_local_ipc_token(&self, presented: Option<&str>) -> bool {
        let Some(token) = presented else {
            return false;
        };
        constant_time_eq(token.trim().as_bytes(), self.local_ipc_token.as_bytes())
    }
}
