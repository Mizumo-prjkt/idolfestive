pub mod billing_api;
pub mod control_listener;
pub mod klab_api;
pub mod lan_beacon;
pub mod state;
pub mod static_cdn;
pub mod telemetry;
pub mod webui;

use anyhow::{Context, Result};
use axum::Router;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use idolfestive_clientdb::{AssetIndex, LocalCdnStore, sync_all_regions_for};
use idolfestive_core::{
    DaemonRuntimeInfo, DataSourceMode, HttpRequestLog, MemorySnapshot, PhaseTimer, RegionInitMode,
    ResolvedPaths, RsaKeys, RuntimeConfig, generate_random_token_hex, server_log_path,
    write_local_ipc_token, write_runtime_info,
};
use idolfestive_gamedata::{LocaleRegistry, ServerStateStore};
use idolfestive_userdata::UserDataStore;
use parking_lot::RwLock;
use std::collections::HashMap;
use std::fs;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use tokio::net::TcpListener;
use tracing::{info, warn};

use crate::state::{AppState, WebAuthRuntime};

/// Programmatic configuration for running `idolfestive` either as a CLI/Termux binary
/// or embedded inside a future standalone Android server library.
#[derive(Clone)]
pub struct ServerOptions {
    pub data_mode: DataSourceMode,
    pub region_mode: Option<RegionInitMode>,
    pub workspace_root: PathBuf,
    pub reference_root: Option<PathBuf>,
    pub bind: Option<String>,
    pub check: bool,
    pub json_report: bool,
    pub rebuild_assets: bool,
    pub reset_server: bool,
    pub allow_ref_write: bool,
    pub daemon_worker: bool,
    pub external_shutdown: Option<Arc<tokio::sync::Notify>>,
    pub state_slot: Option<Arc<RwLock<Option<Arc<AppState>>>>>,
}

impl std::fmt::Debug for ServerOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerOptions")
            .field("data_mode", &self.data_mode)
            .field("region_mode", &self.region_mode)
            .field("workspace_root", &self.workspace_root)
            .field("bind", &self.bind)
            .field("daemon_worker", &self.daemon_worker)
            .field("has_state_slot", &self.state_slot.is_some())
            .finish()
    }
}

impl Default for ServerOptions {
    fn default() -> Self {
        Self {
            data_mode: DataSourceMode::RealStatic,
            region_mode: None,
            workspace_root: PathBuf::from("."),
            reference_root: None,
            bind: None,
            check: false,
            json_report: false,
            rebuild_assets: false,
            reset_server: false,
            allow_ref_write: false,
            daemon_worker: false,
            external_shutdown: None,
            state_slot: None,
        }
    }
}

pub async fn run_server(opts: ServerOptions) -> Result<()> {
    #[cfg(unix)]
    if opts.daemon_worker {
        // Ignore SIGHUP in detached daemon worker mode so closing the launching terminal does not kill it.
        tokio::spawn(async {
            if let Ok(mut hup) =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())
            {
                while hup.recv().await.is_some() {}
            }
        });
    }

    let boot_start = Instant::now();
    let mut phases = Vec::new();

    let t_resolve = PhaseTimer::start("data_source_resolve");
    let paths = Arc::new(ResolvedPaths::resolve(
        &opts.workspace_root,
        opts.reference_root.as_deref(),
        opts.data_mode,
    )?);
    paths.log_verbose_report();
    phases.push(t_resolve.finish(format!("effective_mode={}", paths.effective_mode)));

    fs::create_dir_all(&paths.backup_dir)?;

    let t_cfg = PhaseTimer::start("config_and_keys");
    let config = RuntimeConfig::load_or_create(&paths.config_json)?;
    let region_mode = opts.region_mode.unwrap_or(config.region_init_mode);
    let _tz = config.parse_timezone()?;

    let bind_addr_str = opts
        .bind
        .clone()
        .unwrap_or_else(|| config.server_address.clone());
    let bind_addr: SocketAddr = bind_addr_str
        .parse()
        .with_context(|| format!("invalid bind address '{}'", bind_addr_str))?;
    if !opts.check {
        // Fail fast if the port is already occupied instead of spending ~9s loading DBs first.
        let probe = TcpListener::bind(bind_addr)
            .await
            .with_context(|| format!("failed to bind {} (port may already be in use)", bind_addr))?;
        drop(probe);
    }

    let rsa = Arc::new(RsaKeys::load(
        &paths.private_key_pem.canonical_path,
        &paths.public_key_pem.canonical_path,
    )?);
    phases.push(t_cfg.finish(format!(
        "addr={} tz={} resource={} region_mode={}",
        config.server_address, config.timezone, config.resource_config_type, region_mode
    )));

    let t_clientdb = PhaseTimer::start("clientdb_verify");
    let region_reports = sync_all_regions_for(&paths, opts.allow_ref_write, region_mode)?;
    let region_versions: HashMap<String, String> = region_reports
        .iter()
        .map(|(k, v)| (k.clone(), v.master_version.clone()))
        .collect();
    phases.push(t_clientdb.finish(format!(
        "region_mode={} regions={:?}",
        region_mode, region_versions
    )));

    let t_locales = PhaseTimer::start("gamedata_and_locales");
    let locales = Arc::new(LocaleRegistry::load_for(
        &paths,
        &region_versions,
        opts.rebuild_assets,
        region_mode,
    )?);
    phases.push(t_locales.finish(format!(
        "region_mode={} locales={:?}",
        region_mode,
        locales.locales.keys().collect::<Vec<_>>()
    )));

    let t_assets = PhaseTimer::start("asset_index");
    let asset_index = Arc::new(AssetIndex::load_from_paths_for(&paths, region_mode)?);
    phases.push(t_assets.finish(format!(
        "region_mode={} metapacks={} packs={}",
        region_mode,
        asset_index.metapacks.len(),
        asset_index.packs.len()
    )));

    let t_local_cdn = PhaseTimer::start("local_cdn_index");
    let local_cdn = Arc::new(LocalCdnStore::discover(&paths, Some(&config.local_cdn_path)));
    phases.push(t_local_cdn.finish(format!(
        "tars={} dirs={} entries={}",
        local_cdn.tar_archives.len(),
        local_cdn.unpacked_roots.len(),
        local_cdn.entry_count()
    )));

    let t_stores = PhaseTimer::start("userdata_and_serverstate");
    let userdata = Arc::new(UserDataStore::open(&paths.userdata_db)?);
    let serverstate = Arc::new(ServerStateStore::open(
        &paths.serverstate_db,
        opts.reset_server,
    )?);
    phases.push(t_stores.finish(format!(
        "users={} scheduled_tasks={}",
        userdata.user_count()?,
        serverstate.scheduled_tasks()?.len()
    )));

    let total_ms = boot_start.elapsed().as_secs_f64() * 1000.0;
    if let Some(mem) = MemorySnapshot::current() {
        info!(
            total_boot_ms = format!("{:.2}", total_ms),
            rss_mib = format!("{:.2}", mem.rss_mib()),
            hwm_mib = format!("{:.2}", mem.hwm_mib()),
            "IdolFestive bootstrap complete"
        );
    } else {
        info!(
            total_boot_ms = format!("{:.2}", total_ms),
            "IdolFestive bootstrap complete"
        );
    }

    let offline_readiness =
        local_cdn.evaluate_offline_readiness(&paths, &config, Some(&asset_index), true);

    if opts.check {
        let _router_check = build_merged_router();
        if opts.json_report {
            let report = serde_json::json!({
                "status": "ok",
                "total_boot_ms": total_ms,
                "memory": MemorySnapshot::current(),
                "effective_mode": paths.effective_mode,
                "region_init_mode": region_mode,
                "offline_readiness": offline_readiness,
                "decisions": paths.decisions,
                "regions": region_reports,
                "phases": phases,
            });
            println!("{}", serde_json::to_string_pretty(&report)?);
        } else {
            info!(
                fully_independent = offline_readiness.fully_independent,
                indexed_assets = offline_readiness.indexed_assets,
                matched_metapacks = ?offline_readiness.matched_metapacks,
                total_metapacks = ?offline_readiness.total_metapacks,
                "Offline independence check summary"
            );
            for reason in &offline_readiness.blocking_reasons {
                warn!("Offline blocker: {}", reason);
            }
            info!("--check verification passed cleanly with zero errors.");
        }
        return Ok(());
    }

    let addr = bind_addr;
    let listener = TcpListener::bind(addr)
        .await
        .with_context(|| format!("failed to bind {}", addr))?;

    let run_mode = if opts.daemon_worker {
        "daemon"
    } else {
        "foreground"
    };
    let runtime_info = DaemonRuntimeInfo {
        pid: std::process::id(),
        bind_address: addr.to_string(),
        mode: run_mode.to_string(),
        data_mode: paths.requested_mode.to_string(),
        region_mode: region_mode.to_string(),
        log_file: server_log_path(&paths.workspace_root).display().to_string(),
        started_at_unix: chrono::Utc::now().timestamp(),
    };
    let _runtime_guard = match write_runtime_info(&paths.workspace_root, &runtime_info) {
        Ok(guard) => Some(guard),
        Err(e) => {
            warn!(error = %e, "Failed writing workspace runtime metadata file");
            None
        }
    };

    let http_log_path = paths.workspace_root.join("runtime_http_log.jsonl");
    let http_log = Arc::new(HttpRequestLog::with_default_capacity(Some(http_log_path)));
    let local_ipc_token = generate_random_token_hex(32);
    if let Err(e) = write_local_ipc_token(&paths.workspace_root, &local_ipc_token) {
        warn!(error = %e, "Failed writing local GUI IPC token file");
    }
    let shutdown_notify = opts
        .external_shutdown
        .unwrap_or_else(|| Arc::new(tokio::sync::Notify::new()));
    let web_admin_configured = config.is_web_admin_configured();
    // Security best practice: constrain outbound CDN client timeouts and block redirects
    // to non-HTTP schemes or loopback/link-local hosts to mitigate SSRF redirect pivots.
    let http_client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .connect_timeout(std::time::Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 2 {
                return attempt.stop();
            }
            let url = attempt.url();
            if !matches!(url.scheme(), "http" | "https") {
                return attempt.error("blocked non-HTTP CDN redirect");
            }
            if let Some(host) = url.host_str() {
                let lower = host.to_ascii_lowercase();
                if lower == "localhost"
                    || lower.ends_with(".localhost")
                    || lower
                        .parse::<std::net::IpAddr>()
                        .ok()
                        .is_some_and(|ip| match ip {
                            std::net::IpAddr::V4(v4) => {
                                v4.is_loopback() || v4.is_unspecified() || v4.is_link_local()
                            }
                            std::net::IpAddr::V6(v6) => v6.is_loopback() || v6.is_unspecified(),
                        })
                {
                    return attempt.error("blocked CDN redirect to local/link-local address");
                }
            }
            attempt.follow()
        }))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    let initial_config_mtime = std::fs::metadata(&paths.config_json)
        .and_then(|m| m.modified())
        .ok();
    let app_state = Arc::new(AppState {
        started_at: boot_start,
        region_init_mode: region_mode,
        paths,
        config: RwLock::new(config),
        config_mtime: parking_lot::Mutex::new(initial_config_mtime),
        rsa,
        locales,
        asset_index,
        local_cdn,
        userdata,
        serverstate,
        region_reports,
        startup_phases: phases,
        http_log,
        http_client,
        web_auth: Arc::new(WebAuthRuntime::default()),
        local_ipc_token,
        run_mode: run_mode.to_string(),
        shutdown_notify: shutdown_notify.clone(),
    });

    struct StateSlotGuard(Option<Arc<RwLock<Option<Arc<AppState>>>>>);
    impl Drop for StateSlotGuard {
        fn drop(&mut self) {
            if let Some(slot) = &self.0 {
                *slot.write() = None;
            }
        }
    }
    if let Some(slot) = &opts.state_slot {
        *slot.write() = Some(app_state.clone());
    }
    let _state_slot_guard = StateSlotGuard(opts.state_slot.clone());

    let beacon_shutdown = shutdown_notify.clone();
    let _beacon_task =
        lan_beacon::spawn_lan_discovery_beacon(app_state.clone(), addr, beacon_shutdown);

    // Background scheduled task runner (`s_scheduled_task`: auto-event rotation & end-of-event payouts).
    let sched_state = app_state.clone();
    let sched_shutdown = shutdown_notify.clone();
    let _scheduler_task = tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(30));
        loop {
            tokio::select! {
                _ = sched_shutdown.notified() => break,
                _ = interval.tick() => {
                    let cfg_snapshot = sched_state.config.read().clone();
                    let locale = sched_state.locales.get(None);
                    let now = chrono::Utc::now().timestamp();
                    if let Err(err) = idolfestive_subsystem::process_due_scheduled_tasks(
                        &sched_state.userdata,
                        &sched_state.serverstate,
                        &locale,
                        &cfg_snapshot,
                        now,
                    ) {
                        warn!(error = %err, "scheduled task tick failed");
                    }
                }
            }
        }
    });

    let control_addr = match control_listener::spawn_control_rpc_listener(
        app_state.clone(),
        shutdown_notify.clone(),
    )
    .await
    {
        Ok(addr_opt) => addr_opt,
        Err(err) => {
            warn!(
                error = %err,
                "Failed starting encrypted Noise_IKpsk2 control RPC listener; continuing without remote control"
            );
            None
        }
    };

    let web_admin_enabled = app_state.config.read().web_admin_enabled;
    let app = build_app_with_state(app_state.clone());

    info!(
        "Listening on http://{} (mode={}, region_mode={})",
        addr, run_mode, region_mode
    );
    if web_admin_enabled {
        info!("Admin WebUI (opt-in): http://{}/webui/admin/", addr);
        info!("User WebUI (opt-in):  http://{}/webui/user/", addr);
        if !web_admin_configured {
            warn!(
                "Web Admin is enabled but credentials are not configured yet. Run 'idolfestive --set-webadmin-password' or use Desktop GUI Settings -> Web Admin Security to set a password."
            );
        }
    } else {
        info!(
            "Browser Web Admin is disabled (default, recommended). Manage locally via Desktop GUI or pair an encrypted Noise_IKpsk2 mobile client."
        );
    }
    if let Some(ctrl_addr) = control_addr {
        info!(
            "Encrypted Control RPC (Noise_IKpsk2 silent-drop): tcp://{}",
            ctrl_addr
        );
    }

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal(shutdown_notify))
    .await?;
    info!("Server shut down cleanly.");
    Ok(())
}

async fn handle_healthz(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    (
        StatusCode::OK,
        axum::Json(serde_json::json!({
            "status": "ok",
            "service": "idolfestive",
            "region_mode": state.region_init_mode.to_string(),
            "rsa_xml_sha1": state.rsa.public_key_xml_sha1(),
            "uptime_secs": state.started_at.elapsed().as_secs(),
        })),
    )
}

async fn handle_api_ping(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let bind_addr = state.config.read().server_address.clone();
    let runtime = idolfestive_core::RuntimeEnvironment::detect().api_name();
    (
        StatusCode::OK,
        axum::Json(serde_json::json!({
            "status": "ok",
            "service": "idolfestive",
            "version": env!("CARGO_PKG_VERSION"),
            "runtime": runtime,
            "run_mode": state.run_mode,
            "region_mode": state.region_init_mode.to_string(),
            "bind": bind_addr,
            "rsa_xml_sha1": state.rsa.public_key_xml_sha1(),
            "pid": std::process::id(),
            "uptime_secs": state.started_at.elapsed().as_secs(),
        })),
    )
}

async fn handle_api_public_key(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let pub_path = &state.paths.public_key_pem.canonical_path;
    match std::fs::read_to_string(pub_path) {
        Ok(pem) => (
            StatusCode::OK,
            axum::Json(serde_json::json!({
                "status": "ok",
                "service": "idolfestive",
                "sha1": state.rsa.public_key_xml_sha1(),
                "pem": pem,
            })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(serde_json::json!({
                "status": "error",
                "error": format!("failed reading server public key: {}", err),
            })),
        ),
    }
}

pub fn build_merged_router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/healthz", get(handle_healthz))
        .route("/api/ping", get(handle_api_ping))
        .route("/api/public-key", get(handle_api_public_key))
        .merge(billing_api::router())
        .merge(klab_api::router())
        .merge(static_cdn::router())
        .merge(telemetry::router())
        .merge(webui::local_ipc_router())
        .merge(webui::router())
}

pub fn build_app_with_state(app_state: Arc<AppState>) -> Router {
    let web_admin_gated = webui::router().layer(middleware::from_fn_with_state(
        app_state.clone(),
        webui::web_admin_opt_in_gate,
    ));

    Router::new()
        .route("/healthz", get(handle_healthz))
        .route("/api/ping", get(handle_api_ping))
        .route("/api/public-key", get(handle_api_public_key))
        .merge(billing_api::router())
        .merge(klab_api::router())
        .merge(static_cdn::router())
        .merge(telemetry::router())
        .merge(webui::local_ipc_router())
        .merge(web_admin_gated)
        .with_state(app_state.clone())
        .layer(middleware::from_fn_with_state(
            app_state,
            http_origin_middleware,
        ))
}

fn header_str(headers: &axum::http::HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned)
}

async fn http_origin_middleware(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    let started = Instant::now();
    let method = req.method().as_str().to_string();
    let path = req.uri().path().to_string();
    let query = req.uri().query().map(ToOwned::to_owned);
    let quiet_poll = path == "/healthz"
        || path == "/api/ping"
        || (path == "/api/http-log" && query.as_deref().is_some_and(|q| q.contains("quiet=1")));

    let remote_addr = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ci| ci.0.to_string())
        .unwrap_or_else(|| "unknown".to_string());
    let headers = req.headers();
    let forwarded_for = header_str(headers, "x-forwarded-for");
    let real_ip = header_str(headers, "x-real-ip");
    let host = header_str(headers, "host");
    let origin = header_str(headers, "origin");
    let referer = header_str(headers, "referer");
    let user_agent = header_str(headers, "user-agent");

    let response = next.run(req).await;
    if !quiet_poll {
        let latency_ms = started.elapsed().as_secs_f64() * 1000.0;
        let status = response.status().as_u16();
        if status == 404 {
            warn!(method = %method, path = %path, query = ?query, "HTTP 404 Not Found");
        }
        state.http_log.record(
            method,
            path,
            query,
            status,
            latency_ms,
            remote_addr,
            forwarded_for,
            real_ip,
            host,
            origin,
            referer,
            user_agent,
        );
    }
    response
}

async fn shutdown_signal(ipc_notify: Arc<tokio::sync::Notify>) {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => warn!("Received Ctrl+C; draining connections"),
        _ = terminate => warn!("Received SIGTERM; draining connections"),
        _ = ipc_notify.notified() => warn!("Received authenticated IPC shutdown request; draining connections"),
    }
}

#[cfg(test)]
mod tests {
    use super::build_merged_router;

    #[test]
    fn full_merged_axum_router_builds_without_route_conflicts() {
        let _app = build_merged_router();
    }
}
