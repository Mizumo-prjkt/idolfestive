use crate::altcha::{BridgeAltchaService, DEFAULT_BRIDGE_ALTCHA_TTL_SECS};
use crate::config::{BridgeConfig, UpstreamEndpoint, normalize_server_url};
use crate::lan_seeker::{LanSeekReport, LanSeekStatus, seek_lan_hosts};
use crate::notify::BridgeNotifier;
use crate::unity_errors::UnityErrorReport;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{OriginalUri, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{any, get, post};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::VecDeque;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::task::JoinSet;

/// Native SIFAS HTTP 403 Caution popup type (`CautionPopupBuilder.OpenCautionRebootPopup`).
const CAUTION_TYPE_RESTRICTION: i32 = 20;
const CAUTION_SCENE_HOME: i32 = 0;
const OFFLINE_TOAST_COOLDOWN: Duration = Duration::from_secs(5);
const LAN_AUTO_SEEK_COOLDOWN: Duration = Duration::from_secs(8);
const BRIDGE_TOKEN_HEADER: &str = "x-bridge-token";
const BRIDGE_ALTCHA_HEADER: &str = "x-bridge-altcha";
const IDOLFESTIVE_BILLING_TOKEN_HEADER: &str = "x-idolfestive-billing-token";
const IDOLFESTIVE_BILLING_USER_HEADER: &str = "x-idolfestive-user-id";
const IDOLFESTIVE_BILLING_LOCALE_HEADER: &str = "x-idolfestive-locale";
const BRIDGE_CSP: &str = "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'";

fn generate_bridge_csrf_token() -> String {
    let mut bytes = [0u8; 32];
    let filled = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut bytes))
        .is_ok();
    if !filled {
        for chunk in bytes.chunks_mut(8) {
            let mut h = RandomState::new().build_hasher();
            h.write_u64(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos() as u64)
                    .unwrap_or(0),
            );
            h.write_u32(std::process::id());
            let v = h.finish().to_le_bytes();
            chunk.copy_from_slice(&v[..chunk.len()]);
        }
    }
    let mut hex = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{:02x}", b);
    }
    hex
}

fn constant_time_eq_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn escape_html_text(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

#[derive(Debug, Clone, Serialize)]
pub struct EndpointProbeResult {
    pub id: String,
    pub name: String,
    pub url: String,
    pub reachable: bool,
    pub latency_ms: Option<f64>,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ActiveUpstream {
    pub endpoint: UpstreamEndpoint,
    pub latency_ms: f64,
    pub connected_since_secs: u64,
}

#[derive(Debug, Clone)]
pub struct BillingSessionContext {
    pub user_id: String,
    pub billing_token: String,
    pub locale: String,
}

pub struct BridgeState {
    pub config_path: PathBuf,
    pub config: RwLock<BridgeConfig>,
    pub active: RwLock<Option<ActiveUpstream>>,
    pub last_probes: RwLock<Vec<EndpointProbeResult>>,
    pub last_lan_seek: RwLock<Option<LanSeekReport>>,
    pub last_billing_session: RwLock<Option<BillingSessionContext>>,
    pub last_rpc_path: RwLock<Option<String>>,
    pub recent_unity_errors: RwLock<VecDeque<UnityErrorReport>>,
    pub notifier: Arc<dyn BridgeNotifier>,
    pub http_client: reqwest::Client,
    pub started_at: Instant,
    /// Per-process CSRF token embedded into `/_bridge/` and required on mutating `/_bridge/api/*` requests.
    pub csrf_token: String,
    /// Self-hosted ALTCHA PoW challenge issuer/verifier for mutating `/_bridge/api/*` requests.
    pub altcha: BridgeAltchaService,
    last_offline_toast: Mutex<Option<Instant>>,
    last_auto_seek_at: Mutex<Option<Instant>>,
}

impl BridgeState {
    pub fn new(
        config_path: PathBuf,
        config: BridgeConfig,
        notifier: Arc<dyn BridgeNotifier>,
    ) -> Arc<Self> {
        let req_timeout = Duration::from_millis(config.request_timeout_ms.max(1000));
        let http_client = reqwest::Client::builder()
            .timeout(req_timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        Arc::new(Self {
            config_path,
            config: RwLock::new(config),
            active: RwLock::new(None),
            last_probes: RwLock::new(Vec::new()),
            last_lan_seek: RwLock::new(None),
            last_billing_session: RwLock::new(None),
            last_rpc_path: RwLock::new(None),
            recent_unity_errors: RwLock::new(VecDeque::new()),
            notifier,
            http_client,
            started_at: Instant::now(),
            csrf_token: generate_bridge_csrf_token(),
            altcha: BridgeAltchaService::new_random(),
            last_offline_toast: Mutex::new(None),
            last_auto_seek_at: Mutex::new(None),
        })
    }

    /// Runs the strictly LAN-only Host Seeker (TTL=1, private LAN only), registers any
    /// discovered server into `idolfestive_bridge.json`, and auto-connects immediately.
    pub async fn seek_lan_and_autoconnect(
        &self,
        announce_toast: bool,
    ) -> (Option<ActiveUpstream>, LanSeekReport) {
        let (discovery_port, listen_addr, existing_endpoints, show_toasts) = {
            let cfg = self.config.read();
            (
                cfg.lan_discovery_port,
                cfg.listen_addr.clone(),
                cfg.endpoints.clone(),
                cfg.show_toast_notifications,
            )
        };

        let report =
            seek_lan_hosts(discovery_port, &listen_addr, &existing_endpoints, true).await;
        *self.last_lan_seek.write() = Some(report.clone());
        *self.last_auto_seek_at.lock() = Some(Instant::now());

        if let Some(best) = report.discovered.first().cloned() {
            let (chosen_ep, cfg_snapshot) = {
                let mut cfg = self.config.write();
                let mut chosen: Option<UpstreamEndpoint> = None;
                for host in &report.discovered {
                    let label = if host.group_name.contains("(LAN)") {
                        host.group_name.clone()
                    } else {
                        format!("{} (LAN)", host.group_name)
                    };
                    if let Some(existing) = cfg
                        .endpoints
                        .iter_mut()
                        .find(|e| e.normalized_url().eq_ignore_ascii_case(&host.url))
                    {
                        existing.name = label;
                        existing.enabled = true;
                        if host.url == best.url {
                            chosen = Some(existing.clone());
                        }
                    } else {
                        let id = format!("lan_{}_{}", host.ip.replace('.', "_"), host.port);
                        let ep = UpstreamEndpoint {
                            id,
                            name: label,
                            url: host.url.clone(),
                            cdn_url: None,
                            enabled: true,
                        };
                        if host.url == best.url {
                            chosen = Some(ep.clone());
                        }
                        cfg.endpoints.push(ep);
                    }
                }
                // Clear stale pin if the pinned endpoint wasn't the live LAN server.
                if let Some(ref ep) = chosen
                    && cfg.pinned_endpoint_id.as_deref() != Some(ep.id.as_str())
                {
                    cfg.pinned_endpoint_id = None;
                }
                let _ = persist_config_best_effort(self, &cfg);
                let ep = chosen.unwrap_or(UpstreamEndpoint {
                    id: format!("lan_{}_{}", best.ip.replace('.', "_"), best.port),
                    name: format!("{} (LAN)", best.group_name),
                    url: best.url.clone(),
                    cdn_url: None,
                    enabled: true,
                });
                (ep, cfg.clone())
            };

            self.set_active(
                chosen_ep,
                best.latency_ms,
                announce_toast,
                false,
                &cfg_snapshot,
            );
            return (self.active.read().clone(), report);
        }

        self.notifier.log_warn(&format!(
            "LAN Host Seeker ({:?}): {}",
            report.status, report.headline
        ));
        if announce_toast && show_toasts {
            match report.status {
                LanSeekStatus::RouterIsolated => {
                    self.notify_offline_toast(&format!(
                        "Router AP isolation detected! Keep game open & open http://{}/_bridge/",
                        listen_addr
                    ));
                }
                LanSeekStatus::NonLanNetwork => {
                    self.notify_offline_toast(&format!(
                        "Not on local Wi-Fi (LAN-only). Keep game open & open http://{}/_bridge/",
                        listen_addr
                    ));
                }
                _ => {}
            }
        }
        (self.active.read().clone(), report)
    }

    async fn maybe_auto_seek_lan_on_failure(&self) -> Option<UpstreamEndpoint> {
        if !self.config.read().lan_auto_seek {
            return None;
        }
        {
            let guard = self.last_auto_seek_at.lock();
            if let Some(prev) = *guard
                && prev.elapsed() < LAN_AUTO_SEEK_COOLDOWN
            {
                return None;
            }
        }
        let (active, _report) = self.seek_lan_and_autoconnect(true).await;
        active.map(|a| a.endpoint)
    }

    pub fn notify_offline_toast(&self, msg: &str) {
        let mut guard = self.last_offline_toast.lock();
        let now = Instant::now();
        if let Some(prev) = *guard
            && now.duration_since(prev) < OFFLINE_TOAST_COOLDOWN
        {
            return;
        }
        *guard = Some(now);
        drop(guard);
        self.notifier.show_toast(msg);
    }

    pub fn active_endpoint(&self) -> Option<UpstreamEndpoint> {
        self.active.read().as_ref().map(|a| a.endpoint.clone())
    }

    /// Probes all enabled links concurrently and prioritizes the VERY FIRST link that responds healthy.
    /// If `exclude_id` is provided (during mid-session failover), that failing link is skipped first.
    pub async fn race_and_select_upstream(
        &self,
        exclude_id: Option<&str>,
        announce_toast: bool,
        is_failover: bool,
    ) -> Option<UpstreamEndpoint> {
        let cfg = self.config.read().clone();
        let probe_timeout = Duration::from_millis(cfg.probe_timeout_ms.max(250));
        let probe_client = reqwest::Client::builder()
            .timeout(probe_timeout)
            .connect_timeout(probe_timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_else(|_| self.http_client.clone());

        let enabled: Vec<UpstreamEndpoint> = cfg
            .endpoints
            .iter()
            .filter(|e| e.enabled && exclude_id != Some(e.id.as_str()))
            .cloned()
            .collect();

        if enabled.is_empty() {
            *self.active.write() = None;
            if announce_toast && cfg.show_toast_notifications {
                self.notifier
                    .show_toast("IdolFestive Bridge: No enabled server links configured");
            }
            return None;
        }

        // If user pinned a specific server, check it first; if healthy, use it immediately.
        if let Some(pinned_id) = cfg.pinned_endpoint_id.as_deref()
            && exclude_id != Some(pinned_id)
            && let Some(pinned) = enabled.iter().find(|e| e.id == pinned_id).cloned()
        {
            let probe = probe_single_endpoint(&probe_client, pinned.clone()).await;
            if probe.reachable {
                let lat = probe.latency_ms.unwrap_or(0.0);
                self.set_active(pinned.clone(), lat, announce_toast, is_failover, &cfg);
                *self.last_probes.write() = vec![probe];
                return Some(pinned);
            }
        }

        // Race all enabled endpoints concurrently: first healthy responder wins immediately.
        let mut set: JoinSet<(UpstreamEndpoint, EndpointProbeResult)> = JoinSet::new();
        for ep in enabled {
            let client = probe_client.clone();
            set.spawn(async move {
                let res = probe_single_endpoint(&client, ep.clone()).await;
                (ep, res)
            });
        }

        let mut results: Vec<EndpointProbeResult> = Vec::new();
        let mut winner: Option<(UpstreamEndpoint, f64)> = None;

        while let Some(joined) = set.join_next().await {
            let Ok((ep, probe)) = joined else {
                continue;
            };
            let is_ok = probe.reachable;
            let lat = probe.latency_ms.unwrap_or(0.0);
            results.push(probe);
            if is_ok {
                winner = Some((ep, lat));
                // First responder wins immediately; abort slower pending probes.
                set.abort_all();
                break;
            }
        }

        *self.last_probes.write() = results;

        if let Some((ep, lat)) = winner {
            self.set_active(ep.clone(), lat, announce_toast, is_failover, &cfg);
            Some(ep)
        } else {
            *self.active.write() = None;
            self.notifier.log_warn("All configured IdolFestive upstream servers are unreachable");
            if announce_toast && cfg.show_toast_notifications {
                self.notify_offline_toast(
                    "IdolFestive Bridge: Server connection lost (no links reachable)",
                );
            }
            None
        }
    }

    /// Probes every configured link to completion for diagnostics in the `_bridge/` UI.
    pub async fn probe_all_for_diagnostics(&self) -> Vec<EndpointProbeResult> {
        let cfg = self.config.read().clone();
        let probe_timeout = Duration::from_millis(cfg.probe_timeout_ms.max(250));
        let probe_client = reqwest::Client::builder()
            .timeout(probe_timeout)
            .connect_timeout(probe_timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_else(|_| self.http_client.clone());

        let mut set: JoinSet<EndpointProbeResult> = JoinSet::new();
        for ep in cfg.endpoints {
            let client = probe_client.clone();
            set.spawn(async move { probe_single_endpoint(&client, ep).await });
        }

        let mut results = Vec::new();
        while let Some(joined) = set.join_next().await {
            if let Ok(r) = joined {
                results.push(r);
            }
        }
        results.sort_by(|a, b| {
            b.reachable.cmp(&a.reachable).then_with(|| {
                a.latency_ms
                    .unwrap_or(f64::MAX)
                    .partial_cmp(&b.latency_ms.unwrap_or(f64::MAX))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
        });
        *self.last_probes.write() = results.clone();
        results
    }

    fn set_active(
        &self,
        ep: UpstreamEndpoint,
        latency_ms: f64,
        announce_toast: bool,
        is_failover: bool,
        cfg: &BridgeConfig,
    ) {
        let prev_url = self
            .active
            .read()
            .as_ref()
            .map(|a| a.endpoint.normalized_url());
        let new_url = ep.normalized_url();
        let changed = prev_url.as_deref() != Some(new_url.as_str());

        *self.active.write() = Some(ActiveUpstream {
            endpoint: ep.clone(),
            latency_ms,
            connected_since_secs: self.started_at.elapsed().as_secs(),
        });

        let msg = if is_failover {
            format!(
                "IdolFestive Bridge: Switched to {} ({}, {:.0}ms)",
                ep.name, new_url, latency_ms
            )
        } else {
            format!(
                "IdolFestive Bridge: Connected to {} ({}, {:.0}ms)",
                ep.name, new_url, latency_ms
            )
        };
        self.notifier.log_info(&msg);
        if announce_toast && changed && cfg.show_toast_notifications {
            self.notifier.show_toast(&msg);
        }
    }
}

async fn probe_single_endpoint(
    client: &reqwest::Client,
    ep: UpstreamEndpoint,
) -> EndpointProbeResult {
    let base = ep.normalized_url();
    let health_url = format!("{}/healthz", base);
    let started = Instant::now();

    match client.get(&health_url).send().await {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let ms = started.elapsed().as_secs_f64() * 1000.0;
            // Accept HTTP 200 on /healthz, or 404/405 from older IdolFestive servers that still respond over HTTP.
            let ok = status < 500;
            EndpointProbeResult {
                id: ep.id,
                name: ep.name,
                url: base,
                reachable: ok,
                latency_ms: Some(ms),
                detail: format!("HTTP {} ({:.1} ms)", status, ms),
            }
        }
        Err(err) => EndpointProbeResult {
            id: ep.id,
            name: ep.name,
            url: base,
            reachable: false,
            latency_ms: None,
            detail: format!("unreachable: {}", err),
        },
    }
}

/// Builds the native unsigned SIFAS HTTP 403 Caution popup response (`DotUnder.ServerEventReceiver.OnCaution`).
/// Displays a clean in-game connection-lost dialog on any RPC without needing session keys,
/// including LAN-only / router isolation diagnostics and the "do not close the app" web-endpoint prompt.
pub fn disconnect_caution_response(
    cfg: &BridgeConfig,
    tried: &[String],
    lan_seek: Option<&LanSeekReport>,
) -> Response {
    let tried_list = if tried.is_empty() {
        cfg.endpoints
            .iter()
            .filter(|e| e.enabled)
            .map(|e| format!("{} ({})", e.name, e.normalized_url()))
            .collect::<Vec<_>>()
            .join(", ")
    } else {
        tried.join(", ")
    };

    let lan_note = match lan_seek {
        Some(rep) if rep.status == LanSeekStatus::RouterIsolated => {
            "\n\n[LAN Check] Router AP / Client Isolation detected: your Wi-Fi isolates devices so auto-discovery cannot find your server. (LAN Seeker stays strictly on local LAN and will NOT escape to the internet.)"
        }
        Some(rep) if rep.status == LanSeekStatus::NonLanNetwork => {
            "\n\n[LAN Check] You are not on a private local Wi-Fi / LAN. LAN Seeker stays strictly local and will NOT escape to the public internet. Connect to the same Wi-Fi as your server."
        }
        Some(_) => {
            "\n\n[LAN Check] No server responded on local LAN (TTL=1, never escapes to the internet). Make sure idolfestive is running and firewall allows port 8080 / UDP 18089."
        }
        None => {
            "\n\n[LAN Check] Keep your server on local Wi-Fi / LAN only (do not expose it to the public internet)."
        }
    };

    let message = format!(
        "Lost connection to your IdolFestive server.\n\nTried: {}{}\n\nTo enter your server IP manually:\n1. DO NOT close or swipe away this game (keep it running in the background).\n2. Switch to your browser and open: http://{}/_bridge/\n3. Enter your server IP:port (or tap Seek LAN Server) and switch back to the game.",
        if tried_list.is_empty() {
            "no enabled servers".to_string()
        } else {
            tried_list
        },
        lan_note,
        cfg.listen_addr
    );

    let body = json!({
        "caution_type": CAUTION_TYPE_RESTRICTION,
        "caution_scene": CAUTION_SCENE_HOME,
        "title": cfg.disconnect_title,
        "message": message,
    })
    .to_string();

    (
        StatusCode::FORBIDDEN,
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        body,
    )
        .into_response()
}

fn is_allowed_bridge_host(host: &str, listen_addr: &str) -> bool {
    let port = listen_addr
        .rsplit_once(':')
        .map(|(_, p)| p)
        .unwrap_or("18088");
    let lower = host.trim().to_ascii_lowercase();
    lower == format!("127.0.0.1:{}", port)
        || lower == format!("localhost:{}", port)
        || lower == format!("[::1]:{}", port)
}

fn is_allowed_bridge_origin(origin: &str, listen_addr: &str) -> bool {
    let port = listen_addr
        .rsplit_once(':')
        .map(|(_, p)| p)
        .unwrap_or("18088");
    let lower = origin.trim().trim_end_matches('/').to_ascii_lowercase();
    lower == format!("http://127.0.0.1:{}", port)
        || lower == format!("http://localhost:{}", port)
        || lower == format!("http://[::1]:{}", port)
}

/// Security best practice: protect loopback `/_bridge/*` endpoints against DNS rebinding
/// (strict Host allowlist), cross-origin browser CSRF (Origin + Sec-Fetch-Site + per-process
/// X-Bridge-Token), clickjacking, and MIME sniffing.
async fn bridge_security_middleware(
    State(state): State<Arc<BridgeState>>,
    req: Request,
    next: Next,
) -> Response {
    let listen_addr = state.config.read().listen_addr.clone();
    let host_ok = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|h| is_allowed_bridge_host(h, &listen_addr));
    if !host_ok {
        return (
            StatusCode::FORBIDDEN,
            axum::Json(json!({ "error": "Forbidden Host header for local Bridge Switcher" })),
        )
            .into_response();
    }

    if matches!(
        *req.method(),
        Method::POST | Method::PUT | Method::DELETE | Method::PATCH
    ) {
        if let Some(sfs) = req
            .headers()
            .get("sec-fetch-site")
            .and_then(|v| v.to_str().ok())
        {
            let lower = sfs.trim().to_ascii_lowercase();
            if lower != "same-origin" && lower != "none" {
                return (
                    StatusCode::FORBIDDEN,
                    axum::Json(json!({ "error": "Blocked cross-site request to Bridge Switcher" })),
                )
                    .into_response();
            }
        }
        if let Some(origin) = req
            .headers()
            .get(header::ORIGIN)
            .and_then(|v| v.to_str().ok())
            && !is_allowed_bridge_origin(origin, &listen_addr)
        {
            return (
                StatusCode::FORBIDDEN,
                axum::Json(json!({ "error": "Blocked cross-origin request to Bridge Switcher" })),
            )
                .into_response();
        }
        let presented = req
            .headers()
            .get(BRIDGE_TOKEN_HEADER)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if !constant_time_eq_bytes(presented.trim().as_bytes(), state.csrf_token.as_bytes()) {
            return (
                StatusCode::FORBIDDEN,
                axum::Json(json!({
                    "error": "Missing or invalid X-Bridge-Token; reload /_bridge/ in your browser."
                })),
            )
                .into_response();
        }
        // Security best practice: require a fresh single-use ALTCHA Proof-of-Work payload
        // on mutating Bridge Switcher calls when enabled so automated local scripts/bots
        // cannot spam endpoint changes or LAN probes.
        if state.config.read().altcha_enabled {
            let altcha_b64 = req
                .headers()
                .get(BRIDGE_ALTCHA_HEADER)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if let Err(err) = state.altcha.verify_payload_base64(altcha_b64) {
                return (
                    StatusCode::FORBIDDEN,
                    axum::Json(json!({
                        "code": "altcha_required",
                        "error": err.to_string(),
                    })),
                )
                    .into_response();
            }
        }
    }

    let mut resp = next.run(req).await;
    let headers = resp.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        HeaderName::from_static("x-frame-options"),
        HeaderValue::from_static("DENY"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(BRIDGE_CSP),
    );
    resp
}

pub fn build_bridge_router(state: Arc<BridgeState>) -> Router {
    let bridge_ui = Router::new()
        .route("/_bridge", get(handle_bridge_ui))
        .route("/_bridge/", get(handle_bridge_ui))
        .route("/_bridge/api/status", get(handle_bridge_status))
        .route("/_bridge/api/unity-errors", get(handle_bridge_unity_errors))
        .route(
            "/_bridge/api/altcha/challenge",
            get(handle_bridge_altcha_challenge),
        )
        .route("/_bridge/api/probe", post(handle_bridge_probe))
        .route("/_bridge/api/race", post(handle_bridge_race))
        .route("/_bridge/api/seek", post(handle_bridge_seek))
        .route("/_bridge/api/select", post(handle_bridge_select))
        .route("/_bridge/api/endpoints/add", post(handle_bridge_add_endpoint))
        .route(
            "/_bridge/api/endpoints/remove",
            post(handle_bridge_remove_endpoint),
        )
        .route("/_bridge/api/config", post(handle_bridge_save_config))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            bridge_security_middleware,
        ));

    let billing_routes = Router::new()
        .route("/_billing/inventory", get(handle_billing_proxy))
        .route("/_billing/offer", get(handle_billing_proxy))
        .route("/_billing/execute", post(handle_billing_proxy))
        .route("/_billing/purchases", get(handle_billing_proxy))
        .route("/_billing/finalize", post(handle_billing_proxy))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            billing_loopback_middleware,
        ));

    Router::new()
        .merge(bridge_ui)
        .merge(billing_routes)
        .fallback(any(handle_proxy_request))
        .with_state(state)
}

/// Loopback-only guard for in-process Android `UnityBridge` calls to `/_billing/*`.
/// Enforces exact loopback `Host` and blocks browser cross-origin requests (`Origin` / `Sec-Fetch-Site`).
async fn billing_loopback_middleware(
    State(state): State<Arc<BridgeState>>,
    req: Request,
    next: Next,
) -> Response {
    let listen_addr = state.config.read().listen_addr.clone();
    let host_ok = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|h| is_allowed_bridge_host(h, &listen_addr));
    if !host_ok {
        return (
            StatusCode::FORBIDDEN,
            axum::Json(json!({ "ok": false, "code": "FORBIDDEN_HOST", "message": "Loopback Host required." })),
        )
            .into_response();
    }
    if req.headers().contains_key(header::ORIGIN) || req.headers().contains_key("sec-fetch-site") {
        return (
            StatusCode::FORBIDDEN,
            axum::Json(json!({ "ok": false, "code": "FORBIDDEN_BROWSER_ORIGIN", "message": "Browser cross-origin calls to /_billing/* are blocked." })),
        )
            .into_response();
    }
    let mut resp = next.run(req).await;
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

fn endpoint_display_host(ep: &UpstreamEndpoint) -> String {
    let url = ep.normalized_url();
    url.strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
        .unwrap_or(&url)
        .split('/')
        .next()
        .unwrap_or(&url)
        .to_string()
}

async fn forward_billing_once(
    state: &BridgeState,
    ep: &UpstreamEndpoint,
    method: &Method,
    tail_and_query: &str,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<Response, reqwest::Error> {
    let target_url = format!("{}/api/client-billing{}", ep.normalized_url(), tail_and_query);
    let req_method =
        reqwest::Method::from_bytes(method.as_str().as_bytes()).unwrap_or(reqwest::Method::GET);
    let mut builder = state.http_client.request(req_method, &target_url);

    if let Some(ct) = headers.get(header::CONTENT_TYPE)
        && let Ok(val) = reqwest::header::HeaderValue::from_bytes(ct.as_bytes())
    {
        builder = builder.header(reqwest::header::CONTENT_TYPE, val);
    }
    if let Ok(fh) = reqwest::header::HeaderValue::from_str(&endpoint_display_host(ep)) {
        builder = builder.header("x-forwarded-host", fh);
    }
    if let Some(sess) = state.last_billing_session.read().clone() {
        if let Ok(v) = reqwest::header::HeaderValue::from_str(&sess.user_id) {
            builder = builder.header(IDOLFESTIVE_BILLING_USER_HEADER, v);
        }
        if let Ok(v) = reqwest::header::HeaderValue::from_str(&sess.billing_token) {
            builder = builder.header(IDOLFESTIVE_BILLING_TOKEN_HEADER, v);
        }
        if let Ok(v) = reqwest::header::HeaderValue::from_str(&sess.locale) {
            builder = builder.header(IDOLFESTIVE_BILLING_LOCALE_HEADER, v);
        }
    }
    if !body.is_empty() {
        builder = builder.body(body.clone());
    }

    let upstream_resp = builder.send().await?;
    let status = StatusCode::from_u16(upstream_resp.status().as_u16())
        .unwrap_or(StatusCode::BAD_GATEWAY);
    let mut resp_headers = HeaderMap::new();
    resp_headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    let resp_bytes = upstream_resp.bytes().await?;
    Ok((status, resp_headers, resp_bytes).into_response())
}

async fn handle_billing_proxy(
    State(state): State<Arc<BridgeState>>,
    method: Method,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let pq = uri.path_and_query().map(|x| x.as_str()).unwrap_or("/");
    let tail_and_query = pq.strip_prefix("/_billing").unwrap_or(pq);

    let current = match state.active_endpoint() {
        Some(ep) => Some(ep),
        None => state.race_and_select_upstream(None, false, false).await,
    };

    if let Some(ep) = current {
        match forward_billing_once(&state, &ep, &method, tail_and_query, &headers, &body).await {
            Ok(resp) => return resp,
            Err(err) => {
                state.notifier.log_warn(&format!(
                    "Billing proxy upstream {} failed: {}; attempting failover",
                    ep.normalized_url(),
                    err
                ));
                if let Some(failover_ep) = state
                    .race_and_select_upstream(Some(&ep.id), true, true)
                    .await
                    && let Ok(resp) = forward_billing_once(
                        &state,
                        &failover_ep,
                        &method,
                        tail_and_query,
                        &headers,
                        &body,
                    )
                    .await
                {
                    return resp;
                }
            }
        }
    }

    if let Some(lan_ep) = state.maybe_auto_seek_lan_on_failure().await
        && let Ok(resp) =
            forward_billing_once(&state, &lan_ep, &method, tail_and_query, &headers, &body).await
    {
        return resp;
    }

    (
        StatusCode::SERVICE_UNAVAILABLE,
        axum::Json(json!({
            "ok": false,
            "code": "SERVER_UNREACHABLE",
            "message": "Could not reach your idolfestive server. Nothing was deducted.",
            "recovery": "Check that idolfestive is running on your host or Termux, then tap Retry."
        })),
    )
        .into_response()
}

async fn handle_bridge_altcha_challenge(
    State(state): State<Arc<BridgeState>>,
) -> impl IntoResponse {
    let max_number = state.config.read().altcha_max_number;
    let challenge = state
        .altcha
        .create_challenge(max_number, DEFAULT_BRIDGE_ALTCHA_TTL_SECS);
    axum::Json(challenge)
}

fn is_telemetry_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.starts_with("/telemetry/")
        || lower.starts_with("/firebase")
        || lower.starts_with("/crashlytics")
        || lower.starts_with("/adjust")
        || lower.starts_with("/smartbeat")
        || lower.starts_with("/analytics")
}

fn is_cdn_path(path: &str) -> bool {
    path.starts_with("/static/") || path.starts_with("/assets/") || path.starts_with("/cdn/")
}

fn is_hop_by_hop_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailers"
            | "transfer-encoding"
            | "upgrade"
            | "host"
            | "content-length"
    )
}

async fn forward_once(
    state: &BridgeState,
    ep: &UpstreamEndpoint,
    method: &Method,
    path_and_query: &str,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<Response, reqwest::Error> {
    let base = if is_cdn_path(path_and_query) {
        ep.normalized_cdn_url()
    } else {
        ep.normalized_url()
    };
    let target_url = format!("{}{}", base, path_and_query);

    let req_method =
        reqwest::Method::from_bytes(method.as_str().as_bytes()).unwrap_or(reqwest::Method::POST);
    let mut builder = state.http_client.request(req_method, &target_url);

    for (name, value) in headers {
        if is_hop_by_hop_header(name.as_str()) {
            continue;
        }
        if let (Ok(r_name), Ok(r_val)) = (
            reqwest::header::HeaderName::from_bytes(name.as_str().as_bytes()),
            reqwest::header::HeaderValue::from_bytes(value.as_bytes()),
        ) {
            builder = builder.header(r_name, r_val);
        }
    }
    if !body.is_empty() {
        builder = builder.body(body.clone());
    }

    let upstream_resp = builder.send().await?;
    let status = StatusCode::from_u16(upstream_resp.status().as_u16())
        .unwrap_or(StatusCode::BAD_GATEWAY);
    let mut captured_uid: Option<String> = None;
    let mut captured_token: Option<String> = None;
    let mut captured_locale: Option<String> = None;
    let mut resp_headers = HeaderMap::new();
    for (name, value) in upstream_resp.headers() {
        let lower = name.as_str().to_ascii_lowercase();
        if lower == IDOLFESTIVE_BILLING_USER_HEADER {
            if let Ok(s) = value.to_str() {
                captured_uid = Some(s.trim().to_string());
            }
            continue;
        }
        if lower == IDOLFESTIVE_BILLING_TOKEN_HEADER {
            if let Ok(s) = value.to_str() {
                captured_token = Some(s.trim().to_string());
            }
            continue;
        }
        if lower == IDOLFESTIVE_BILLING_LOCALE_HEADER {
            if let Ok(s) = value.to_str() {
                captured_locale = Some(s.trim().to_string());
            }
            continue;
        }
        if is_hop_by_hop_header(name.as_str()) {
            continue;
        }
        if let (Ok(h_name), Ok(h_val)) = (
            HeaderName::from_bytes(name.as_str().as_bytes()),
            HeaderValue::from_bytes(value.as_bytes()),
        ) {
            resp_headers.append(h_name, h_val);
        }
    }
    if let (Some(user_id), Some(billing_token)) = (captured_uid, captured_token)
        && !user_id.is_empty()
        && !billing_token.is_empty()
    {
        *state.last_billing_session.write() = Some(BillingSessionContext {
            user_id,
            billing_token,
            locale: captured_locale.unwrap_or_else(|| "en".to_string()),
        });
    }
    let resp_bytes = upstream_resp.bytes().await?;
    Ok((status, resp_headers, resp_bytes).into_response())
}

async fn handle_proxy_request(
    State(state): State<Arc<BridgeState>>,
    method: Method,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = uri.path();
    let cfg_snapshot = state.config.read().clone();

    if cfg_snapshot.block_telemetry && is_telemetry_path(path) {
        return (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
            r#"{"status":"ok","intercepted_by":"idolfestive-bridge"}"#,
        )
            .into_response();
    }

    if !is_cdn_path(path) && !is_telemetry_path(path) && !path.starts_with("/_bridge") {
        *state.last_rpc_path.write() = Some(path.to_string());
    }

    let path_and_query = uri
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or("/");

    let mut tried = Vec::new();
    let current = match state.active_endpoint() {
        Some(ep) => Some(ep),
        None => state.race_and_select_upstream(None, true, false).await,
    };

    if let Some(ep) = current {
        tried.push(format!("{} ({})", ep.name, ep.normalized_url()));
        match forward_once(&state, &ep, &method, path_and_query, &headers, &body).await {
            Ok(resp) => return resp,
            Err(err) => {
                state.notifier.log_warn(&format!(
                    "Upstream {} ({}) failed: {}; racing fallback links",
                    ep.name,
                    ep.normalized_url(),
                    err
                ));
                if let Some(failover_ep) = state
                    .race_and_select_upstream(Some(&ep.id), true, true)
                    .await
                {
                    tried.push(format!(
                        "{} ({})",
                        failover_ep.name,
                        failover_ep.normalized_url()
                    ));
                    if let Ok(resp) =
                        forward_once(&state, &failover_ep, &method, path_and_query, &headers, &body)
                            .await
                    {
                        return resp;
                    }
                }
            }
        }
    }

    // If all configured servers failed, try the strictly LAN-only Host Seeker before giving up.
    if let Some(lan_ep) = state.maybe_auto_seek_lan_on_failure().await {
        tried.push(format!("{} ({})", lan_ep.name, lan_ep.normalized_url()));
        if let Ok(resp) =
            forward_once(&state, &lan_ep, &method, path_and_query, &headers, &body).await
        {
            return resp;
        }
    }

    let latest_cfg = state.config.read().clone();
    let last_seek = state.last_lan_seek.read().clone();
    if latest_cfg.show_toast_notifications {
        let toast_msg = if last_seek
            .as_ref()
            .is_some_and(|r| r.status == LanSeekStatus::RouterIsolated)
        {
            format!(
                "Router isolates LAN devices! Keep game open & visit http://{}/_bridge/",
                latest_cfg.listen_addr
            )
        } else {
            format!(
                "Server offline. Keep game open & visit http://{}/_bridge/",
                latest_cfg.listen_addr
            )
        };
        state.notify_offline_toast(&toast_msg);
    }
    disconnect_caution_response(&latest_cfg, &tried, last_seek.as_ref())
}

fn persist_config_best_effort(state: &BridgeState, cfg: &BridgeConfig) -> Option<String> {
    match cfg.save(&state.config_path) {
        Ok(()) => None,
        Err(e) => {
            let msg = format!(
                "Updated in memory, but failed saving {}: {}",
                state.config_path.display(),
                e
            );
            state.notifier.log_warn(&msg);
            Some(msg)
        }
    }
}

async fn refresh_probes_and_select(state: &BridgeState, is_failover: bool) -> (Option<ActiveUpstream>, Vec<EndpointProbeResult>) {
    let probes = state.probe_all_for_diagnostics().await;
    let cfg = state.config.read().clone();

    // Respect pinned endpoint if reachable; otherwise prioritize the fastest reachable responder.
    let chosen_probe = cfg
        .pinned_endpoint_id
        .as_deref()
        .and_then(|pin| probes.iter().find(|p| p.id == pin && p.reachable))
        .or_else(|| probes.iter().find(|p| p.reachable));

    if let Some(win) = chosen_probe
        && let Some(ep) = cfg.endpoints.iter().find(|e| e.id == win.id).cloned()
    {
        state.set_active(
            ep,
            win.latency_ms.unwrap_or(0.0),
            true,
            is_failover,
            &cfg,
        );
    } else {
        *state.active.write() = None;
    }

    (state.active.read().clone(), probes)
}

async fn handle_bridge_status(State(state): State<Arc<BridgeState>>) -> impl IntoResponse {
    let cfg = state.config.read().clone();
    let active = state.active.read().clone();
    let probes = state.last_probes.read().clone();
    let lan_seek = state.last_lan_seek.read().clone();
    let last_rpc = state.last_rpc_path.read().clone();
    let unity_error_count = state.recent_unity_errors.read().len();
    axum::Json(json!({
        "status": if active.is_some() { "connected" } else { "offline" },
        "config_path": state.config_path,
        "uptime_secs": state.started_at.elapsed().as_secs(),
        "active": active,
        "config": cfg,
        "probes": probes,
        "lan_seek": lan_seek,
        "last_rpc": last_rpc,
        "unity_error_count": unity_error_count,
    }))
}

async fn handle_bridge_unity_errors(State(state): State<Arc<BridgeState>>) -> impl IntoResponse {
    let errors: Vec<UnityErrorReport> = state.recent_unity_errors.read().iter().cloned().collect();
    let last_rpc = state.last_rpc_path.read().clone();
    let forward_unity_errors = state.config.read().forward_unity_errors;
    axum::Json(json!({
        "forward_unity_errors": forward_unity_errors,
        "last_rpc": last_rpc,
        "count": errors.len(),
        "errors": errors,
    }))
}

async fn handle_bridge_seek(State(state): State<Arc<BridgeState>>) -> impl IntoResponse {
    let (active, report) = state.seek_lan_and_autoconnect(true).await;
    let probes = state.probe_all_for_diagnostics().await;
    axum::Json(json!({
        "status": if active.is_some() { "connected" } else { "offline" },
        "active": active,
        "probes": probes,
        "lan_seek": report,
    }))
}

async fn handle_bridge_probe(State(state): State<Arc<BridgeState>>) -> impl IntoResponse {
    let (active, probes) = refresh_probes_and_select(&state, false).await;
    axum::Json(json!({
        "status": if active.is_some() { "connected" } else { "offline" },
        "active": active,
        "probes": probes,
    }))
}

async fn handle_bridge_race(State(state): State<Arc<BridgeState>>) -> impl IntoResponse {
    let warning = {
        let mut cfg = state.config.write();
        cfg.pinned_endpoint_id = None;
        persist_config_best_effort(&state, &cfg)
    };
    let (active, probes) = refresh_probes_and_select(&state, false).await;
    axum::Json(json!({
        "status": if active.is_some() { "connected" } else { "offline" },
        "active": active,
        "probes": probes,
        "warning": warning,
    }))
}

#[derive(Deserialize)]
struct SelectPayload {
    endpoint_id: Option<String>,
}

async fn handle_bridge_select(
    State(state): State<Arc<BridgeState>>,
    axum::Json(payload): axum::Json<SelectPayload>,
) -> impl IntoResponse {
    let warning = {
        let mut cfg = state.config.write();
        cfg.pinned_endpoint_id = payload.endpoint_id.filter(|s| !s.trim().is_empty());
        persist_config_best_effort(&state, &cfg)
    };
    let (active, probes) = refresh_probes_and_select(&state, true).await;
    axum::Json(json!({
        "status": if active.is_some() { "connected" } else { "offline" },
        "active": active,
        "probes": probes,
        "warning": warning,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct AddEndpointPayload {
    #[serde(default)]
    name: String,
    url: String,
    #[serde(default)]
    cdn_url: Option<String>,
}

async fn handle_bridge_add_endpoint(
    State(state): State<Arc<BridgeState>>,
    axum::Json(payload): axum::Json<AddEndpointPayload>,
) -> impl IntoResponse {
    let clean_url = match normalize_server_url(&payload.url) {
        Ok(u) => u,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                axum::Json(json!({ "error": e.to_string() })),
            )
                .into_response();
        }
    };
    let clean_cdn = match payload.cdn_url.as_deref().map(str::trim) {
        Some(s) if !s.is_empty() => match normalize_server_url(s) {
            Ok(u) => Some(u),
            Err(e) => {
                return (
                    StatusCode::BAD_REQUEST,
                    axum::Json(json!({ "error": format!("Invalid CDN URL: {}", e) })),
                )
                    .into_response();
            }
        },
        _ => None,
    };

    let clean_name = if payload.name.trim().is_empty() {
        if clean_url.contains("127.0.0.1") || clean_url.contains("localhost") {
            "Termux / Local Server".to_string()
        } else {
            "Custom Server".to_string()
        }
    } else {
        payload.name.trim().to_string()
    };

    let (added_id, warning) = {
        let mut cfg = state.config.write();
        let id = if let Some(existing) = cfg
            .endpoints
            .iter_mut()
            .find(|e| e.normalized_url().eq_ignore_ascii_case(&clean_url))
        {
            existing.name = clean_name;
            existing.url = clean_url.clone();
            existing.cdn_url = clean_cdn;
            existing.enabled = true;
            existing.id.clone()
        } else {
            let new_id = format!(
                "srv_{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(1)
            );
            cfg.endpoints.push(UpstreamEndpoint {
                id: new_id.clone(),
                name: clean_name,
                url: clean_url.clone(),
                cdn_url: clean_cdn,
                enabled: true,
            });
            new_id
        };
        // Unpin any dead previous server so the newly added link can win immediately if reachable.
        cfg.pinned_endpoint_id = None;
        let warn = persist_config_best_effort(&state, &cfg);
        (id, warn)
    };

    let (active, probes) = refresh_probes_and_select(&state, true).await;
    axum::Json(json!({
        "status": if active.is_some() { "connected" } else { "offline" },
        "added_id": added_id,
        "active": active,
        "probes": probes,
        "warning": warning,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct RemoveEndpointPayload {
    endpoint_id: String,
}

async fn handle_bridge_remove_endpoint(
    State(state): State<Arc<BridgeState>>,
    axum::Json(payload): axum::Json<RemoveEndpointPayload>,
) -> impl IntoResponse {
    let warning = {
        let mut cfg = state.config.write();
        if cfg.endpoints.len() <= 1 {
            return (
                StatusCode::BAD_REQUEST,
                axum::Json(json!({ "error": "Cannot remove the last remaining server link." })),
            )
                .into_response();
        }
        cfg.endpoints.retain(|e| e.id != payload.endpoint_id);
        if cfg.pinned_endpoint_id.as_deref() == Some(payload.endpoint_id.as_str()) {
            cfg.pinned_endpoint_id = None;
        }
        persist_config_best_effort(&state, &cfg)
    };
    let (active, probes) = refresh_probes_and_select(&state, true).await;
    axum::Json(json!({
        "status": if active.is_some() { "connected" } else { "offline" },
        "active": active,
        "probes": probes,
        "warning": warning,
    }))
    .into_response()
}

async fn handle_bridge_save_config(
    State(state): State<Arc<BridgeState>>,
    axum::Json(mut new_cfg): axum::Json<BridgeConfig>,
) -> impl IntoResponse {
    if let Err(e) = new_cfg.normalize_in_place() {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({ "error": e.to_string() })),
        )
            .into_response();
    }
    let warning = persist_config_best_effort(&state, &new_cfg);
    *state.config.write() = new_cfg;
    let (active, probes) = refresh_probes_and_select(&state, true).await;
    axum::Json(json!({
        "status": if active.is_some() { "connected" } else { "offline" },
        "active": active,
        "probes": probes,
        "warning": warning,
    }))
    .into_response()
}

async fn handle_bridge_ui(State(state): State<Arc<BridgeState>>) -> Html<String> {
    let (listen, altcha_enabled) = {
        let cfg = state.config.read();
        (escape_html_text(&cfg.listen_addr), cfg.altcha_enabled)
    };
    let csrf_token = state.csrf_token.as_str();
    let altcha_enabled_js = if altcha_enabled { "true" } else { "false" };
    let altcha_hidden_style = if altcha_enabled { "" } else { "display:none;" };
    Html(format!(
        r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>IdolFestive Bridge Switcher</title>
<style>
  :root {{ color-scheme: dark; font-family: system-ui, -apple-system, sans-serif; }}
  body {{ margin: 0; padding: 16px; background: #0f1419; color: #e6edf3; }}
  .wrap {{ max-width: 720px; margin: 0 auto; display: flex; flex-direction: column; gap: 14px; }}
  .card {{ background: #161b22; border: 1px solid #30363d; border-radius: 10px; padding: 14px; }}
  h1 {{ margin: 0 0 4px; font-size: 1.2rem; }}
  .muted {{ color: #8b949e; font-size: 0.85rem; word-break: break-word; }}
  .row {{ display: flex; gap: 8px; flex-wrap: wrap; align-items: center; }}
  button {{ background: #238636; color: #fff; border: 0; border-radius: 6px; padding: 9px 14px; font-weight: 600; cursor: pointer; min-height: 40px; }}
  button:disabled {{ opacity: 0.6; cursor: wait; }}
  button.sec {{ background: #21262d; border: 1px solid #30363d; color: #e6edf3; }}
  button.danger {{ background: #da3633; }}
  input {{ background: #0d1117; color: #e6edf3; border: 1px solid #30363d; border-radius: 6px; padding: 9px; flex: 1; min-width: 170px; min-height: 40px; box-sizing: border-box; }}
  .ep {{ display: flex; justify-content: space-between; align-items: center; gap: 8px; padding: 10px; border: 1px solid #30363d; border-radius: 8px; margin-top: 8px; flex-wrap: wrap; }}
  .badge {{ font-size: 0.75rem; padding: 2px 8px; border-radius: 999px; background: #21262d; }}
  .badge.ok {{ background: #1f6feb; color: #fff; }}
  .badge.live {{ background: #238636; color: #fff; }}
  .badge.warn {{ background: #9e6a03; color: #fff; }}
  .badge.off {{ background: #6e3630; color: #ffdcd7; }}
  .tip {{ padding: 9px 11px; border-radius: 8px; font-size: 0.84rem; background: #1b2430; border: 1px solid #388bfd66; color: #cde2ff; line-height: 1.4; }}
  .tip.warn {{ background: #33270d; border-color: #d29922; color: #f8e3a1; }}
  .msg {{ margin-top: 10px; padding: 9px 11px; border-radius: 8px; font-size: 0.85rem; display: none; }}
  .msg.show {{ display: block; }}
  .msg.err {{ background: #3d1c1e; border: 1px solid #f85149; color: #ffdcd7; }}
  .msg.ok {{ background: #163222; border: 1px solid #2ea043; color: #aff5b4; }}
  .msg.warn {{ background: #33270d; border: 1px solid #d29922; color: #f8e3a1; }}
  .altcha-box {{ margin-top: 10px; padding: 10px 12px; border: 1px solid #30363d; border-radius: 8px; background: #0d1117; display: flex; justify-content: space-between; align-items: center; gap: 10px; flex-wrap: wrap; }}
  .altcha-box.ok {{ border-color: #2ea043; background: #12241a; }}
  .altcha-box.err {{ border-color: #f85149; background: #2c1618; }}
  .altcha-btn {{ background: transparent; border: 0; color: #e6edf3; padding: 4px 2px; display: inline-flex; align-items: center; gap: 10px; font-weight: 600; font-size: 0.9rem; min-height: 36px; }}
  .altcha-check {{ width: 20px; height: 20px; border-radius: 5px; border: 2px solid #8b949e; display: inline-flex; align-items: center; justify-content: center; font-size: 0.85rem; box-sizing: border-box; }}
  .altcha-box.ok .altcha-check {{ background: #238636; border-color: #2ea043; color: #fff; }}
</style>
</head>
<body>
<div class="wrap">
  <div class="card">
    <h1>IdolFestive Bridge Switcher</h1>
    <div class="muted">Local bridge listening on <code>{listen}</code>. First healthy server wins automatically unless pinned.</div>
    <div class="tip" style="margin-top:10px;">
      <strong>Keep the game open in the background:</strong> Do not close or swipe away the game while using this page (closing the app stops this local bridge).
      <br><strong>LAN-Only Policy:</strong> Host Seeker stays strictly inside your local Wi-Fi / LAN (IP TTL=1) and will never escape to or scan the public internet.
    </div>
    <div id="activeBox" style="margin-top:10px;font-weight:600;">Loading...</div>
    <div id="msgBox" class="msg" role="status" aria-live="polite"></div>
    <div id="altchaBox" class="altcha-box" style="{altcha_hidden_style}">
      <button id="altchaBtn" type="button" class="altcha-btn" onclick="verifyAltcha(true)">
        <span id="altchaCheck" class="altcha-check" aria-hidden="true"></span>
        <span id="altchaLabel">Verify you are human (ALTCHA PoW)</span>
      </button>
      <span class="muted">Self-hosted SHA-256</span>
    </div>
    <div class="row" style="margin-top:10px;">
      <button id="seekBtn" type="button" onclick="seekLan()">Seek LAN Server</button>
      <button id="raceBtn" type="button" class="sec" onclick="raceFastest()">Auto-Select Fastest</button>
      <button id="probeBtn" type="button" class="sec" onclick="probeAll()">Probe All Links</button>
    </div>
  </div>
  <div class="card">
    <div class="row" style="justify-content:space-between;">
      <strong>LAN Host Seeker &amp; Router Isolation Check</strong>
      <span class="badge ok">LAN Only (TTL=1)</span>
    </div>
    <div id="lanBox" style="margin-top:8px;" class="muted">Tap "Seek LAN Server" to auto-discover idolfestive on your local Wi-Fi and check for router AP/client isolation.</div>
  </div>
  <div class="card">
    <strong>Configured Server Links</strong>
    <div id="epList"></div>
  </div>
  <div class="card" id="manualCard">
    <strong>Add Server Link Manually</strong>
    <div class="muted" style="margin-top:4px;">If your router enables Client / AP Isolation (or blocks LAN broadcasts), enter your PC/server LAN IP directly: <code>192.168.1.50:8080</code> (auto-adds <code>http://</code>). Keep the game running in the background while entering it.</div>
    <form id="addForm" class="row" style="margin-top:8px;" onsubmit="addEndpoint(event)">
      <input id="newName" placeholder="Label (e.g. LAN PC or Termux)">
      <input id="newUrl" placeholder="192.168.1.50:8080 or http://..." required>
      <button id="addBtn" type="submit">Add &amp; Probe</button>
    </form>
  </div>
</div>
<script>
const BRIDGE_TOKEN = "{csrf_token}";
const ALTCHA_ENABLED = {altcha_enabled_js};
let altchaPayload = '';
let altchaUserVerified = false;
let altchaSolving = null;

function sha256FallbackHex(str) {{
  const bytes = new TextEncoder().encode(str);
  const K = [
    0x428a2f98,0x71374491,0xb5c0fbcf,0xe9b5dba5,0x3956c25b,0x59f111f1,0x923f82a4,0xab1c5ed5,
    0xd807aa98,0x12835b01,0x243185be,0x550c7dc3,0x72be5d74,0x80deb1fe,0x9bdc06a7,0xc19bf174,
    0xe49b69c1,0xefbe4786,0x0fc19dc6,0x240ca1cc,0x2de92c6f,0x4a7484aa,0x5cb0a9dc,0x76f988da,
    0x983e5152,0xa831c66d,0xb00327c8,0xbf597fc7,0xc6e00bf3,0xd5a79147,0x06ca6351,0x14292967,
    0x27b70a85,0x2e1b2138,0x4d2c6dfc,0x53380d13,0x650a7354,0x766a0abb,0x81c2c92e,0x92722c85,
    0xa2bfe8a1,0xa81a664b,0xc24b8b70,0xc76c51a3,0xd192e819,0xd6990624,0xf40e3585,0x106aa070,
    0x19a4c116,0x1e376c08,0x2748774c,0x34b0bcb5,0x391c0cb3,0x4ed8aa4a,0x5b9cca4f,0x682e6ff3,
    0x748f82ee,0x78a5636f,0x84c87814,0x8cc70208,0x90befffa,0xa4506ceb,0xbef9a3f7,0xc67178f2
  ];
  let H = [0x6a09e667,0xbb67ae85,0x3c6ef372,0xa54ff53a,0x510e527f,0x9b05688c,0x1f83d9ab,0x5be0cd19];
  const bitLen = bytes.length * 8;
  const padLen = ((bytes.length + 9 + 63) >> 6) << 6;
  const msg = new Uint8Array(padLen);
  msg.set(bytes);
  msg[bytes.length] = 0x80;
  const dv = new DataView(msg.buffer);
  dv.setUint32(padLen - 8, Math.floor(bitLen / 0x100000000), false);
  dv.setUint32(padLen - 4, bitLen >>> 0, false);
  const w = new Uint32Array(64);
  for (let off = 0; off < padLen; off += 64) {{
    for (let i = 0; i < 16; i++) w[i] = dv.getUint32(off + i * 4, false);
    for (let i = 16; i < 64; i++) {{
      const s0 = ((w[i-15]>>>7)|(w[i-15]<<25)) ^ ((w[i-15]>>>18)|(w[i-15]<<14)) ^ (w[i-15]>>>3);
      const s1 = ((w[i-2]>>>17)|(w[i-2]<<15)) ^ ((w[i-2]>>>19)|(w[i-2]<<13)) ^ (w[i-2]>>>10);
      w[i] = (w[i-16] + s0 + w[i-7] + s1) >>> 0;
    }}
    let [a,b,c,d,e,f,g,h] = H;
    for (let i = 0; i < 64; i++) {{
      const S1 = ((e>>>6)|(e<<26)) ^ ((e>>>11)|(e<<21)) ^ ((e>>>25)|(e<<7));
      const ch = (e & f) ^ ((~e) & g);
      const t1 = (h + S1 + ch + K[i] + w[i]) >>> 0;
      const S0 = ((a>>>2)|(a<<30)) ^ ((a>>>13)|(a<<19)) ^ ((a>>>22)|(a<<10));
      const maj = (a & b) ^ (a & c) ^ (b & c);
      const t2 = (S0 + maj) >>> 0;
      h = g; g = f; f = e; e = (d + t1) >>> 0; d = c; c = b; b = a; a = (t1 + t2) >>> 0;
    }}
    H[0]=(H[0]+a)>>>0; H[1]=(H[1]+b)>>>0; H[2]=(H[2]+c)>>>0; H[3]=(H[3]+d)>>>0;
    H[4]=(H[4]+e)>>>0; H[5]=(H[5]+f)>>>0; H[6]=(H[6]+g)>>>0; H[7]=(H[7]+h)>>>0;
  }}
  return H.map(x => x.toString(16).padStart(8, '0')).join('');
}}

async function sha256Hex(str) {{
  if (window.crypto && window.crypto.subtle) {{
    const data = new TextEncoder().encode(str);
    const buf = await window.crypto.subtle.digest('SHA-256', data);
    const arr = new Uint8Array(buf);
    let out = '';
    for (let i = 0; i < arr.length; i++) out += arr[i].toString(16).padStart(2, '0');
    return out;
  }}
  return sha256FallbackHex(str);
}}

function setAltchaUi(state, label) {{
  const box = document.getElementById('altchaBox');
  const chk = document.getElementById('altchaCheck');
  const lbl = document.getElementById('altchaLabel');
  if (!box || !chk || !lbl) return;
  box.className = 'altcha-box' + (state ? ' ' + state : '');
  chk.textContent = state === 'ok' ? '✓' : (state === 'err' ? '!' : '');
  lbl.textContent = label;
}}

async function verifyAltcha(interactive) {{
  if (!ALTCHA_ENABLED) return '';
  if (altchaSolving) return altchaSolving;
  altchaSolving = (async () => {{
    if (interactive) setAltchaUi('', 'Solving ALTCHA proof-of-work...');
    const started = performance.now();
    try {{
      const res = await fetch('/_bridge/api/altcha/challenge', {{ cache: 'no-store' }});
      if (!res.ok) throw new Error('HTTP ' + res.status);
      const ch = await res.json();
      const maxNum = Number(ch.maxnumber || 25000);
      const target = String(ch.challenge || '').toLowerCase();
      let found = -1;
      for (let n = 0; n <= maxNum; n++) {{
        const digest = await sha256Hex(ch.salt + String(n));
        if (digest === target) {{ found = n; break; }}
        if ((n & 511) === 511) await new Promise(r => setTimeout(r, 0));
      }}
      if (found < 0) throw new Error('No PoW solution found');
      const took = Math.max(1, Math.round(performance.now() - started));
      const payload = btoa(JSON.stringify({{
        algorithm: ch.algorithm,
        challenge: ch.challenge,
        number: found,
        salt: ch.salt,
        signature: ch.signature,
        took
      }}));
      altchaPayload = payload;
      if (interactive) altchaUserVerified = true;
      setAltchaUi('ok', 'Verified via ALTCHA (' + took + ' ms)');
      return payload;
    }} catch (err) {{
      altchaPayload = '';
      if (interactive) altchaUserVerified = false;
      setAltchaUi('err', 'ALTCHA failed: ' + err.message + ' (tap to retry)');
      throw err;
    }} finally {{
      altchaSolving = null;
    }}
  }})();
  return altchaSolving;
}}

function makeBadge(cls, text) {{
  const span = document.createElement('span');
  span.className = 'badge ' + cls;
  span.textContent = text;
  return span;
}}
function showMsg(kind, text) {{
  const box = document.getElementById('msgBox');
  if (!text) {{ box.className = 'msg'; box.textContent = ''; return; }}
  box.className = 'msg show ' + kind;
  box.textContent = text;
}}
function setBusy(busy) {{
  for (const id of ['seekBtn', 'raceBtn', 'probeBtn', 'addBtn']) {{
    const el = document.getElementById(id);
    if (el) el.disabled = busy;
  }}
}}
function renderLanSeek(rep) {{
  const box = document.getElementById('lanBox');
  if (!box) return;
  box.replaceChildren();
  if (!rep) {{
    box.className = 'muted';
    box.textContent = 'No LAN scan run yet. Tap "Seek LAN Server" to discover a server on the same Wi-Fi and test for router isolation.';
    return;
  }}
  box.className = '';
  const head = document.createElement('div');
  head.className = 'row';
  let badgeCls = 'ok';
  let badgeText = 'READY';
  if (rep.status === 'found') {{ badgeCls = 'live'; badgeText = 'FOUND ON LAN'; }}
  else if (rep.status === 'router_isolated') {{ badgeCls = 'warn'; badgeText = 'ROUTER ISOLATION DETECTED'; }}
  else if (rep.status === 'non_lan_network') {{ badgeCls = 'off'; badgeText = 'NOT ON PRIVATE LAN'; }}
  else if (rep.status === 'not_found') {{ badgeCls = 'off'; badgeText = 'NO LAN SERVER FOUND'; }}
  head.appendChild(makeBadge(badgeCls, badgeText));
  const title = document.createElement('strong');
  title.textContent = String(rep.headline || '');
  head.appendChild(title);
  box.appendChild(head);

  const meta = document.createElement('div');
  meta.className = 'muted';
  meta.style.marginTop = '6px';
  const parts = [];
  parts.push('Local LAN IP: ' + (rep.local_ip || 'none'));
  parts.push('Gateway: ' + (rep.gateway_ip ? (rep.gateway_ip + (rep.gateway_reachable ? ' (reachable)' : ' (no reply)')) : 'none'));
  parts.push('UDP replies: ' + String(rep.udp_replies || 0));
  parts.push('Peer RSTs: ' + String(rep.peer_rst_responses || 0));
  if (rep.arp_peer_count !== null && rep.arp_peer_count !== undefined) {{
    parts.push('ARP peers: ' + String(rep.arp_peer_count));
  }}
  meta.textContent = parts.join(' | ');
  box.appendChild(meta);

  if (rep.guidance) {{
    const note = document.createElement('div');
    note.className = rep.status === 'router_isolated' || rep.status === 'non_lan_network' ? 'tip warn' : 'tip';
    note.style.marginTop = '8px';
    note.textContent = String(rep.guidance);
    box.appendChild(note);
  }}
}}
async function apiPost(path, body) {{
  const headers = {{
    'content-type': 'application/json',
    'x-bridge-token': BRIDGE_TOKEN
  }};
  if (ALTCHA_ENABLED) {{
    if (!altchaUserVerified) {{
      const btn = document.getElementById('altchaBtn');
      if (btn) btn.focus();
      throw new Error('Tap "Verify you are human (ALTCHA PoW)" above first.');
    }}
    let token = altchaPayload;
    if (!token) token = await verifyAltcha(false);
    altchaPayload = '';
    headers['x-bridge-altcha'] = token;
  }}
  const res = await fetch(path, {{
    method: 'POST',
    headers,
    body: body === undefined ? undefined : JSON.stringify(body),
    cache: 'no-store'
  }});
  let data = {{}};
  try {{ data = await res.json(); }} catch (_) {{}}
  if (!res.ok) {{
    if (data.code === 'altcha_required') {{
      altchaPayload = '';
      altchaUserVerified = false;
      setAltchaUi('err', 'ALTCHA required - tap to verify again');
    }}
    throw new Error(data.error || ('HTTP ' + res.status));
  }}
  if (ALTCHA_ENABLED && altchaUserVerified) {{
    verifyAltcha(false).catch(() => {{}});
  }}
  return data;
}}
async function refresh() {{
  try {{
    const res = await fetch('/_bridge/api/status', {{ cache: 'no-store' }});
    if (!res.ok) throw new Error('HTTP ' + res.status);
    const data = await res.json();
    const activeBox = document.getElementById('activeBox');
    activeBox.replaceChildren();
    if (data.active) {{
      activeBox.appendChild(makeBadge('live', 'CONNECTED'));
      activeBox.appendChild(document.createTextNode(' ' + String(data.active.endpoint.name || '') + ' (' + String(data.active.endpoint.url || '') + ')'));
    }} else {{
      activeBox.appendChild(makeBadge('off', 'OFFLINE'));
      activeBox.appendChild(document.createTextNode(' No server reachable'));
    }}
    const probeMap = {{}};
    for (const p of (data.probes || [])) probeMap[p.id] = p;
    const list = document.getElementById('epList');
    list.replaceChildren();
    const eps = (data.config && data.config.endpoints) ? data.config.endpoints : [];
    for (const ep of eps) {{
      const p = probeMap[ep.id];
      const isActive = data.active && data.active.endpoint.id === ep.id;
      const isPinned = data.config && data.config.pinned_endpoint_id === ep.id;
      const el = document.createElement('div');
      el.className = 'ep';
      const info = document.createElement('div');
      const titleRow = document.createElement('div');
      const strong = document.createElement('strong');
      strong.textContent = String(ep.name || '');
      titleRow.appendChild(strong);
      if (isActive) {{ titleRow.appendChild(document.createTextNode(' ')); titleRow.appendChild(makeBadge('live', 'Active')); }}
      if (isPinned) {{ titleRow.appendChild(document.createTextNode(' ')); titleRow.appendChild(makeBadge('ok', 'Pinned')); }}
      if (p) {{ titleRow.appendChild(document.createTextNode(' ')); titleRow.appendChild(makeBadge(p.reachable ? 'live' : 'off', p.reachable ? 'Online' : 'Offline')); }}
      const sub = document.createElement('div');
      sub.className = 'muted';
      sub.textContent = String(ep.url || '') + (p ? ' | ' + String(p.detail || '') : '');
      info.appendChild(titleRow);
      info.appendChild(sub);
      const actions = document.createElement('div');
      actions.className = 'row';
      const useBtn = document.createElement('button');
      useBtn.type = 'button';
      useBtn.className = 'sec';
      useBtn.textContent = 'Use';
      useBtn.onclick = () => pinEndpoint(ep.id);
      actions.appendChild(useBtn);
      if (eps.length > 1) {{
        const rmBtn = document.createElement('button');
        rmBtn.type = 'button';
        rmBtn.className = 'danger';
        rmBtn.textContent = 'Remove';
        rmBtn.onclick = () => removeEndpoint(ep.id);
        actions.appendChild(rmBtn);
      }}
      el.appendChild(info);
      el.appendChild(actions);
      list.appendChild(el);
    }}
    renderLanSeek(data.lan_seek || null);
  }} catch (err) {{
    showMsg('err', 'Could not reach local bridge: ' + err.message);
  }}
}}
async function seekLan() {{
  setBusy(true);
  showMsg('ok', 'Seeking IdolFestive server on local LAN only (TTL=1) and checking router isolation...');
  try {{
    const data = await apiPost('/_bridge/api/seek');
    const rep = data.lan_seek || null;
    renderLanSeek(rep);
    if (data.active && rep && rep.status === 'found') {{
      showMsg('ok', 'Auto-connected to LAN server: ' + data.active.endpoint.name + ' (' + data.active.endpoint.url + ')');
    }} else if (rep && rep.status === 'router_isolated') {{
      showMsg('warn', 'Router AP / Client Isolation suspected! Enter your server IP:port below (keep the game open in the background).');
      const urlInput = document.getElementById('newUrl');
      if (urlInput) urlInput.focus();
    }} else if (rep && rep.status === 'non_lan_network') {{
      showMsg('warn', 'Not on a private Wi-Fi / LAN network. Connect to local Wi-Fi or enter a server URL below.');
    }} else {{
      showMsg('warn', 'No IdolFestive server responded on local LAN. Enter your server IP:port below (keep the game open in the background).');
    }}
  }} catch (err) {{
    showMsg('err', 'LAN seek failed: ' + err.message);
  }} finally {{
    setBusy(false);
    await refresh();
  }}
}}
async function raceFastest() {{
  setBusy(true);
  showMsg('ok', 'Racing all server links...');
  try {{
    const data = await apiPost('/_bridge/api/race');
    if (data.warning) showMsg('warn', data.warning);
    else if (data.active) showMsg('ok', 'Connected to ' + data.active.endpoint.name + ' (' + data.active.endpoint.url + ')');
    else showMsg('err', 'No configured server responded.');
  }} catch (err) {{
    showMsg('err', 'Race failed: ' + err.message);
  }} finally {{
    setBusy(false);
    await refresh();
  }}
}}
async function probeAll() {{
  setBusy(true);
  showMsg('ok', 'Probing all configured links...');
  try {{
    const data = await apiPost('/_bridge/api/probe');
    const online = (data.probes || []).filter(p => p.reachable).length;
    showMsg(online > 0 ? 'ok' : 'err', 'Probe complete: ' + online + ' of ' + (data.probes || []).length + ' links reachable.');
  }} catch (err) {{
    showMsg('err', 'Probe failed: ' + err.message);
  }} finally {{
    setBusy(false);
    await refresh();
  }}
}}
async function pinEndpoint(id) {{
  setBusy(true);
  try {{
    const data = await apiPost('/_bridge/api/select', {{ endpoint_id: id }});
    if (data.warning) showMsg('warn', data.warning);
    else if (data.active) showMsg('ok', 'Active server: ' + data.active.endpoint.name + ' (' + data.active.endpoint.url + ')');
    else showMsg('err', 'Selected server is unreachable.');
  }} catch (err) {{
    showMsg('err', 'Switch failed: ' + err.message);
  }} finally {{
    setBusy(false);
    await refresh();
  }}
}}
async function addEndpoint(ev) {{
  if (ev) ev.preventDefault();
  const nameEl = document.getElementById('newName');
  const urlEl = document.getElementById('newUrl');
  const name = nameEl.value.trim();
  const url = urlEl.value.trim();
  if (!url) {{ showMsg('err', 'Enter a server URL or IP:port first.'); return; }}
  setBusy(true);
  showMsg('ok', 'Adding and probing ' + url + '...');
  try {{
    const data = await apiPost('/_bridge/api/endpoints/add', {{ name, url }});
    nameEl.value = '';
    urlEl.value = '';
    if (data.warning) showMsg('warn', data.warning);
    else if (data.active) showMsg('ok', 'Added & connected to ' + data.active.endpoint.name + ' (' + data.active.endpoint.url + ')');
    else showMsg('warn', 'Added link, but no configured servers are reachable yet. Check server status and tap Probe All Links.');
  }} catch (err) {{
    showMsg('err', 'Could not add link: ' + err.message);
  }} finally {{
    setBusy(false);
    await refresh();
  }}
}}
async function removeEndpoint(id) {{
  setBusy(true);
  try {{
    const data = await apiPost('/_bridge/api/endpoints/remove', {{ endpoint_id: id }});
    showMsg(data.warning ? 'warn' : 'ok', data.warning || 'Removed server link.');
  }} catch (err) {{
    showMsg('err', 'Remove failed: ' + err.message);
  }} finally {{
    setBusy(false);
    await refresh();
  }}
}}
refresh();
</script>
</body>
</html>"##,
        listen = listen,
        csrf_token = csrf_token,
        altcha_enabled_js = altcha_enabled_js,
        altcha_hidden_style = altcha_hidden_style
    ))
}
