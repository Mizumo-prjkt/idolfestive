#![allow(non_snake_case)]

pub mod altcha;
pub mod config;
pub mod lan_seeker;
pub mod notify;
pub mod router;
pub mod unity_errors;

use anyhow::{Context, Result};
use config::{BridgeConfig, resolve_default_config_path};
use notify::BridgeNotifier;
use parking_lot::Mutex;
use router::{BridgeState, build_bridge_router};
use std::ffi::{CStr, c_char, c_int};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use tokio::net::TcpListener;
use tokio::sync::Notify;

pub struct BridgeHandle {
    pub listen_addr: SocketAddr,
    pub state: Arc<BridgeState>,
    shutdown: Arc<Notify>,
    join: Option<tokio::task::JoinHandle<()>>,
    unity_error_join: Option<tokio::task::JoinHandle<()>>,
}

impl BridgeHandle {
    pub async fn start(
        config_path: PathBuf,
        config: BridgeConfig,
        notifier: Arc<dyn BridgeNotifier>,
    ) -> Result<Self> {
        config.validate()?;
        let bind_addr: SocketAddr = config
            .listen_addr
            .parse()
            .with_context(|| format!("invalid bridge listen_addr '{}'", config.listen_addr))?;

        let listener = TcpListener::bind(bind_addr)
            .await
            .with_context(|| format!("failed to bind bridge listener on {}", bind_addr))?;
        let actual_addr = listener.local_addr()?;

        let state = BridgeState::new(config_path, config, notifier);
        state.config.write().listen_addr = actual_addr.to_string();

        // Run initial concurrent race so the fastest live upstream is ready immediately.
        let initial_up = state.race_and_select_upstream(None, true, false).await;
        if initial_up.is_none() && state.config.read().lan_auto_seek {
            let _ = state.seek_lan_and_autoconnect(true).await;
        }

        let shutdown = Arc::new(Notify::new());
        let shutdown_rx = shutdown.clone();
        let app = build_bridge_router(state.clone());

        let join = tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    shutdown_rx.notified().await;
                })
                .await;
        });

        let unity_error_join =
            unity_errors::spawn_unity_error_collector(state.clone(), shutdown.clone());

        Ok(Self {
            listen_addr: actual_addr,
            state,
            shutdown,
            join: Some(join),
            unity_error_join: Some(unity_error_join),
        })
    }

    pub fn trigger_shutdown(&self) {
        self.shutdown.notify_waiters();
    }

    pub async fn shutdown(mut self) {
        self.shutdown.notify_waiters();
        if let Some(j) = self.join.take() {
            let _ = j.await;
        }
        if let Some(j) = self.unity_error_join.take() {
            let _ = j.await;
        }
    }
}

struct BackgroundBridgeRuntime {
    shutdown: Arc<Notify>,
    thread: Option<std::thread::JoinHandle<()>>,
}

static GLOBAL_BRIDGE: OnceLock<Mutex<Option<BackgroundBridgeRuntime>>> = OnceLock::new();

fn global_bridge_cell() -> &'static Mutex<Option<BackgroundBridgeRuntime>> {
    GLOBAL_BRIDGE.get_or_init(|| Mutex::new(None))
}

fn start_background_bridge(config_path: PathBuf, notifier: Arc<dyn BridgeNotifier>) -> bool {
    let mut guard = global_bridge_cell().lock();
    if guard.is_some() {
        return true;
    }

    let shutdown = Arc::new(Notify::new());
    let shutdown_bg = shutdown.clone();
    if config::seed_bridge_config_from_running_apk_if_missing(&config_path) {
        notifier.log_info(&format!(
            "Seeded {} from running APK assets",
            config_path.display()
        ));
    }
    let cfg = BridgeConfig::load_or_default(&config_path);

    let handle = std::thread::Builder::new()
        .name("idolfestive-bridge".to_string())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(err) => {
                    notifier.log_warn(&format!("Failed creating bridge runtime: {}", err));
                    return;
                }
            };
            rt.block_on(async move {
                match BridgeHandle::start(config_path, cfg, notifier.clone()).await {
                    Ok(bridge) => {
                        notifier.log_info(&format!(
                            "IdolFestive Bridge listening on http://{}",
                            bridge.listen_addr
                        ));
                        shutdown_bg.notified().await;
                        bridge.shutdown().await;
                        notifier.log_info("IdolFestive Bridge stopped cleanly");
                    }
                    Err(err) => {
                        notifier.log_warn(&format!("IdolFestive Bridge failed to start: {}", err));
                        notifier.show_toast("IdolFestive Bridge: Failed to bind local bridge port");
                    }
                }
            });
        });

    match handle {
        Ok(thread) => {
            *guard = Some(BackgroundBridgeRuntime {
                shutdown,
                thread: Some(thread),
            });
            true
        }
        Err(_) => false,
    }
}

fn stop_background_bridge() {
    if let Some(mut rt) = global_bridge_cell().lock().take() {
        rt.shutdown.notify_waiters();
        if let Some(thread) = rt.thread.take() {
            let _ = thread.join();
        }
    }
}

/// C ABI entrypoint for standalone wrapper apps or native tests.
/// Returns 1 on success, 0 on failure.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn idolfestive_bridge_start(config_path_utf8: *const c_char) -> c_int {
    let path = if config_path_utf8.is_null() {
        resolve_default_config_path()
    } else {
        match unsafe { CStr::from_ptr(config_path_utf8) }.to_str() {
            Ok(s) if !s.trim().is_empty() => PathBuf::from(s.trim()),
            _ => resolve_default_config_path(),
        }
    };

    #[cfg(target_os = "android")]
    let notifier: Arc<dyn BridgeNotifier> = Arc::new(notify::android_jni::AndroidNotifier);
    #[cfg(not(target_os = "android"))]
    let notifier: Arc<dyn BridgeNotifier> = notify::RecordingNotifier::new();

    if start_background_bridge(path, notifier) {
        1
    } else {
        0
    }
}

/// C ABI shutdown entrypoint for standalone wrapper apps.
#[unsafe(no_mangle)]
pub extern "C" fn idolfestive_bridge_stop() {
    stop_background_bridge();
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn JNI_OnLoad(
    vm: *mut notify::android_jni::JavaVM,
    _reserved: *mut std::ffi::c_void,
) -> c_int {
    let is_unity = unsafe { notify::android_jni::init_unity_toast_hook(vm) };
    if is_unity {
        let cfg_path = resolve_default_config_path();
        let notifier: Arc<dyn BridgeNotifier> = Arc::new(notify::android_jni::AndroidNotifier);
        let _ = start_background_bridge(cfg_path, notifier);
    }
    notify::android_jni::JNI_VERSION_1_6
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn JNI_OnUnload(
    vm: *mut notify::android_jni::JavaVM,
    _reserved: *mut std::ffi::c_void,
) {
    stop_background_bridge();
    unsafe { notify::android_jni::release_unity_toast_hook(vm) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::UpstreamEndpoint;
    use crate::notify::RecordingNotifier;
    use axum::http::StatusCode;
    use axum::routing::get;
    use axum::routing::post;
    use tokio::time::Duration;

    async fn spawn_mock_idolfestive(
        tag: &'static str,
        delay_ms: u64,
    ) -> (SocketAddr, Arc<Notify>, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(Notify::new());
        let stop_rx = stop.clone();

        let app = axum::Router::new()
            .route(
                "/healthz",
                get(move || async move {
                    if delay_ms > 0 {
                        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    }
                    axum::Json(serde_json::json!({ "status": "ok", "tag": tag }))
                }),
            )
            .route(
                "/ep/startup/fetchBootstrap",
                post(move || async move {
                    axum::Json(serde_json::json!({ "served_by": tag }))
                }),
            );

        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    stop_rx.notified().await;
                })
                .await;
        });
        (addr, stop, handle)
    }

    #[tokio::test]
    async fn bridge_prioritizes_fastest_responder_fails_over_and_emits_403_caution_when_all_down() {
        let (slow_addr, slow_stop, slow_h) = spawn_mock_idolfestive("slow_lan", 180).await;
        let (fast_addr, fast_stop, fast_h) = spawn_mock_idolfestive("fast_termux", 0).await;

        let tmp_cfg = std::env::temp_dir().join(format!(
            "idolfestive_bridge_test_{}.json",
            std::process::id()
        ));
        let mut cfg = BridgeConfig::with_endpoints(
            "127.0.0.1:0",
            vec![
                UpstreamEndpoint {
                    id: "dead".into(),
                    name: "Dead Server".into(),
                    url: "http://127.0.0.1:1".into(),
                    cdn_url: None,
                    enabled: true,
                },
                UpstreamEndpoint {
                    id: "slow".into(),
                    name: "Slow LAN".into(),
                    url: format!("http://{}", slow_addr),
                    cdn_url: None,
                    enabled: true,
                },
                UpstreamEndpoint {
                    id: "fast".into(),
                    name: "Fast Termux".into(),
                    url: format!("http://{}", fast_addr),
                    cdn_url: None,
                    enabled: true,
                },
            ],
        );
        // Disable LAN auto-seek in this deterministic failover/403 unit test so a live host server cannot interfere.
        cfg.lan_auto_seek = false;

        let notifier = RecordingNotifier::new();
        let bridge = BridgeHandle::start(tmp_cfg.clone(), cfg, notifier.clone())
            .await
            .expect("start bridge");

        // 1. First healthy responder (fast_termux) must win the race and emit a Toast.
        let active = bridge.state.active_endpoint().expect("active endpoint");
        assert_eq!(active.id, "fast");
        assert!(
            notifier
                .snapshot()
                .iter()
                .any(|t| t.contains("Connected to Fast Termux")),
            "expected connection Toast, got: {:?}",
            notifier.snapshot()
        );

        let client = reqwest::Client::new();
        let rpc_url = format!("http://{}/ep/startup/fetchBootstrap", bridge.listen_addr);
        let resp_bytes = client
            .post(&rpc_url)
            .body("{}")
            .send()
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap();
        let resp: serde_json::Value = serde_json::from_slice(&resp_bytes).unwrap();
        assert_eq!(resp["served_by"], "fast_termux");

        // 2. Telemetry paths are intercepted locally with 200 OK.
        let tel = client
            .post(format!(
                "http://{}/telemetry/firebase/ping",
                bridge.listen_addr
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(tel.status(), StatusCode::OK);

        // 3. Kill fast server -> bridge silently fails over to slow_lan and emits switch Toast.
        fast_stop.notify_waiters();
        let _ = fast_h.await;

        let resp2_bytes = client
            .post(&rpc_url)
            .body("{}")
            .send()
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap();
        let resp2: serde_json::Value = serde_json::from_slice(&resp2_bytes).unwrap();
        assert_eq!(resp2["served_by"], "slow_lan");
        assert!(
            notifier
                .snapshot()
                .iter()
                .any(|t| t.contains("Switched to Slow LAN")),
            "expected failover Toast, got: {:?}",
            notifier.snapshot()
        );

        // 4. Kill last remaining server -> bridge emits native SIFAS HTTP 403 Caution popup JSON.
        slow_stop.notify_waiters();
        let _ = slow_h.await;

        let down_resp = client.post(&rpc_url).body("{}").send().await.unwrap();
        assert_eq!(down_resp.status(), StatusCode::FORBIDDEN);
        let caution_bytes = down_resp.bytes().await.unwrap();
        let caution: serde_json::Value = serde_json::from_slice(&caution_bytes).unwrap();
        assert_eq!(caution["caution_type"], 20);
        assert_eq!(caution["caution_scene"], 0);
        assert_eq!(caution["title"], "Server Connection Lost");
        assert!(
            caution["message"]
                .as_str()
                .unwrap_or("")
                .contains("/_bridge/")
        );

        bridge.shutdown().await;
        let _ = std::fs::remove_file(&tmp_cfg);
    }

    #[tokio::test]
    async fn bridge_switcher_add_probe_auto_normalizes_bare_host_and_unpins_dead_server() {
        let (live_addr, live_stop, live_h) = spawn_mock_idolfestive("added_pc", 0).await;

        let tmp_cfg = std::env::temp_dir().join(format!(
            "idolfestive_bridge_switcher_test_{}.json",
            std::process::id()
        ));
        let mut cfg = BridgeConfig::with_endpoints(
            "127.0.0.1:0",
            vec![UpstreamEndpoint {
                id: "dead_local".into(),
                name: "Termux / Local Server".into(),
                url: "http://127.0.0.1:1".into(),
                cdn_url: None,
                enabled: true,
            }],
        );
        // Simulate user having previously pinned the offline server.
        cfg.pinned_endpoint_id = Some("dead_local".into());
        cfg.lan_auto_seek = false;

        let notifier = RecordingNotifier::new();
        let bridge = BridgeHandle::start(tmp_cfg.clone(), cfg, notifier.clone())
            .await
            .expect("start bridge");
        assert!(bridge.state.active_endpoint().is_none());

        let client = reqwest::Client::new();
        let token = bridge.state.csrf_token.clone();

        // Security check: missing token, cross-origin, and DNS-rebound Host headers must be rejected.
        let unauth_resp = client
            .post(format!(
                "http://{}/_bridge/api/endpoints/add",
                bridge.listen_addr
            ))
            .header("content-type", "application/json")
            .body(serde_json::json!({ "name": "Evil", "url": format!("{}", live_addr) }).to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(unauth_resp.status(), StatusCode::FORBIDDEN);

        let xorigin_resp = client
            .post(format!(
                "http://{}/_bridge/api/endpoints/add",
                bridge.listen_addr
            ))
            .header("content-type", "application/json")
            .header("x-bridge-token", &token)
            .header("origin", "https://evil.example")
            .body(serde_json::json!({ "name": "Evil", "url": format!("{}", live_addr) }).to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(xorigin_resp.status(), StatusCode::FORBIDDEN);

        let rebind_resp = client
            .get(format!("http://{}/_bridge/", bridge.listen_addr))
            .header("host", format!("evil.example:{}", bridge.listen_addr.port()))
            .send()
            .await
            .unwrap();
        assert_eq!(rebind_resp.status(), StatusCode::FORBIDDEN);

        let ui_resp = client
            .get(format!("http://{}/_bridge/", bridge.listen_addr))
            .send()
            .await
            .unwrap();
        assert_eq!(ui_resp.status(), StatusCode::OK);
        assert_eq!(
            ui_resp
                .headers()
                .get("x-frame-options")
                .and_then(|v| v.to_str().ok()),
            Some("DENY")
        );
        assert!(ui_resp.headers().contains_key("content-security-policy"));
        let ui_html = String::from_utf8(ui_resp.bytes().await.unwrap().to_vec()).unwrap();
        assert!(!ui_html.contains("innerHTML"));

        // Helper to fetch and solve a live single-use ALTCHA challenge from the bridge.
        async fn solve_bridge_altcha(client: &reqwest::Client, listen_addr: SocketAddr) -> String {
            use base64::Engine as _;
            let ch_bytes = client
                .get(format!(
                    "http://{}/_bridge/api/altcha/challenge",
                    listen_addr
                ))
                .send()
                .await
                .unwrap()
                .bytes()
                .await
                .unwrap();
            let ch: crate::altcha::BridgeAltchaChallenge =
                serde_json::from_slice(&ch_bytes).unwrap();
            for n in 0..=ch.maxnumber {
                if crate::altcha::sha256_hex_salted(&ch.salt, n) == ch.challenge {
                    let payload = crate::altcha::BridgeAltchaPayload {
                        algorithm: ch.algorithm,
                        challenge: ch.challenge,
                        number: n,
                        salt: ch.salt,
                        signature: ch.signature,
                        took: Some(1),
                    };
                    return base64::engine::general_purpose::STANDARD
                        .encode(serde_json::to_vec(&payload).unwrap());
                }
            }
            panic!("ALTCHA challenge had no solution within maxnumber");
        }

        // Security check: valid X-Bridge-Token WITHOUT X-Bridge-Altcha must be rejected.
        let no_altcha_resp = client
            .post(format!(
                "http://{}/_bridge/api/endpoints/add",
                bridge.listen_addr
            ))
            .header("content-type", "application/json")
            .header("x-bridge-token", &token)
            .body(serde_json::json!({ "name": "NoAltcha", "url": format!("{}", live_addr) }).to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(no_altcha_resp.status(), StatusCode::FORBIDDEN);

        // Add bare host:port WITHOUT http:// -> must auto-normalize, unpin dead server, probe all, and connect!
        let altcha_add = solve_bridge_altcha(&client, bridge.listen_addr).await;
        let add_resp = client
            .post(format!(
                "http://{}/_bridge/api/endpoints/add",
                bridge.listen_addr
            ))
            .header("content-type", "application/json")
            .header("x-bridge-token", &token)
            .header("x-bridge-altcha", &altcha_add)
            .body(
                serde_json::json!({
                    "name": "LAN PC",
                    "url": format!("{}", live_addr)
                })
                .to_string(),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(add_resp.status(), StatusCode::OK);
        let added: serde_json::Value =
            serde_json::from_slice(&add_resp.bytes().await.unwrap()).unwrap();
        assert_eq!(added["status"], "connected");
        assert_eq!(added["active"]["endpoint"]["name"], "LAN PC");
        assert_eq!(
            added["active"]["endpoint"]["url"],
            format!("http://{}", live_addr)
        );
        assert_eq!(added["probes"].as_array().unwrap().len(), 2);

        // Replaying the same single-use ALTCHA payload must be rejected.
        let replay_resp = client
            .post(format!(
                "http://{}/_bridge/api/endpoints/remove",
                bridge.listen_addr
            ))
            .header("content-type", "application/json")
            .header("x-bridge-token", &token)
            .header("x-bridge-altcha", &altcha_add)
            .body(serde_json::json!({ "endpoint_id": "dead_local" }).to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(replay_resp.status(), StatusCode::FORBIDDEN);

        // Verify persisted config on disk has both endpoints and unpinned dead_local.
        let reloaded = BridgeConfig::load_or_default(&tmp_cfg);
        assert_eq!(reloaded.endpoints.len(), 2);
        assert!(reloaded.pinned_endpoint_id.is_none());

        // Verify remove endpoint works cleanly with a fresh ALTCHA challenge.
        let altcha_rm = solve_bridge_altcha(&client, bridge.listen_addr).await;
        let rm_resp = client
            .post(format!(
                "http://{}/_bridge/api/endpoints/remove",
                bridge.listen_addr
            ))
            .header("content-type", "application/json")
            .header("x-bridge-token", &token)
            .header("x-bridge-altcha", &altcha_rm)
            .body(serde_json::json!({ "endpoint_id": "dead_local" }).to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(rm_resp.status(), StatusCode::OK);
        assert_eq!(BridgeConfig::load_or_default(&tmp_cfg).endpoints.len(), 1);

        live_stop.notify_waiters();
        let _ = live_h.await;
        bridge.shutdown().await;
        let _ = std::fs::remove_file(&tmp_cfg);
    }

    #[tokio::test]
    async fn bridge_lan_seeker_autoconnects_and_403_caution_advises_keeping_app_open() {
        // 1. Spawn mock IdolFestive HTTP server with /healthz reporting service = idolfestive
        let http_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let http_port = http_listener.local_addr().unwrap().port();
        let http_stop = Arc::new(Notify::new());
        let http_stop_rx = http_stop.clone();
        let app = axum::Router::new()
            .route(
                "/healthz",
                get(|| async {
                    axum::Json(serde_json::json!({
                        "status": "ok",
                        "service": "idolfestive",
                        "region_mode": "en"
                    }))
                }),
            )
            .route(
                "/ep/ping",
                post(|| async { axum::Json(serde_json::json!({ "ok": true })) }),
            );
        let http_h = tokio::spawn(async move {
            let _ = axum::serve(http_listener, app)
                .with_graceful_shutdown(async move {
                    http_stop_rx.notified().await;
                })
                .await;
        });

        // 2. Spawn mock LAN UDP discovery beacon on an ephemeral port
        let beacon_sock = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let beacon_port = beacon_sock.local_addr().unwrap().port();
        let beacon_h = tokio::spawn(async move {
            let mut buf = [0u8; 512];
            while let Ok((len, src)) = beacon_sock.recv_from(&mut buf).await {
                if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&buf[..len])
                    && val["magic"] == crate::lan_seeker::SEEK_MAGIC
                    && val["lan_only"] == true
                {
                    let reply = serde_json::json!({
                        "magic": crate::lan_seeker::HOST_MAGIC,
                        "nonce": val["nonce"],
                        "service": "idolfestive",
                        "group_name": "Nijigasaki LAN",
                        "http_port": http_port,
                        "region_mode": "en",
                        "lan_only": true
                    });
                    let _ = beacon_sock
                        .send_to(&serde_json::to_vec(&reply).unwrap(), src)
                        .await;
                }
            }
        });

        // 3. Start bridge configured only with a dead endpoint, with lan_auto_seek enabled
        let tmp_cfg = std::env::temp_dir().join(format!(
            "idolfestive_bridge_lan_seek_test_{}.json",
            std::process::id()
        ));
        let mut cfg = BridgeConfig::with_endpoints(
            "127.0.0.1:0",
            vec![UpstreamEndpoint {
                id: "dead_only".into(),
                name: "Old Server".into(),
                url: "http://127.0.0.1:1".into(),
                cdn_url: None,
                enabled: true,
            }],
        );
        cfg.lan_auto_seek = true;
        cfg.lan_discovery_port = beacon_port;

        let notifier = RecordingNotifier::new();
        let bridge = BridgeHandle::start(tmp_cfg.clone(), cfg, notifier.clone())
            .await
            .expect("start bridge");

        // Must have auto-discovered Nijigasaki LAN and auto-connected!
        let active = bridge.state.active_endpoint().expect("auto-discovered active");
        assert_eq!(active.url, format!("http://127.0.0.1:{}", http_port));
        assert!(active.name.contains("Nijigasaki LAN"));

        let last_seek = bridge.state.last_lan_seek.read().clone().expect("lan seek report");
        assert_eq!(last_seek.status, crate::lan_seeker::LanSeekStatus::Found);
        assert!(last_seek.lan_only_enforced);

        // Verify 403 Caution popup when router isolation is suspected explicitly advises:
        // - LAN-only / no internet escape
        // - Enter via /_bridge/ web endpoint
        // - DO NOT close the game while opening the browser
        let isolated_report = crate::lan_seeker::LanSeekReport {
            status: crate::lan_seeker::LanSeekStatus::RouterIsolated,
            lan_only_enforced: true,
            local_ip: Some("192.168.1.42".into()),
            gateway_ip: Some("192.168.1.1".into()),
            gateway_reachable: true,
            subnet_broadcast: Some("192.168.1.255".into()),
            udp_replies: 0,
            peer_rst_responses: 0,
            arp_peer_count: Some(0),
            router_isolation_suspected: true,
            discovered: vec![],
            headline: "Router Client / AP Isolation detected on this Wi-Fi".into(),
            guidance: "Isolated".into(),
        };
        let caution_resp = crate::router::disconnect_caution_response(
            &bridge.state.config.read(),
            &[],
            Some(&isolated_report),
        );
        assert_eq!(caution_resp.status(), StatusCode::FORBIDDEN);
        let body = axum::body::to_bytes(caution_resp.into_body(), 16_384)
            .await
            .unwrap();
        let caution: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let msg = caution["message"].as_str().unwrap_or("");
        assert!(msg.contains("AP Isolation") || msg.contains("isolates"));
        assert!(msg.contains("/_bridge/"));
        assert!(msg.contains("DO NOT close"));
        assert!(msg.contains("local LAN") || msg.contains("internet"));

        beacon_h.abort();
        http_stop.notify_waiters();
        let _ = http_h.await;
        bridge.shutdown().await;
        let _ = std::fs::remove_file(&tmp_cfg);
    }

    #[tokio::test]
    async fn bridge_captures_strips_billing_headers_forwards_private_exchange_and_blocks_cross_origin() {
        use axum::http::HeaderMap;
        use axum::response::IntoResponse;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_addr = listener.local_addr().unwrap();
        let stop = Arc::new(Notify::new());
        let stop_rx = stop.clone();

        let app = axum::Router::new()
            .route(
                "/healthz",
                get(|| async { axum::Json(serde_json::json!({ "status": "ok" })) }),
            )
            .route(
                "/ep/login/login",
                post(|| async {
                    (
                        StatusCode::OK,
                        [
                            ("x-idolfestive-user-id", "605593146"),
                            ("x-idolfestive-billing-token", "signed_tok_abc123"),
                            ("x-idolfestive-locale", "en"),
                        ],
                        axum::Json(serde_json::json!({ "ok": true })),
                    )
                        .into_response()
                }),
            )
            .route(
                "/api/client-billing/offer",
                get(|headers: HeaderMap, axum::extract::RawQuery(q): axum::extract::RawQuery| async move {
                    let uid = headers
                        .get("x-idolfestive-user-id")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    let tok = headers
                        .get("x-idolfestive-billing-token")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    let loc = headers
                        .get("x-idolfestive-locale")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    let fwd = headers
                        .get("x-forwarded-host")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    axum::Json(serde_json::json!({
                        "ok": true,
                        "uid": uid,
                        "token": tok,
                        "locale": loc,
                        "forwarded_host": fwd,
                        "query": q.unwrap_or_default(),
                    }))
                }),
            );

        let srv_h = tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    stop_rx.notified().await;
                })
                .await;
        });

        let tmp_cfg = std::env::temp_dir().join(format!(
            "idolfestive_bridge_billing_test_{}.json",
            std::process::id()
        ));
        let mut cfg = BridgeConfig::with_endpoints(
            "127.0.0.1:0",
            vec![UpstreamEndpoint {
                id: "local".into(),
                name: "Local Server".into(),
                url: format!("http://{}", server_addr),
                cdn_url: None,
                enabled: true,
            }],
        );
        cfg.lan_auto_seek = false;

        let notifier = RecordingNotifier::new();
        let bridge = BridgeHandle::start(tmp_cfg.clone(), cfg, notifier)
            .await
            .expect("start bridge");
        let client = reqwest::Client::new();

        // 1. Proxied KLab RPC captures X-IdolFestive-* billing session headers and strips them from Unity response.
        let login_resp = client
            .post(format!("http://{}/ep/login/login", bridge.listen_addr))
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(login_resp.status(), StatusCode::OK);
        assert!(login_resp.headers().get("x-idolfestive-billing-token").is_none());
        assert!(login_resp.headers().get("x-idolfestive-user-id").is_none());
        assert!(login_resp.headers().get("x-idolfestive-locale").is_none());

        // 2. Loopback /_billing/offer forwards the captured credentials and X-Forwarded-Host upstream.
        let offer_resp = client
            .get(format!(
                "http://{}/_billing/offer?sku=idolfestive_pass_30d",
                bridge.listen_addr
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(offer_resp.status(), StatusCode::OK);
        let offer_json: serde_json::Value =
            serde_json::from_slice(&offer_resp.bytes().await.unwrap()).unwrap();
        assert_eq!(offer_json["uid"], "605593146");
        assert_eq!(offer_json["token"], "signed_tok_abc123");
        assert_eq!(offer_json["locale"], "en");
        assert_eq!(offer_json["forwarded_host"], server_addr.to_string());
        assert_eq!(offer_json["query"], "sku=idolfestive_pass_30d");

        // 3. Browser cross-origin, Sec-Fetch-Site, and DNS-rebound Host calls are blocked.
        let bad_origin = client
            .get(format!(
                "http://{}/_billing/offer?sku=idolfestive_pass_30d",
                bridge.listen_addr
            ))
            .header("origin", "https://evil.example")
            .send()
            .await
            .unwrap();
        assert_eq!(bad_origin.status(), StatusCode::FORBIDDEN);

        let bad_sfs = client
            .get(format!(
                "http://{}/_billing/offer?sku=idolfestive_pass_30d",
                bridge.listen_addr
            ))
            .header("sec-fetch-site", "cross-site")
            .send()
            .await
            .unwrap();
        assert_eq!(bad_sfs.status(), StatusCode::FORBIDDEN);

        let bad_host = client
            .get(format!(
                "http://{}/_billing/offer?sku=idolfestive_pass_30d",
                bridge.listen_addr
            ))
            .header("host", format!("evil.example:{}", bridge.listen_addr.port()))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_host.status(), StatusCode::FORBIDDEN);

        stop.notify_waiters();
        let _ = srv_h.await;
        bridge.shutdown().await;
        let _ = std::fs::remove_file(&tmp_cfg);
    }

    #[tokio::test]
    async fn bridge_forwards_captured_unity_errors_with_last_rpc_to_upstream() {
        let received = Arc::new(Mutex::new(Vec::<String>::new()));
        let recv_clone = received.clone();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let srv_addr = listener.local_addr().unwrap();
        let stop = Arc::new(Notify::new());
        let stop_rx = stop.clone();

        let app = axum::Router::new()
            .route(
                "/healthz",
                get(|| async { axum::Json(serde_json::json!({ "status": "ok" })) }),
            )
            .route(
                "/present/fetch",
                post(|| async { axum::Json(serde_json::json!({ "present_items": [] })) }),
            )
            .route(
                "/telemetry/unity/error",
                post(move |body: axum::body::Bytes| {
                    let recv = recv_clone.clone();
                    async move {
                        recv.lock()
                            .push(String::from_utf8_lossy(&body).to_string());
                        (
                            StatusCode::ACCEPTED,
                            axum::Json(serde_json::json!({ "status": "accepted" })),
                        )
                    }
                }),
            );

        let srv_h = tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    stop_rx.notified().await;
                })
                .await;
        });

        let tmp_cfg = std::env::temp_dir().join(format!(
            "idolfestive_bridge_unity_err_test_{}.json",
            std::process::id()
        ));
        let mut cfg = BridgeConfig::with_endpoints(
            "127.0.0.1:0",
            vec![UpstreamEndpoint {
                id: "local".into(),
                name: "Local Test Server".into(),
                url: format!("http://{}", srv_addr),
                cdn_url: None,
                enabled: true,
            }],
        );
        cfg.lan_auto_seek = false;

        let bridge = BridgeHandle::start(tmp_cfg.clone(), cfg, RecordingNotifier::new())
            .await
            .expect("start bridge");

        // Trigger a game RPC through the bridge so `last_rpc_path` is recorded.
        let client = reqwest::Client::new();
        let rpc_resp = client
            .post(format!("http://{}/present/fetch", bridge.listen_addr))
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(rpc_resp.status(), StatusCode::OK);

        let report = unity_errors::record_and_forward_unity_error(
            &bridge.state,
            "Unity".to_string(),
            "KeyNotFoundException: missing key 101".to_string(),
            "[E/Unity] KeyNotFoundException: missing key 101\n[E/Unity]   at PresentBox.Show()".to_string(),
        )
        .await;
        assert!(report.forwarded);
        assert_eq!(report.last_rpc.as_deref(), Some("/present/fetch"));

        let uploads = received.lock().clone();
        assert_eq!(uploads.len(), 1);
        assert!(uploads[0].contains("Last RPC: /present/fetch"));
        assert!(uploads[0].contains("KeyNotFoundException: missing key 101"));

        // Verify bridge status API exposes captured Unity error count and list.
        let err_list_text = client
            .get(format!("http://{}/_bridge/api/unity-errors", bridge.listen_addr))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        let err_list: serde_json::Value = serde_json::from_str(&err_list_text).unwrap();
        assert_eq!(err_list["count"].as_u64(), Some(1));
        assert_eq!(err_list["last_rpc"].as_str(), Some("/present/fetch"));

        stop.notify_waiters();
        let _ = srv_h.await;
        bridge.shutdown().await;
        let _ = std::fs::remove_file(&tmp_cfg);
    }
}
