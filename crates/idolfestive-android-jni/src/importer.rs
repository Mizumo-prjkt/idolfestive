use anyhow::{Context, Result, bail};
use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse};
use axum::routing::{get, post};
use axum::{Json, Router};
use idolfestive_core::constant_time_eq;
use parking_lot::Mutex;
use rand::Rng as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use tokio::io::AsyncWriteExt as _;
use tokio::net::TcpListener;
use tokio::sync::Notify;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportReceiverStatus {
    pub running: bool,
    pub bind_address: String,
    pub pin: Option<String>,
    pub allow_lan: bool,
    pub files_received: u64,
    pub bytes_received: u64,
    pub last_file: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StartImportReceiverRequest {
    pub workspace_root: String,
    #[serde(default = "default_import_port")]
    pub port: u16,
    #[serde(default)]
    pub allow_lan: bool,
}

fn default_import_port() -> u16 {
    18089
}

struct ImportServerState {
    workspace_root: PathBuf,
    pin: String,
    files_received: AtomicU64,
    bytes_received: AtomicU64,
    last_file: Mutex<Option<String>>,
}

struct RunningImporter {
    bind_address: String,
    pin: String,
    allow_lan: bool,
    state: Arc<ImportServerState>,
    shutdown: Arc<Notify>,
    thread: Option<std::thread::JoinHandle<()>>,
}

static IMPORTER: OnceLock<Mutex<Option<RunningImporter>>> = OnceLock::new();

fn importer_cell() -> &'static Mutex<Option<RunningImporter>> {
    IMPORTER.get_or_init(|| Mutex::new(None))
}

/// Validates and normalizes an upload destination relative to `workspace_root`.
/// Strictly rejects path traversal, absolute paths, and writes outside allowlisted
/// IdolFestive workspace locations.
pub fn validate_import_rel_path(raw: &str) -> Result<PathBuf> {
    let cleaned = raw.trim().replace('\\', "/");
    let cleaned = cleaned.trim_start_matches("./");
    if cleaned.is_empty() || cleaned.starts_with('/') {
        bail!("import target path must be a non-empty relative path");
    }

    let mut rel = PathBuf::new();
    for comp in Path::new(cleaned).components() {
        match comp {
            Component::Normal(seg) => rel.push(seg),
            _ => bail!("invalid path component in '{}'", raw),
        }
    }
    let norm = rel.to_string_lossy().replace('\\', "/");

    let allowed = matches!(
        norm.as_str(),
        "config.json" | "privatekey.pem" | "publickey.pem" | "userdata.db"
    ) || (norm.starts_with("sifas-") && norm.ends_with(".tar") && !norm.contains('/'))
        || norm.starts_with("assets/db/gl/")
        || norm.starts_with("assets/db/jp/")
        || norm.starts_with("assets/stages/")
        || norm.starts_with("static/")
        || norm.starts_with("server init jsons/");

    if !allowed {
        bail!(
            "destination '{}' is not an allowed IdolFestive workspace target",
            norm
        );
    }
    Ok(rel)
}

pub fn get_import_receiver_status() -> ImportReceiverStatus {
    let guard = importer_cell().lock();
    if let Some(imp) = guard.as_ref() {
        ImportReceiverStatus {
            running: true,
            bind_address: imp.bind_address.clone(),
            pin: Some(imp.pin.clone()),
            allow_lan: imp.allow_lan,
            files_received: imp.state.files_received.load(Ordering::Relaxed),
            bytes_received: imp.state.bytes_received.load(Ordering::Relaxed),
            last_file: imp.state.last_file.lock().clone(),
        }
    } else {
        ImportReceiverStatus {
            running: false,
            bind_address: String::new(),
            pin: None,
            allow_lan: false,
            files_received: 0,
            bytes_received: 0,
            last_file: None,
        }
    }
}

pub fn start_import_receiver(req: StartImportReceiverRequest) -> Result<ImportReceiverStatus> {
    let mut guard = importer_cell().lock();
    if let Some(existing) = guard.as_ref() {
        return Ok(ImportReceiverStatus {
            running: true,
            bind_address: existing.bind_address.clone(),
            pin: Some(existing.pin.clone()),
            allow_lan: existing.allow_lan,
            files_received: existing.state.files_received.load(Ordering::Relaxed),
            bytes_received: existing.state.bytes_received.load(Ordering::Relaxed),
            last_file: existing.state.last_file.lock().clone(),
        });
    }

    let workspace_root = PathBuf::from(req.workspace_root.trim());
    if req.workspace_root.trim().is_empty() {
        bail!("workspace_root is required");
    }
    std::fs::create_dir_all(&workspace_root)?;

    let pin = format!("{:06}", rand::thread_rng().gen_range(0..1_000_000u32));
    let bind_ip = if req.allow_lan { "0.0.0.0" } else { "127.0.0.1" };
    let bind_req: SocketAddr = format!("{}:{}", bind_ip, req.port).parse()?;

    let state = Arc::new(ImportServerState {
        workspace_root,
        pin: pin.clone(),
        files_received: AtomicU64::new(0),
        bytes_received: AtomicU64::new(0),
        last_file: Mutex::new(None),
    });
    let state_bg = state.clone();
    let shutdown = Arc::new(Notify::new());
    let shutdown_bg = shutdown.clone();

    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<SocketAddr>>();

    let thread = std::thread::Builder::new()
        .name("idolfestive-import-rx".to_string())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(err) => {
                    let _ = ready_tx.send(Err(anyhow::anyhow!(err)));
                    return;
                }
            };
            rt.block_on(async move {
                let listener = match TcpListener::bind(bind_req).await {
                    Ok(l) => l,
                    Err(err) => {
                        let _ = ready_tx.send(Err(anyhow::anyhow!(
                            "failed binding import receiver on {}: {}",
                            bind_req,
                            err
                        )));
                        return;
                    }
                };
                let local_addr = match listener.local_addr() {
                    Ok(a) => a,
                    Err(err) => {
                        let _ = ready_tx.send(Err(anyhow::anyhow!(err)));
                        return;
                    }
                };
                let _ = ready_tx.send(Ok(local_addr));

                let app = build_import_router(state_bg);
                let _ = axum::serve(listener, app)
                    .with_graceful_shutdown(async move {
                        shutdown_bg.notified().await;
                    })
                    .await;
            });
        })
        .context("failed spawning import receiver thread")?;

    let bound_addr = ready_rx
        .recv()
        .context("import receiver terminated during startup")??;
    let bind_address = bound_addr.to_string();

    *guard = Some(RunningImporter {
        bind_address: bind_address.clone(),
        pin: pin.clone(),
        allow_lan: req.allow_lan,
        state,
        shutdown,
        thread: Some(thread),
    });

    Ok(ImportReceiverStatus {
        running: true,
        bind_address,
        pin: Some(pin),
        allow_lan: req.allow_lan,
        files_received: 0,
        bytes_received: 0,
        last_file: None,
    })
}

pub fn stop_import_receiver() -> ImportReceiverStatus {
    let taken = importer_cell().lock().take();
    if let Some(mut imp) = taken {
        imp.shutdown.notify_waiters();
        if let Some(h) = imp.thread.take() {
            let _ = h.join();
        }
    }
    get_import_receiver_status()
}

fn build_import_router(state: Arc<ImportServerState>) -> Router {
    Router::new()
        .route("/", get(handle_import_page))
        .route("/import/status", get(handle_import_status))
        .route(
            "/import/upload",
            post(handle_import_upload).put(handle_import_upload),
        )
        .with_state(state)
}

async fn handle_import_page() -> Html<&'static str> {
    Html(IMPORT_PAGE_HTML)
}

async fn handle_import_status(State(state): State<Arc<ImportServerState>>) -> impl IntoResponse {
    Json(serde_json::json!({
        "status": "ready",
        "service": "idolfestive-import-receiver",
        "files_received": state.files_received.load(Ordering::Relaxed),
        "bytes_received": state.bytes_received.load(Ordering::Relaxed),
        "last_file": state.last_file.lock().clone(),
    }))
}

#[derive(Deserialize)]
struct UploadQuery {
    path: String,
}

async fn handle_import_upload(
    State(state): State<Arc<ImportServerState>>,
    headers: HeaderMap,
    Query(query): Query<UploadQuery>,
    body: Body,
) -> impl IntoResponse {
    let supplied_pin = headers
        .get("x-import-pin")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !constant_time_eq(supplied_pin.trim().as_bytes(), state.pin.as_bytes()) {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({
                "status": "error",
                "error": "invalid or missing X-Import-Pin header",
            })),
        );
    }

    let rel_path = match validate_import_rel_path(&query.path) {
        Ok(p) => p,
        Err(err) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "status": "error",
                    "error": err.to_string(),
                })),
            );
        }
    };

    let dest = state.workspace_root.join(&rel_path);
    if let Some(parent) = dest.parent()
        && let Err(err) = tokio::fs::create_dir_all(parent).await
    {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({
                "status": "error",
                "error": format!("failed creating parent dir: {}", err),
            })),
        );
    }

    let tmp_dest = PathBuf::from(format!("{}.import.tmp", dest.display()));
    let mut file = match tokio::fs::File::create(&tmp_dest).await {
        Ok(f) => f,
        Err(err) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({
                    "status": "error",
                    "error": format!("failed creating temp file: {}", err),
                })),
            );
        }
    };

    let mut hasher = Sha256::new();
    let mut total_bytes = 0u64;
    let mut body = body;

    use http_body_util::BodyExt as _;
    while let Some(frame_res) = body.frame().await {
        let frame = match frame_res {
            Ok(f) => f,
            Err(err) => {
                let _ = tokio::fs::remove_file(&tmp_dest).await;
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({
                        "status": "error",
                        "error": format!("upload stream interrupted: {}", err),
                    })),
                );
            }
        };
        let Ok(chunk) = frame.into_data() else {
            continue;
        };
        if let Err(err) = file.write_all(&chunk).await {
            let _ = tokio::fs::remove_file(&tmp_dest).await;
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({
                    "status": "error",
                    "error": format!("disk write failed: {}", err),
                })),
            );
        }
        hasher.update(&chunk);
        total_bytes += chunk.len() as u64;
    }

    if let Err(err) = file.flush().await {
        let _ = tokio::fs::remove_file(&tmp_dest).await;
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({
                "status": "error",
                "error": format!("disk flush failed: {}", err),
            })),
        );
    }
    drop(file);

    if let Err(err) = tokio::fs::rename(&tmp_dest, &dest).await {
        let _ = tokio::fs::remove_file(&tmp_dest).await;
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({
                "status": "error",
                "error": format!("atomic rename failed: {}", err),
            })),
        );
    }

    #[cfg(unix)]
    if rel_path == Path::new("privatekey.pem") {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o600));
    }

    let rel_display = rel_path.to_string_lossy().replace('\\', "/");
    state.files_received.fetch_add(1, Ordering::Relaxed);
    state
        .bytes_received
        .fetch_add(total_bytes, Ordering::Relaxed);
    *state.last_file.lock() = Some(rel_display.clone());

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "status": "ok",
            "path": rel_display,
            "bytes": total_bytes,
            "sha256": hex::encode(hasher.finalize()),
        })),
    )
}

const IMPORT_PAGE_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>IdolFestive Android Workspace Importer</title>
<style>
  body { font-family: system-ui, sans-serif; max-width: 640px; margin: 2rem auto; padding: 0 1rem; color: #171717; background: #fafafa; }
  .card { background: #fff; border: 1px solid #e5e5e5; border-radius: 12px; padding: 1.25rem; margin-bottom: 1rem; }
  label { display: block; font-size: 0.85rem; font-weight: 600; margin-bottom: 0.35rem; }
  input, button { width: 100%; box-sizing: border-box; padding: 0.6rem 0.75rem; border-radius: 8px; border: 1px solid #d4d4d4; font-size: 0.95rem; }
  button { background: #171717; color: #fff; border: 0; font-weight: 600; cursor: pointer; margin-top: 0.75rem; }
  button:disabled { opacity: 0.5; cursor: not-allowed; }
  pre { background: #f5f5f5; padding: 0.75rem; border-radius: 8px; overflow: auto; font-size: 0.8rem; }
</style>
</head>
<body>
  <h2>IdolFestive Android Workspace Importer</h2>
  <div class="card">
    <label for="pin">6-digit pairing PIN (shown on your phone)</label>
    <input id="pin" type="text" maxlength="6" placeholder="123456">
  </div>
  <div class="card">
    <label for="rel">Target workspace path</label>
    <input id="rel" type="text" placeholder="sifas-gl-cdn-assets.tar or assets/db/gl/masterdata.db">
    <label for="file" style="margin-top:0.75rem">Choose file to stream directly into app storage</label>
    <input id="file" type="file">
    <button id="send">Upload file</button>
    <pre id="out">Idle.</pre>
  </div>
<script>
document.getElementById('send').onclick = async () => {
  const pin = document.getElementById('pin').value.trim();
  const rel = document.getElementById('rel').value.trim();
  const file = document.getElementById('file').files[0];
  const out = document.getElementById('out');
  if (!pin || !rel || !file) { out.textContent = 'Enter PIN, target path, and select a file.'; return; }
  out.textContent = 'Streaming ' + file.name + ' (' + file.size + ' bytes)...';
  try {
    const resp = await fetch('/import/upload?path=' + encodeURIComponent(rel), {
      method: 'PUT',
      headers: { 'X-Import-Pin': pin },
      body: file
    });
    out.textContent = await resp.text();
  } catch (e) {
    out.textContent = 'Upload failed: ' + e;
  }
};
</script>
</body>
</html>
"#;
