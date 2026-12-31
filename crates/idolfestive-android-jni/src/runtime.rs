use anyhow::{Context, Result, bail};
use chrono::Utc;
use idolfestive_core::{DataSourceMode, MemorySnapshot, RegionInitMode, RuntimeConfig, RuntimeEnvironment};
use idolfestive_server::state::AppState;
use idolfestive_server::{ServerOptions, run_server};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::Notify;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmbeddedServerStatus {
    pub state: String,
    pub runtime: String,
    pub workspace_root: String,
    pub bind_address: String,
    pub region_mode: String,
    pub started_at_unix: Option<i64>,
    pub rss_mib: Option<f64>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalServerProbe {
    pub detected: bool,
    pub base_url: String,
    pub runtime: Option<String>,
    pub version: Option<String>,
    pub region_mode: Option<String>,
    pub bind: Option<String>,
    pub rsa_xml_sha1: Option<String>,
    pub pid: Option<u32>,
    pub uptime_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemotePublicKey {
    pub sha1: String,
    pub pem: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StartServerRequest {
    pub workspace_root: String,
    #[serde(default)]
    pub bind_address: Option<String>,
    #[serde(default)]
    pub region_mode: Option<String>,
    #[serde(default)]
    pub data_mode: Option<String>,
}

struct RunningServerSlot {
    shutdown: Arc<Notify>,
    thread: Option<std::thread::JoinHandle<()>>,
}

struct SharedStatusInner {
    state: String,
    workspace_root: String,
    bind_address: String,
    region_mode: String,
    started_at_unix: Option<i64>,
    last_error: Option<String>,
}

struct GlobalManager {
    slot: Mutex<Option<RunningServerSlot>>,
    status: Arc<Mutex<SharedStatusInner>>,
    live_state: Arc<RwLock<Option<Arc<AppState>>>>,
}

static MANAGER: OnceLock<GlobalManager> = OnceLock::new();

fn manager() -> &'static GlobalManager {
    MANAGER.get_or_init(|| GlobalManager {
        slot: Mutex::new(None),
        status: Arc::new(Mutex::new(SharedStatusInner {
            state: "stopped".to_string(),
            workspace_root: String::new(),
            bind_address: "127.0.0.1:8080".to_string(),
            region_mode: "en".to_string(),
            started_at_unix: None,
            last_error: None,
        })),
        live_state: Arc::new(RwLock::new(None)),
    })
}

/// Returns the live embedded `AppState` when the Android Standalone Server is running.
pub fn live_app_state() -> Option<Arc<AppState>> {
    manager().live_state.read().clone()
}

pub fn get_server_status() -> EmbeddedServerStatus {
    let s = manager().status.lock();
    EmbeddedServerStatus {
        state: s.state.clone(),
        runtime: RuntimeEnvironment::detect().api_name().to_string(),
        workspace_root: s.workspace_root.clone(),
        bind_address: s.bind_address.clone(),
        region_mode: s.region_mode.clone(),
        started_at_unix: s.started_at_unix,
        rss_mib: MemorySnapshot::current().map(|m| m.rss_mib()),
        last_error: s.last_error.clone(),
    }
}

pub fn start_embedded_server(req: StartServerRequest) -> Result<EmbeddedServerStatus> {
    let mgr = manager();
    let mut slot_guard = mgr.slot.lock();
    if slot_guard.is_some() {
        drop(slot_guard);
        return Ok(get_server_status());
    }

    let workspace = PathBuf::from(req.workspace_root.trim());
    if req.workspace_root.trim().is_empty() {
        bail!("workspace_root is required");
    }
    // Release any cached offline locale registry before loading live server state to save RAM.
    crate::local_admin::clear_offline_locales_cache();
    // Enforce APK policy: browser Web Dashboard is never enabled in Android Standalone Mode.
    let cfg_path = workspace.join("config.json");
    if let Ok(mut cfg) = RuntimeConfig::load_or_create(&cfg_path)
        && cfg.web_admin_enabled
    {
        cfg.web_admin_enabled = false;
        let _ = cfg.save(&cfg_path);
    }
    let region_mode = match req.region_mode.as_deref().map(str::trim) {
        Some(raw) if !raw.is_empty() => raw.parse::<RegionInitMode>()?,
        _ => RegionInitMode::EnOnly,
    };
    let data_mode = match req.data_mode.as_deref().map(str::trim) {
        Some(raw) if !raw.is_empty() => raw.parse::<DataSourceMode>()?,
        _ => DataSourceMode::RealStatic,
    };
    let bind_display = req
        .bind_address
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "127.0.0.1:8080".to_string());

    {
        let mut st = mgr.status.lock();
        st.state = "starting".to_string();
        st.workspace_root = workspace.display().to_string();
        st.bind_address = bind_display.clone();
        st.region_mode = region_mode.to_string();
        st.started_at_unix = Some(Utc::now().timestamp());
        st.last_error = None;
    }

    let shutdown = Arc::new(Notify::new());
    let shutdown_bg = shutdown.clone();
    let status_bg = mgr.status.clone();

    let opts = ServerOptions {
        data_mode,
        region_mode: Some(region_mode),
        workspace_root: workspace,
        reference_root: None,
        bind: Some(bind_display),
        check: false,
        json_report: false,
        rebuild_assets: false,
        reset_server: false,
        allow_ref_write: false,
        daemon_worker: false,
        external_shutdown: Some(shutdown_bg),
        state_slot: Some(mgr.live_state.clone()),
    };

    let thread = std::thread::Builder::new()
        .name("idolfestive-android-server".to_string())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(err) => {
                    let mut st = status_bg.lock();
                    st.state = "failed".to_string();
                    st.last_error = Some(format!("failed creating tokio runtime: {}", err));
                    return;
                }
            };
            {
                let mut st = status_bg.lock();
                if st.state == "starting" {
                    st.state = "running".to_string();
                }
            }
            let result = rt.block_on(run_server(opts));
            let mut st = status_bg.lock();
            match result {
                Ok(()) => {
                    st.state = "stopped".to_string();
                    st.started_at_unix = None;
                }
                Err(err) => {
                    st.state = "failed".to_string();
                    st.started_at_unix = None;
                    st.last_error = Some(format!("{:#}", err));
                }
            }
            // Clear active slot once thread exits cleanly.
            let _ = manager().slot.try_lock().map(|mut g| {
                if g.as_ref().is_some_and(|s| s.thread.is_none()) {
                    *g = None;
                }
            });
        })
        .context("failed spawning embedded server thread")?;

    *slot_guard = Some(RunningServerSlot {
        shutdown,
        thread: Some(thread),
    });
    drop(slot_guard);
    Ok(get_server_status())
}

pub fn stop_embedded_server() -> EmbeddedServerStatus {
    let mgr = manager();
    let taken = mgr.slot.lock().take();
    if let Some(mut slot) = taken {
        slot.shutdown.notify_waiters();
        if let Some(handle) = slot.thread.take() {
            let _ = handle.join();
        }
    }
    {
        let mut st = mgr.status.lock();
        if st.state != "failed" {
            st.state = "stopped".to_string();
        }
        st.started_at_unix = None;
    }
    get_server_status()
}

/// Probes `http://127.0.0.1:<port>/api/ping` to detect an already-running external
/// `idolfestive` server (such as Termux) so the Android APK can switch to Companion Mode.
pub fn probe_external_server(port: u16) -> ExternalServerProbe {
    let base_url = format!("http://127.0.0.1:{}", port);
    let url = format!("{}/api/ping", base_url);
    let empty = ExternalServerProbe {
        detected: false,
        base_url: base_url.clone(),
        runtime: None,
        version: None,
        region_mode: None,
        bind: None,
        rsa_xml_sha1: None,
        pid: None,
        uptime_secs: None,
    };

    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return empty;
    };

    rt.block_on(async move {
        let Ok(client) = reqwest::Client::builder()
            .timeout(Duration::from_millis(500))
            .connect_timeout(Duration::from_millis(350))
            .build()
        else {
            return empty;
        };
        let Ok(resp) = client.get(&url).send().await else {
            return empty;
        };
        if !resp.status().is_success() {
            return empty;
        }
        let Ok(bytes) = resp.bytes().await else {
            return empty;
        };
        let Ok(json) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            return empty;
        };
        if json.get("service").and_then(|v| v.as_str()) != Some("idolfestive") {
            return empty;
        }
        ExternalServerProbe {
            detected: true,
            base_url,
            runtime: json
                .get("runtime")
                .and_then(|v| v.as_str())
                .map(ToOwned::to_owned),
            version: json
                .get("version")
                .and_then(|v| v.as_str())
                .map(ToOwned::to_owned),
            region_mode: json
                .get("region_mode")
                .and_then(|v| v.as_str())
                .map(ToOwned::to_owned),
            bind: json
                .get("bind")
                .and_then(|v| v.as_str())
                .map(ToOwned::to_owned),
            rsa_xml_sha1: json
                .get("rsa_xml_sha1")
                .and_then(|v| v.as_str())
                .map(ToOwned::to_owned),
            pid: json.get("pid").and_then(|v| v.as_u64()).map(|n| n as u32),
            uptime_secs: json.get("uptime_secs").and_then(|v| v.as_u64()),
        }
    })
}

/// Fetches the read-only RSA public key from a live local `idolfestive` server (e.g. Termux)
/// so the on-device APK patcher can patch SIFAS against Termux without crossing sandboxes.
pub fn fetch_remote_public_key(base_url: &str) -> Result<RemotePublicKey> {
    let trimmed = base_url.trim().trim_end_matches('/');
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        bail!("invalid server base_url '{}'", base_url);
    }
    let url = format!("{}/api/public-key", trimmed);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(async move {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .connect_timeout(Duration::from_secs(2))
            .build()?;
        let resp = client.get(&url).send().await?;
        if !resp.status().is_success() {
            bail!("public-key endpoint returned HTTP {}", resp.status());
        }
        let bytes = resp.bytes().await?;
        let json: serde_json::Value = serde_json::from_slice(&bytes)?;
        if json.get("service").and_then(|v| v.as_str()) != Some("idolfestive") {
            bail!("remote endpoint is not an idolfestive server");
        }
        let sha1 = json
            .get("sha1")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let pem = json
            .get("pem")
            .and_then(|v| v.as_str())
            .context("missing pem field in /api/public-key response")?
            .to_string();
        Ok(RemotePublicKey { sha1, pem })
    })
}
