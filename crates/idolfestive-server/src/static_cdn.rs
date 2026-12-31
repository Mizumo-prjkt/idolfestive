use axum::Router;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use idolfestive_core::RuntimeConfig;
use serde::Deserialize;
use std::io::SeekFrom;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tracing::warn;

use crate::state::AppState;

/// Hard upper bound on any single range read or upstream CDN proxy response.
/// Security best practice: bounding attacker-controlled allocation sizes before
/// allocating prevents single-request pre-auth OOM crashes.
const MAX_STATIC_RANGE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Deserialize)]
pub struct StaticApiQuery {
    #[serde(default)]
    pub master: String,
    pub file: String,
    pub start: u64,
    pub size: usize,
}

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/static/{*rel_path}", get(static_file))
        .route("/static_api/", get(static_api))
        .route("/static_api", get(static_api))
        .route("/static_map/{file_name}", get(static_map))
        .route("/static_virtual/{file_name}", get(static_virtual))
}

fn is_safe_single_segment(seg: &str, allow_empty: bool) -> bool {
    if seg.is_empty() {
        return allow_empty;
    }
    if seg == "." || seg == ".." || seg.contains("..") {
        return false;
    }
    // Security best practice: reject both POSIX and Windows path separators,
    // drive prefixes, and NUL bytes to prevent path traversal across platforms.
    !seg.contains('/') && !seg.contains('\\') && !seg.contains('\0') && !seg.contains(':')
}

fn resolve_file_within_dir(root: &Path, candidate: &Path) -> Option<PathBuf> {
    if !candidate.is_file() {
        return None;
    }
    // Security best practice: canonicalize both root and target so symlinks
    // placed inside static/ cannot escape the static directory boundary.
    let canon_root = std::fs::canonicalize(root).ok()?;
    let canon_target = std::fs::canonicalize(candidate).ok()?;
    if canon_target.starts_with(&canon_root) && canon_target.is_file() {
        Some(canon_target)
    } else {
        None
    }
}

fn sanitize_rel_path(rel: &str) -> Option<PathBuf> {
    if rel.contains('\\') || rel.contains('\0') {
        return None;
    }
    let mut out = PathBuf::new();
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(seg) => out.push(seg),
            Component::CurDir => {}
            _ => return None,
        }
    }
    if out.as_os_str().is_empty() {
        return None;
    }
    Some(out)
}

fn clean_rel_url_path(clean_rel: &Path) -> String {
    clean_rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn build_failsafe_redirect_url(cfg: &RuntimeConfig, rel_path: &str) -> Option<String> {
    let base = cfg.resolved_fallback_cdn_url()?;
    let trimmed = rel_path.trim_start_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    Some(format!("{}/{}", base, trimmed))
}

fn failsafe_redirect_response(state: &AppState, rel_path: &str) -> Option<Response> {
    let cfg = state.config.read().clone();
    let target = build_failsafe_redirect_url(&cfg, rel_path)?;
    warn!(
        path = %rel_path,
        target = %target,
        "Local asset missing; redirecting to failsafe CDN"
    );
    let resp = axum::http::Response::builder()
        .status(StatusCode::FOUND)
        .header(header::LOCATION, target)
        .header(header::CACHE_CONTROL, "no-store")
        .body(axum::body::Body::empty())
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    Some(resp)
}

async fn read_bounded_reqwest_body(
    mut resp: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    if let Some(len) = resp.content_length()
        && len > max_bytes as u64
    {
        return Err(format!(
            "upstream CDN response exceeds {} byte limit",
            max_bytes
        ));
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("CDN read error: {}", e))?
    {
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            return Err(format!(
                "upstream CDN response exceeds {} byte limit",
                max_bytes
            ));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

async fn proxy_upstream_range(
    state: &Arc<AppState>,
    base_url: &str,
    rel_path: &str,
    start: u64,
    size: usize,
) -> Response {
    if size == 0 {
        return octet_response(StatusCode::OK, Vec::new(), None);
    }
    if size > MAX_STATIC_RANGE_BYTES {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            "requested range exceeds maximum allowed chunk size",
        )
            .into_response();
    }
    let trimmed_base = base_url.trim();
    if !(trimmed_base.starts_with("http://") || trimmed_base.starts_with("https://")) {
        return (StatusCode::BAD_GATEWAY, "invalid upstream CDN URL scheme").into_response();
    }
    let url = format!(
        "{}/{}",
        trimmed_base.trim_end_matches('/'),
        rel_path.trim_start_matches('/')
    );
    let end = start.saturating_add(size as u64).saturating_sub(1);
    let range = format!("bytes={}-{}", start, end);
    let resp = match state
        .http_client
        .get(&url)
        .header(header::RANGE, range)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return (
                StatusCode::BAD_GATEWAY,
                format!("upstream CDN fetch failed: {}", e),
            )
                .into_response();
        }
    };
    if resp.status() == reqwest::StatusCode::PARTIAL_CONTENT {
        return match read_bounded_reqwest_body(resp, MAX_STATIC_RANGE_BYTES).await {
            Ok(bytes) => octet_response(StatusCode::OK, bytes, None),
            Err(e) => (StatusCode::BAD_GATEWAY, e).into_response(),
        };
    }
    if resp.status() == reqwest::StatusCode::OK {
        return match read_bounded_reqwest_body(resp, MAX_STATIC_RANGE_BYTES).await {
            Ok(bytes) => {
                let Some(s) = usize::try_from(start).ok() else {
                    return (StatusCode::RANGE_NOT_SATISFIABLE, "upstream slice out of bounds")
                        .into_response();
                };
                let e = s.saturating_add(size);
                if e <= bytes.len() {
                    octet_response(StatusCode::OK, bytes[s..e].to_vec(), None)
                } else {
                    (StatusCode::RANGE_NOT_SATISFIABLE, "upstream slice out of bounds")
                        .into_response()
                }
            }
            Err(e) => (StatusCode::BAD_GATEWAY, e).into_response(),
        };
    }
    (
        StatusCode::BAD_GATEWAY,
        format!("expected 206 from CDN, got {}", resp.status()),
    )
        .into_response()
}

async fn failsafe_proxy_range(
    state: &Arc<AppState>,
    rel_path: &str,
    start: u64,
    size: usize,
) -> Option<Response> {
    let base = state.config.read().resolved_fallback_cdn_url()?;
    warn!(
        path = %rel_path,
        start,
        size,
        fallback_cdn = %base,
        "Local metapack slice missing; proxying range from failsafe CDN"
    );
    Some(proxy_upstream_range(state, &base, rel_path, start, size).await)
}

fn parse_byte_range(headers: &HeaderMap, total_size: u64) -> Option<(u64, u64)> {
    let raw = headers.get(header::RANGE)?.to_str().ok()?;
    let spec = raw.strip_prefix("bytes=")?;
    let (start_s, end_s) = spec.split_once('-')?;
    let start: u64 = start_s.parse().ok()?;
    let end: u64 = if end_s.is_empty() {
        total_size.checked_sub(1)?
    } else {
        end_s.parse::<u64>().ok()?.min(total_size.checked_sub(1)?)
    };
    if start > end || end >= total_size {
        return None;
    }
    Some((start, end))
}

fn octet_response(status: StatusCode, bytes: Vec<u8>, content_range: Option<String>) -> Response {
    let mut builder = axum::http::Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_LENGTH, bytes.len())
        .header(header::ACCEPT_RANGES, "bytes");
    if let Some(cr) = content_range {
        builder = builder.header(header::CONTENT_RANGE, cr);
    }
    builder
        .body(axum::body::Body::from(bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn send_file_range(path: &Path, start: u64, size: usize) -> Response {
    if size > MAX_STATIC_RANGE_BYTES {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            "requested range exceeds maximum allowed chunk size",
        )
            .into_response();
    }
    let mut file = match File::open(path).await {
        Ok(f) => f,
        Err(e) => {
            warn!(path = %path.display(), error = %e, "Static range file open failed");
            return (StatusCode::NOT_FOUND, "static file not found").into_response();
        }
    };
    let file_len = match file.metadata().await {
        Ok(m) => m.len(),
        Err(_) => return (StatusCode::NOT_FOUND, "static file not found").into_response(),
    };
    // Security best practice: verify start + size against the actual file length
    // BEFORE allocating `vec![0u8; size]` so out-of-range queries cannot exhaust RAM.
    let Some(end) = start.checked_add(size as u64) else {
        return (StatusCode::RANGE_NOT_SATISFIABLE, "range overflow").into_response();
    };
    if end > file_len {
        return (StatusCode::RANGE_NOT_SATISFIABLE, "range exceeds file length").into_response();
    }
    if size == 0 {
        return octet_response(StatusCode::OK, Vec::new(), None);
    }
    if let Err(e) = file.seek(SeekFrom::Start(start)).await {
        return (StatusCode::RANGE_NOT_SATISFIABLE, format!("seek failed: {}", e)).into_response();
    }
    let mut buf = vec![0u8; size];
    if let Err(e) = file.read_exact(&mut buf).await {
        return (
            StatusCode::RANGE_NOT_SATISFIABLE,
            format!("read failed: {}", e),
        )
            .into_response();
    }
    octet_response(StatusCode::OK, buf, None)
}

async fn read_local_cdn_range(
    state: &Arc<AppState>,
    asset_name: String,
    start: u64,
    size: usize,
) -> Result<Option<Vec<u8>>, String> {
    if size > MAX_STATIC_RANGE_BYTES {
        return Err("requested range exceeds maximum allowed chunk size".to_string());
    }
    let cdn = state.local_cdn.clone();
    tokio::task::spawn_blocking(move || cdn.read_range(&asset_name, start, size))
        .await
        .map_err(|e| format!("worker join error: {}", e))?
        .map_err(|e| e.to_string())
}

/// Serves real disk files under `static/` first (masterdata manifests & encrypted DBs),
/// then checks the zero-extraction local `.tar` / `meta*/` CDN archive, and finally redirects
/// to the configured failsafe CDN only when `cdn_fallback_enabled` is turned on.
async fn static_file(
    State(state): State<Arc<AppState>>,
    AxumPath(rel_path): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    let Some(clean_rel) = sanitize_rel_path(&rel_path) else {
        return (StatusCode::BAD_REQUEST, "invalid static path").into_response();
    };
    let clean_url_path = clean_rel_url_path(&clean_rel);

    let disk_candidate = state.paths.static_dir.canonical_path.join(&clean_rel);
    if let Some(disk_target) =
        resolve_file_within_dir(&state.paths.static_dir.canonical_path, &disk_candidate)
    {
        let Ok(meta) = tokio::fs::metadata(&disk_target).await else {
            return (StatusCode::NOT_FOUND, "static file not found").into_response();
        };
        let total = meta.len();
        if let Some((start, end)) = parse_byte_range(&headers, total) {
            let len = (end - start + 1) as usize;
            let mut f = match File::open(&disk_target).await {
                Ok(f) => f,
                Err(_) => return (StatusCode::NOT_FOUND, "static file not found").into_response(),
            };
            if f.seek(SeekFrom::Start(start)).await.is_err() {
                return StatusCode::RANGE_NOT_SATISFIABLE.into_response();
            }
            let mut buf = vec![0u8; len];
            if f.read_exact(&mut buf).await.is_err() {
                return StatusCode::RANGE_NOT_SATISFIABLE.into_response();
            }
            return octet_response(
                StatusCode::PARTIAL_CONTENT,
                buf,
                Some(format!("bytes {}-{}/{}", start, end, total)),
            );
        }
        return match tokio::fs::read(&disk_target).await {
            Ok(bytes) => octet_response(StatusCode::OK, bytes, None),
            Err(_) => (StatusCode::NOT_FOUND, "static file not found").into_response(),
        };
    }

    let basename = clean_rel
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let Ok(Some(total)) = state.local_cdn.asset_size(&basename) else {
        if let Some(redirect) = failsafe_redirect_response(&state, &clean_url_path) {
            return redirect;
        }
        return (
            StatusCode::NOT_FOUND,
            "asset not found in static or local CDN (failsafe redirect disabled)",
        )
            .into_response();
    };

    if let Some((start, end)) = parse_byte_range(&headers, total) {
        let len = (end - start + 1) as usize;
        return match read_local_cdn_range(&state, basename, start, len).await {
            Ok(Some(bytes)) => octet_response(
                StatusCode::PARTIAL_CONTENT,
                bytes,
                Some(format!("bytes {}-{}/{}", start, end, total)),
            ),
            Ok(None) => failsafe_redirect_response(&state, &clean_url_path)
                .unwrap_or_else(|| (StatusCode::NOT_FOUND, "asset missing").into_response()),
            Err(e) => (StatusCode::RANGE_NOT_SATISFIABLE, e).into_response(),
        };
    }

    match read_local_cdn_range(&state, basename, 0, total as usize).await {
        Ok(Some(bytes)) => octet_response(StatusCode::OK, bytes, None),
        Ok(None) => failsafe_redirect_response(&state, &clean_url_path)
            .unwrap_or_else(|| (StatusCode::NOT_FOUND, "asset missing").into_response()),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

async fn static_api(
    State(state): State<Arc<AppState>>,
    Query(q): Query<StaticApiQuery>,
) -> Response {
    if !is_safe_single_segment(&q.master, true) || !is_safe_single_segment(&q.file, false) {
        return (StatusCode::BAD_REQUEST, "invalid path segment").into_response();
    }
    if q.size > MAX_STATIC_RANGE_BYTES {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            "requested range exceeds maximum allowed chunk size",
        )
            .into_response();
    }

    let disk_candidate = if q.master.is_empty() {
        state.paths.static_dir.canonical_path.join(&q.file)
    } else {
        state
            .paths
            .static_dir
            .canonical_path
            .join(&q.master)
            .join(&q.file)
    };
    if let Some(disk_target) =
        resolve_file_within_dir(&state.paths.static_dir.canonical_path, &disk_candidate)
    {
        return send_file_range(&disk_target, q.start, q.size).await;
    }

    let rel = if q.master.is_empty() {
        q.file.clone()
    } else {
        format!("{}/{}", q.master, q.file)
    };
    match read_local_cdn_range(&state, q.file, q.start, q.size).await {
        Ok(Some(bytes)) => octet_response(StatusCode::OK, bytes, None),
        Ok(None) => {
            if let Some(resp) = failsafe_proxy_range(&state, &rel, q.start, q.size).await {
                return resp;
            }
            (StatusCode::NOT_FOUND, "static file not found").into_response()
        }
        Err(e) => (StatusCode::RANGE_NOT_SATISFIABLE, e).into_response(),
    }
}

async fn static_map(
    State(state): State<Arc<AppState>>,
    AxumPath(file_name): AxumPath<String>,
) -> Response {
    let dd = match state.asset_index.get_download_data(&file_name) {
        Ok(d) => d,
        Err(_) => {
            if let Some(clean_rel) = sanitize_rel_path(&file_name)
                && let Some(redirect) =
                    failsafe_redirect_response(&state, &clean_rel_url_path(&clean_rel))
            {
                return redirect;
            }
            return (StatusCode::NOT_FOUND, "unknown pack").into_response();
        }
    };

    let disk_target = state.paths.static_dir.canonical_path.join(&dd.file);
    if dd.is_entire_file {
        if disk_target.is_file() {
            return match tokio::fs::read(&disk_target).await {
                Ok(bytes) => octet_response(StatusCode::OK, bytes, None),
                Err(_) => (StatusCode::NOT_FOUND, "static file not found").into_response(),
            };
        }
        let Ok(Some(total)) = state.local_cdn.asset_size(&dd.file) else {
            if let Some(redirect) = failsafe_redirect_response(&state, &dd.file) {
                return redirect;
            }
            return (StatusCode::NOT_FOUND, "metapack missing locally").into_response();
        };
        return match read_local_cdn_range(&state, dd.file.clone(), 0, total as usize).await {
            Ok(Some(bytes)) => octet_response(StatusCode::OK, bytes, None),
            Ok(None) => failsafe_redirect_response(&state, &dd.file)
                .unwrap_or_else(|| (StatusCode::NOT_FOUND, "metapack missing locally").into_response()),
            Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
        };
    }

    if disk_target.is_file() {
        return send_file_range(&disk_target, dd.start as u64, dd.size as usize).await;
    }

    match read_local_cdn_range(&state, dd.file.clone(), dd.start as u64, dd.size as usize).await {
        Ok(Some(bytes)) => octet_response(StatusCode::OK, bytes, None),
        Ok(None) => {
            if let Some(resp) =
                failsafe_proxy_range(&state, &dd.file, dd.start as u64, dd.size as usize).await
            {
                return resp;
            }
            (StatusCode::NOT_FOUND, "metapack missing locally").into_response()
        }
        Err(e) => (StatusCode::RANGE_NOT_SATISFIABLE, e).into_response(),
    }
}

async fn static_virtual(
    State(state): State<Arc<AppState>>,
    AxumPath(file_name): AxumPath<String>,
    _headers: HeaderMap,
) -> Response {
    let dd = match state.asset_index.get_download_data(&file_name) {
        Ok(d) => d,
        Err(_) => {
            if let Some(clean_rel) = sanitize_rel_path(&file_name)
                && let Some(redirect) =
                    failsafe_redirect_response(&state, &clean_rel_url_path(&clean_rel))
            {
                return redirect;
            }
            return (StatusCode::NOT_FOUND, "unknown pack").into_response();
        }
    };

    // Always prefer local disk / tar CDN archive so USB offline mode never requires internet.
    let disk_target = state.paths.static_dir.canonical_path.join(&dd.file);
    if !dd.is_entire_file {
        if disk_target.is_file() {
            return send_file_range(&disk_target, dd.start as u64, dd.size as usize).await;
        }
        if state.local_cdn.contains(&dd.file) {
            return match read_local_cdn_range(&state, dd.file, dd.start as u64, dd.size as usize)
                .await
            {
                Ok(Some(bytes)) => octet_response(StatusCode::OK, bytes, None),
                Ok(None) => (StatusCode::NOT_FOUND, "metapack missing").into_response(),
                Err(e) => (StatusCode::RANGE_NOT_SATISFIABLE, e).into_response(),
            };
        }
    }

    if dd.is_entire_file {
        if let Some(redirect) = failsafe_redirect_response(&state, &dd.file) {
            return redirect;
        }
        return (
            StatusCode::BAD_REQUEST,
            "entire file must be downloaded directly",
        )
            .into_response();
    }

    let cfg = state.config.read().clone();
    if cfg.is_local_cdn() {
        if let Some(resp) =
            failsafe_proxy_range(&state, &dd.file, dd.start as u64, dd.size as usize).await
        {
            return resp;
        }
        return (
            StatusCode::NOT_FOUND,
            "metapack missing locally (failsafe CDN redirect disabled)",
        )
            .into_response();
    }

    proxy_upstream_range(
        &state,
        &cfg.cdn_server,
        &dd.file,
        dd.start as u64,
        dd.size as usize,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failsafe_redirect_url_honors_toggle_and_validates_scheme() {
        let mut cfg = RuntimeConfig::default();
        cfg.cdn_server = "idolfestive".to_string();
        cfg.cdn_fallback_enabled = false;
        cfg.cdn_fallback_url = "https://cdn.example.invalid/static/".to_string();
        assert_eq!(build_failsafe_redirect_url(&cfg, "jp/pack123"), None);

        cfg.cdn_fallback_enabled = true;
        assert_eq!(
            build_failsafe_redirect_url(&cfg, "jp/pack123"),
            Some("https://cdn.example.invalid/static/jp/pack123".to_string())
        );

        cfg.cdn_fallback_url = "idolfestive".to_string();
        assert_eq!(build_failsafe_redirect_url(&cfg, "jp/pack123"), None);
    }

    #[test]
    fn static_api_segment_and_rel_path_block_traversal_and_backslashes() {
        assert!(is_safe_single_segment("", true));
        assert!(!is_safe_single_segment("", false));
        assert!(is_safe_single_segment("master_v1", false));
        assert!(!is_safe_single_segment("../secret", false));
        assert!(!is_safe_single_segment("a/b", false));
        assert!(!is_safe_single_segment(r"a\b", false));
        assert!(!is_safe_single_segment("C:secret", false));
        assert!(!is_safe_single_segment("foo\0bar", false));
        assert!(sanitize_rel_path(r"foo\bar").is_none());
        assert!(sanitize_rel_path("../privatekey.pem").is_none());
    }

    #[tokio::test]
    async fn send_file_range_rejects_oversized_and_oob_before_allocating() {
        let tmp = std::env::temp_dir().join(format!(
            "idolfestive_static_range_test_{}.bin",
            std::process::id()
        ));
        std::fs::write(&tmp, b"0123456789").unwrap();

        let ok = send_file_range(&tmp, 2, 4).await;
        assert_eq!(ok.status(), StatusCode::OK);

        let huge = send_file_range(&tmp, 0, u32::MAX as usize).await;
        assert_eq!(huge.status(), StatusCode::PAYLOAD_TOO_LARGE);

        let oob = send_file_range(&tmp, 8, 5).await;
        assert_eq!(oob.status(), StatusCode::RANGE_NOT_SATISFIABLE);

        let _ = std::fs::remove_file(&tmp);
    }

    #[cfg(unix)]
    #[test]
    fn resolve_file_within_dir_blocks_symlink_escape() {
        use std::os::unix::fs::symlink;
        let base = std::env::temp_dir().join(format!(
            "idolfestive_symlink_test_{}",
            std::process::id()
        ));
        let root = base.join("static");
        let outside = base.join("outside.txt");
        let inside = root.join("inside.txt");
        let link = root.join("escape.txt");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&outside, b"secret").unwrap();
        std::fs::write(&inside, b"public").unwrap();
        symlink(&outside, &link).unwrap();

        assert!(resolve_file_within_dir(&root, &inside).is_some());
        assert!(resolve_file_within_dir(&root, &link).is_none());

        let _ = std::fs::remove_dir_all(&base);
    }
}
