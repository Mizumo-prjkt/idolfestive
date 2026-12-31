use axum::Router;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path as AxumPath, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{any, get, post};
use chrono::Utc;
use idolfestive_core::generate_random_token_hex;
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime};
use tracing::{debug, info, warn};

use crate::state::AppState;

/// Cap individual crash/minidump uploads at 4 MiB so local storage cannot be exhausted.
const MAX_TELEMETRY_PAYLOAD_BYTES: usize = 4 * 1024 * 1024;
/// Security best practice: cap cumulative `crashes/` disk usage at 256 MiB and prune
/// oldest files first so unauthenticated telemetry uploads cannot fill host/Termux storage.
const MAX_CRASH_DIR_TOTAL_BYTES: u64 = 256 * 1024 * 1024;
const TELEMETRY_IP_WINDOW: Duration = Duration::from_secs(60);
const TELEMETRY_IP_MAX_UPLOADS_PER_WINDOW: usize = 20;

static TELEMETRY_RATE_LIMIT: OnceLock<Mutex<HashMap<String, VecDeque<Instant>>>> = OnceLock::new();

fn allow_telemetry_upload_for_ip(client_ip: &str) -> bool {
    let map = TELEMETRY_RATE_LIMIT.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock();
    let now = Instant::now();
    let window = guard.entry(client_ip.to_string()).or_default();
    while let Some(&oldest) = window.front() {
        if now.duration_since(oldest) >= TELEMETRY_IP_WINDOW {
            window.pop_front();
        } else {
            break;
        }
    }
    if window.len() >= TELEMETRY_IP_MAX_UPLOADS_PER_WINDOW {
        return false;
    }
    window.push_back(now);
    true
}

fn enforce_crash_dir_quota(crash_dir: &Path, incoming_bytes: u64, max_total_bytes: u64) {
    let Ok(entries) = fs::read_dir(crash_dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    let mut total: u64 = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let len = meta.len();
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        total = total.saturating_add(len);
        files.push((path, len, mtime));
    }
    if total.saturating_add(incoming_bytes) <= max_total_bytes {
        return;
    }
    files.sort_by_key(|(_, _, mtime)| *mtime);
    for (path, len, _) in files {
        if total.saturating_add(incoming_bytes) <= max_total_bytes {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        // Firebase Installations (FIS) local stub (both /telemetry/fis/* and compact DEX /t/f/*).
        // Single wildcard per prefix avoids Axum 0.8 / matchit sibling parameter conflicts.
        .route("/telemetry/fis/{*rest}", any(fis_dispatch))
        .route("/t/f/{*rest}", any(fis_dispatch))
        // Firebase Crashlytics local SPI (both /telemetry/crash/* and compact DEX /t/c/*)
        .route(
            "/telemetry/crash/settings/{app_id}",
            get(crashlytics_settings),
        )
        .route("/t/c/s/{app_id}", get(crashlytics_settings))
        .route("/telemetry/crash/apps", post(telemetry_ok_empty))
        .route("/t/c/a", post(telemetry_ok_empty))
        .route(
            "/telemetry/crash/apps/{app_id}",
            post(telemetry_ok_empty).put(telemetry_ok_empty),
        )
        .route(
            "/t/c/a/{app_id}",
            post(telemetry_ok_empty).put(telemetry_ok_empty),
        )
        .route(
            "/telemetry/crash/reports/{app_id}",
            post(crashlytics_upload_report),
        )
        .route("/t/c/r/{app_id}", post(crashlytics_upload_report))
        .route(
            "/telemetry/crash/minidumps/{app_id}",
            post(crashlytics_upload_minidump),
        )
        .route("/t/c/m/{app_id}", post(crashlytics_upload_minidump))
        // SmartBeat local crash collector / sink
        .route("/telemetry/smbeat/{*kind}", any(smartbeat_ingest))
        .route("/t/b/{*kind}", any(smartbeat_ingest))
        // Unity runtime / C# exception collector forwarded from Android `libIdolFestive.so` bridge
        .route("/telemetry/unity/error", post(unity_error_ingest))
        .route("/t/u/e", post(unity_error_ingest))
        // Firebase Analytics & Adjust sinks (zero outbound Google/third-party leak)
        .route("/telemetry/meas", any(telemetry_no_content))
        .route("/t/m", any(telemetry_no_content))
        .route("/telemetry/sink", any(telemetry_no_content))
        .route("/telemetry/sink/{*rest}", any(telemetry_no_content))
        .route("/t/s/{*rest}", any(telemetry_no_content))
}

async fn telemetry_no_content() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

async fn telemetry_ok_empty() -> Response {
    (StatusCode::OK, Json(json!({}))).into_response()
}

async fn fis_dispatch(method: Method, AxumPath(rest): AxumPath<String>) -> Response {
    let segs: Vec<&str> = rest
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    if method == Method::POST {
        // {version}/projects/{project}/installations
        if segs.len() >= 4
            && segs[segs.len() - 3] == "projects"
            && segs[segs.len() - 1] == "installations"
        {
            let project = segs[segs.len() - 2];
            return Json(fis_create_installation_payload(project)).into_response();
        }
        // {version}/projects/{project}/installations/{fid}/{action}
        if segs.len() >= 6 && segs[segs.len() - 3] == "installations" {
            return Json(fis_generate_token_payload()).into_response();
        }
    }
    telemetry_ok_empty().await
}

fn fis_create_installation_payload(project: &str) -> Value {
    let fid = format!("local{}", &generate_random_token_hex(9)[..17]);
    let refresh_token = generate_random_token_hex(24);
    let auth_token = generate_random_token_hex(32);
    json!({
        "name": format!("projects/{}/installations/{}", project, fid),
        "fid": fid,
        "refreshToken": refresh_token,
        "authToken": {
            "token": auth_token,
            "expiresIn": "604800s"
        }
    })
}

fn fis_generate_token_payload() -> Value {
    json!({
        "token": generate_random_token_hex(32),
        "expiresIn": "604800s"
    })
}

async fn crashlytics_settings(State(state): State<Arc<AppState>>) -> Json<Value> {
    let collect = state.config.read().is_crash_collection_enabled();
    Json(json!({
        "settings_version": 3,
        "cache_duration": 3600,
        "status": "activated",
        "features": {
            "collect_reports": collect,
            "collect_anrs": collect
        },
        "app": {
            "status": "activated",
            "update_required": false,
            "report_upload_variant": 2,
            "native_report_upload_variant": 2
        },
        "session": {
            "max_custom_exception_events": 8,
            "max_complete_sessions_count": 4
        }
    }))
}

async fn crashlytics_upload_report(
    State(state): State<Arc<AppState>>,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    AxumPath(app_id): AxumPath<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    ingest_crash_payload(&state, "crashlytics_report", &remote.ip().to_string(), &app_id, &headers, &body)
}

async fn crashlytics_upload_minidump(
    State(state): State<Arc<AppState>>,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    AxumPath(app_id): AxumPath<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    ingest_crash_payload(&state, "crashlytics_minidump", &remote.ip().to_string(), &app_id, &headers, &body)
}

async fn smartbeat_ingest(
    State(state): State<Arc<AppState>>,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    AxumPath(kind): AxumPath<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if kind == "r"
        || kind == "a"
        || kind == "u"
        || kind.starts_with("remote")
        || kind.starts_with("abort")
        || kind.starts_with("upload")
    {
        return (StatusCode::OK, Json(json!({ "status": "ok" }))).into_response();
    }
    let source = if kind == "m" || kind.contains("minidump") {
        "smartbeat_minidump"
    } else {
        "smartbeat_error"
    };
    ingest_crash_payload(&state, source, &remote.ip().to_string(), "smartbeat", &headers, &body)
}

async fn unity_error_ingest(
    State(state): State<Arc<AppState>>,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let app_id = headers
        .get("x-idolfestive-app-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("unity_client");
    ingest_crash_payload(
        &state,
        "unity_error",
        &remote.ip().to_string(),
        app_id,
        &headers,
        &body,
    )
}

fn ingest_crash_payload(
    state: &AppState,
    source: &str,
    client_ip: &str,
    app_id: &str,
    headers: &HeaderMap,
    body: &Bytes,
) -> Response {
    let cfg = state.config.read().clone();
    if !cfg.is_crash_collection_enabled() {
        debug!(source, app_id, bytes = body.len(), "Telemetry sink dropped crash report");
        return StatusCode::NO_CONTENT.into_response();
    }
    if body.len() > MAX_TELEMETRY_PAYLOAD_BYTES {
        return (StatusCode::PAYLOAD_TOO_LARGE, "crash payload exceeds 4 MiB limit").into_response();
    }
    if !allow_telemetry_upload_for_ip(client_ip) {
        warn!(
            source,
            client_ip,
            "Rate-limited burst crash telemetry uploads"
        );
        return (
            StatusCode::TOO_MANY_REQUESTS,
            "crash upload rate limit exceeded",
        )
            .into_response();
    }

    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream");

    let text_sample = String::from_utf8_lossy(&body[..body.len().min(4096)]);
    let printable: String = text_sample
        .chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .take(512)
        .collect();
    let summary = printable
        .lines()
        .find(|l| !l.trim().is_empty())
        .map(|l| l.trim().chars().take(160).collect::<String>())
        .unwrap_or_else(|| format!("Binary {} payload ({} bytes)", source, body.len()));

    let crash_dir = state.paths.workspace_root.join("crashes");
    let rel_file = format!(
        "crashes/{}_{}_{}.bin",
        Utc::now().timestamp(),
        source,
        &generate_random_token_hex(4)
    );
    let full_path = state.paths.workspace_root.join(&rel_file);
    let saved_path = if fs::create_dir_all(&crash_dir).is_ok() {
        enforce_crash_dir_quota(&crash_dir, body.len() as u64, MAX_CRASH_DIR_TOTAL_BYTES);
        if fs::write(&full_path, body).is_ok() {
            rel_file
        } else {
            String::new()
        }
    } else {
        String::new()
    };

    match state.userdata.record_crash_report(
        source,
        client_ip,
        app_id,
        content_type,
        body.len() as i64,
        &summary,
        &printable,
        &saved_path,
    ) {
        Ok(id) => {
            info!(
                crash_id = id,
                source,
                client_ip,
                bytes = body.len(),
                "Stored local client crash report"
            );
            if let Ok(expired_paths) = state
                .userdata
                .prune_old_crash_reports(cfg.crash_retention_days)
            {
                for rel in expired_paths {
                    let _ = fs::remove_file(state.paths.workspace_root.join(rel));
                }
            }
        }
        Err(err) => {
            warn!(source, error = %err, "Failed saving local crash report metadata");
        }
    }

    (StatusCode::ACCEPTED, Json(json!({ "status": "accepted" }))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telemetry_router_builds_without_route_conflicts() {
        let _router = router();
    }

    #[test]
    fn fis_stub_returns_valid_installation_and_token_payloads() {
        let val = fis_create_installation_payload("love-live-all-stars-58280504");
        assert!(val["fid"].as_str().is_some_and(|s| s.starts_with("local")));
        assert!(val["authToken"]["token"].as_str().is_some_and(|s| s.len() >= 32));
        assert_eq!(val["authToken"]["expiresIn"], "604800s");

        let tok = fis_generate_token_payload();
        assert!(tok["token"].as_str().is_some_and(|s| s.len() >= 32));
        assert_eq!(tok["expiresIn"], "604800s");
    }
}
