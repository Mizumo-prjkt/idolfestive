use axum::extract::connect_info::MockConnectInfo;
use axum::extract::{ConnectInfo, FromRequestParts, Path as AxumPath, Query, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Json, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use chrono::{DateTime, Datelike as _, Utc};
use idolfestive_clientdb::{
    ApkBaseKind, ApkPatchRequest, LocalCdnStore, build_bridge_config_json,
    detect_billing_overlay_dex, detect_rust_bridge_artifacts, detect_rust_main_shim,
    discover_workspace_apks, inspect_apk_with_workspace, patch_apk,
};
use idolfestive_gamedata::{
    CUSTOM_DAILY_THEATER_ID_START, CustomDailyTheaterInput, DAILY_THEATER_SPEAKERS,
    DailyTheaterDisplayMode,
};
use idolfestive_core::enums::{
    CARD_RARITY_TYPE_RARE, CARD_RARITY_TYPE_S_RARE, CARD_RARITY_TYPE_U_RARE, CONTENT_TYPE_CARD,
    CONTENT_TYPE_SNS_COIN, EVENT_TYPE1_MARATHON, EVENT_TYPE1_MINING, TUTORIAL_PHASE_TUTORIAL_END,
};
use idolfestive_core::{
    CONTENT_TYPE_CATALOG, DEFAULT_CDN_URL, DELIVERABLE_ITEM_BUNDLES, DELIVERABLE_ITEM_PRESETS,
    MemorySnapshot, RegionInitMode, RuntimeConfig, SubscriptionMode, content_type_doc,
    content_type_label, deliverable_bundle_by_id, format_commas, inspect_adb, read_irq_snapshot,
    read_processes,
};
use idolfestive_protocol::{Content, LocalizedText};
use idolfestive_userdata::{
    ActiveEventConfig, BAN_KIND_FULL, BAN_KIND_SCENE, BAN_KIND_WARNING, CAUTION_SCENE_HOME,
    CAUTION_TYPE_RESTRICTION, CAUTION_TYPE_WARNING, CustomGachaBannerConfig,
    DEFAULT_COMMUNITY_PLACEHOLDER, DEFAULT_CRASH_PREVIEW_MAX_BYTES, DEFAULT_GROUP_NAME,
    DEFAULT_RULES_PLACEHOLDER, EventPhase, IDENTIFIER_TYPE_DEVICE_TOKEN, IDENTIFIER_TYPE_IP,
    IDENTIFIER_TYPE_RESEMARA_ID, InGameNoticeInput, NOTICE_CATEGORY_EVENT, NOTICE_CATEGORY_SCOUT,
    NOTICE_CATEGORY_SHOP, NOTICE_CATEGORY_TEAM, POWERED_BY_BADGE, RULES_COMMUNITY_NOTICE_ID,
    SubscriptionSummary, create_workspace_backup, custom_gacha_presets, format_expiry_label,
    format_unix_utc, inspect_crash_payload, is_loopback_target, list_workspace_backups,
    notice_category_label, parse_duration_spec, resolve_safe_crash_payload_path,
    restore_workspace_backup, verify_workspace_backup,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs;
use std::net::SocketAddr;
use std::path::{Component, Path};
use std::str::FromStr;
use std::sync::Arc;

use crate::state::{AppState, WEB_SESSION_COOKIE_NAME, WEB_SESSION_TTL};

const LOCAL_IPC_TOKEN_HEADER: &str = "x-idolfestive-local-token";
const WEBUI_CSP: &str = "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'";

fn origin_scheme_and_authority(origin: &str) -> Option<(bool, &str)> {
    let trimmed = origin.trim().trim_end_matches('/');
    let (is_https, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (false, r)
    } else {
        return None;
    };
    let auth = rest.split('/').next().unwrap_or("");
    if auth.is_empty() {
        None
    } else {
        Some((is_https, auth))
    }
}

fn strip_default_port(authority: &str, is_https: bool) -> &str {
    let default_suffix = if is_https { ":443" } else { ":80" };
    authority.strip_suffix(default_suffix).unwrap_or(authority)
}

fn authority_matches(a: &str, b: &str, is_https: bool) -> bool {
    let a_norm = strip_default_port(a.trim(), is_https);
    let b_norm = strip_default_port(b.trim(), is_https);
    a_norm.eq_ignore_ascii_case(b_norm)
}

fn is_same_origin_request(headers: &HeaderMap) -> bool {
    let sfs = headers
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_ascii_lowercase());
    if let Some(ref lower) = sfs
        && lower != "same-origin"
        && lower != "none"
    {
        return false;
    }
    if let Some(origin_raw) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        let trimmed = origin_raw.trim();
        // Browsers send `Origin: null` on same-origin form POSTs when a page was served with
        // `Referrer-Policy: no-referrer` or under privacy extensions. Allow it only when the
        // browser-enforced `Sec-Fetch-Site` header explicitly confirms `same-origin`.
        if trimmed.eq_ignore_ascii_case("null") {
            return sfs.as_deref() == Some("same-origin");
        }
        let Some((is_https, origin_host)) = origin_scheme_and_authority(trimmed) else {
            return false;
        };
        let host = headers
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .map(str::trim);
        let fwd_host = headers
            .get("x-forwarded-host")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split(',').next())
            .map(str::trim);
        let matches_host = host.is_some_and(|h| authority_matches(h, origin_host, is_https));
        let matches_fwd = host.is_some_and(|h| {
            let lower = h.to_ascii_lowercase();
            lower.starts_with("127.0.0.1")
                || lower.starts_with("localhost")
                || lower.starts_with("[::1]")
                || lower.starts_with("192.168.")
                || lower.starts_with("10.")
                || lower.starts_with("100.")
        }) && fwd_host.is_some_and(|h| authority_matches(h, origin_host, is_https));
        if !matches_host && !matches_fwd {
            return false;
        }
    }
    true
}

/// Security best practice: add clickjacking, MIME-sniffing, referrer, and CSP headers to all
/// Web Admin and local API responses, and verify Origin/Sec-Fetch-Site on state-changing requests
/// as defense-in-depth alongside `SameSite=Strict` cookies.
async fn webui_security_middleware(req: Request, next: Next) -> Response {
    if matches!(
        *req.method(),
        Method::POST | Method::PUT | Method::DELETE | Method::PATCH
    ) && !is_same_origin_request(req.headers())
    {
        return (
            StatusCode::FORBIDDEN,
            "Blocked cross-origin state-changing request",
        )
            .into_response();
    }

    let mut resp = next.run(req).await;
    let headers = resp.headers_mut();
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
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(WEBUI_CSP),
    );
    resp
}

/// Loopback-only IPC routes used by the local Desktop GUI and `idolfestive --stop`.
/// Always mounted regardless of `web_admin_enabled` and authenticated via `X-IdolFestive-Local-Token`.
pub fn local_ipc_router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/http-log", get(api_http_log))
        .route("/api/http-log/clear", post(api_http_log_clear))
        .route("/api/control/shutdown", post(api_control_shutdown))
        .layer(middleware::from_fn(webui_security_middleware))
}

/// Gatekeeper ensuring browser Web Admin routes strictly return bare 404 Not Found when disabled.
pub async fn web_admin_opt_in_gate(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    if !state.config.read().web_admin_enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    next.run(req).await
}

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/webui/login", get(login_page).post(login_submit))
        .route("/webui/altcha/challenge", get(altcha_challenge_endpoint))
        .route("/webui/logout", post(logout_submit))
        .route("/", get(admin_dashboard))
        .route("/webui/admin/", get(admin_dashboard))
        .route("/webui/admin", get(admin_dashboard))
        .route("/webui/sources/", get(data_sources_page))
        .route("/webui/sources", get(data_sources_page))
        .route("/webui/traffic/", get(http_traffic_page))
        .route("/webui/traffic", get(http_traffic_page))
        .route("/webui/traffic/clear", post(clear_http_traffic))
        .route("/webui/settings/", get(settings_page))
        .route("/webui/settings", get(settings_page))
        .route("/webui/admin/edit_config", post(update_config))
        .route("/webui/user/", get(user_console))
        .route("/webui/user", get(user_console))
        .route("/webui/user/create", post(create_user_account))
        .route("/webui/user/delete", post(delete_user_account))
        .route("/webui/user/edit_properties", post(edit_user_properties))
        .route(
            "/webui/user/subscription/extend",
            post(user_subscription_extend),
        )
        .route(
            "/webui/user/subscription/set_tier",
            post(user_subscription_set_tier),
        )
        .route(
            "/webui/user/subscription/revoke",
            post(user_subscription_revoke),
        )
        .route(
            "/webui/user/set_transfer_code",
            post(set_user_transfer_code),
        )
        .route("/webui/user/add_present", post(add_user_present))
        .route(
            "/webui/user/add_present_bundle",
            post(add_user_present_bundle),
        )
        .route("/webui/user/export/{user_id}", get(export_user_json))
        .route("/webui/user/ban", post(ban_user_account))
        .route("/webui/user/unban", post(unban_user_account))
        .route("/webui/user/kick", post(kick_user_session))
        .route("/webui/notices/", get(notices_console))
        .route("/webui/notices", get(notices_console))
        .route("/webui/notices/profile", post(notices_save_profile))
        .route("/webui/notices/create", post(notices_create))
        .route("/webui/notices/update", post(notices_update))
        .route("/webui/notices/delete", post(notices_delete))
        .route("/webui/notices/theater/settings", post(theater_save_settings))
        .route("/webui/notices/theater/create", post(theater_create_skit))
        .route("/webui/notices/theater/update", post(theater_update_skit))
        .route("/webui/notices/theater/delete", post(theater_delete_skit))
        .route("/webui/notices/theater/pin", post(theater_pin_skit))
        .route("/webui/events/", get(events_console))
        .route("/webui/events", get(events_console))
        .route("/webui/events/start", post(events_start))
        .route("/webui/events/stop", post(events_stop))
        .route("/webui/events/reset", post(events_reset))
        .route("/webui/events/toggle-gacha", post(events_toggle_gacha))
        .route("/webui/events/distribute", post(events_distribute_rewards))
        .route("/webui/events/banners/preset", post(events_banner_preset))
        .route("/webui/events/banners/create", post(events_banner_create))
        .route("/webui/events/banners/toggle", post(events_banner_toggle))
        .route("/webui/events/banners/delete", post(events_banner_delete))
        .route("/webui/apk/", get(apk_patcher_page))
        .route("/webui/apk", get(apk_patcher_page))
        .route("/webui/apk/patch", post(apk_patch_submit))
        .route("/webui/apk/download", get(apk_download_patched))
        .route("/webui/moderation/", get(moderation_console))
        .route("/webui/moderation", get(moderation_console))
        .route("/webui/moderation/unban_user", post(moderation_unban_user))
        .route(
            "/webui/moderation/ban_identifier",
            post(moderation_ban_identifier),
        )
        .route(
            "/webui/moderation/unban_identifier",
            post(moderation_unban_identifier),
        )
        .route(
            "/webui/telemetry/purge",
            post(moderation_purge_crash_reports),
        )
        .route(
            "/webui/telemetry/crash/{id}/download",
            get(moderation_download_crash_report),
        )
        .route(
            "/webui/telemetry/crash/{id}/delete",
            post(moderation_delete_crash_report),
        )
        .route("/webui/help/", get(help_resources_page))
        .route("/webui/help", get(help_resources_page))
        .route("/api/diagnostics", get(api_diagnostics))
        .route("/api/offline-readiness", get(api_offline_readiness))
        .route(
            "/api/backups",
            get(api_list_backups).post(api_create_backup),
        )
        .route("/api/backups/{snapshot_id}/verify", post(api_verify_backup))
        .route(
            "/api/backups/{snapshot_id}/restore",
            post(api_restore_backup),
        )
        .route("/api/sysmon/processes", get(api_sysmon_processes))
        .route("/api/sysmon/irqs", get(api_sysmon_irqs))
        .route("/api/adb/status", get(api_adb_status))
        .layer(middleware::from_fn(webui_security_middleware))
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn url_encode_query(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
    out
}

fn extract_session_cookie(headers: &HeaderMap) -> Option<String> {
    for header_val in headers.get_all(header::COOKIE) {
        let Ok(raw) = header_val.to_str() else {
            continue;
        };
        for part in raw.split(';') {
            let trimmed = part.trim();
            if let Some((name, value)) = trimmed.split_once('=')
                && name.trim() == WEB_SESSION_COOKIE_NAME
            {
                let token = value.trim();
                if !token.is_empty() {
                    return Some(token.to_string());
                }
            }
        }
    }
    None
}

fn peer_socket_addr(parts: &Parts) -> Option<SocketAddr> {
    if let Some(ConnectInfo(addr)) = parts.extensions.get::<ConnectInfo<SocketAddr>>() {
        return Some(*addr);
    }
    if let Some(MockConnectInfo(addr)) = parts.extensions.get::<MockConnectInfo<SocketAddr>>() {
        return Some(*addr);
    }
    None
}

fn build_session_cookie_header(token: &str) -> String {
    format!(
        "{}={}; HttpOnly; SameSite=Strict; Path=/; Max-Age={}",
        WEB_SESSION_COOKIE_NAME,
        token,
        WEB_SESSION_TTL.as_secs()
    )
}

fn build_clear_cookie_header() -> String {
    format!(
        "{}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0",
        WEB_SESSION_COOKIE_NAME
    )
}

fn html_response_no_store(status: StatusCode, body: String) -> Response {
    let mut resp = (status, Html(body)).into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

fn api_unconfigured_response() -> Response {
    (
        StatusCode::FORBIDDEN,
        Json(json!({
            "error": "web_admin_not_configured",
            "message": "Web Admin security is not configured. Set an Argon2id password via CLI (idolfestive --set-webadmin-password) or Desktop GUI Settings."
        })),
    )
        .into_response()
}

fn api_unauthorized_response() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({
            "error": "unauthorized",
            "message": "Sign in at /webui/login first."
        })),
    )
        .into_response()
}

struct AuthenticatedWebAdmin {
    username: String,
}

impl FromRequestParts<Arc<AppState>> for AuthenticatedWebAdmin {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        state.sync_web_admin_from_disk();
        let cfg = state.config.read().clone();
        if !cfg.is_web_admin_configured() {
            return Err(render_setup_required_response(state));
        }
        if let Some(token) = extract_session_cookie(&parts.headers)
            && let Some(username) = state.web_auth.validate_session(&token, &cfg.admin_password)
        {
            return Ok(Self { username });
        }
        Err(Redirect::to("/webui/login").into_response())
    }
}

struct LoginGuard {
    client_ip: String,
}

impl FromRequestParts<Arc<AppState>> for LoginGuard {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        state.sync_web_admin_from_disk();
        let configured = state.config.read().is_web_admin_configured();
        if !configured {
            return Err(render_setup_required_response(state));
        }
        let client_ip = peer_socket_addr(parts)
            .map(|a| a.ip().to_string())
            .unwrap_or_else(|| "unknown".to_string());
        Ok(Self { client_ip })
    }
}

struct ApiAuth;

impl FromRequestParts<Arc<AppState>> for ApiAuth {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        state.sync_web_admin_from_disk();
        let is_loopback = peer_socket_addr(parts).is_some_and(|addr| addr.ip().is_loopback());
        let presented_token = parts
            .headers
            .get(LOCAL_IPC_TOKEN_HEADER)
            .and_then(|v| v.to_str().ok());
        if is_loopback && state.verify_local_ipc_token(presented_token) {
            return Ok(Self);
        }

        let cfg = state.config.read().clone();
        if !cfg.is_web_admin_configured() {
            return Err(api_unconfigured_response());
        }
        if let Some(token) = extract_session_cookie(&parts.headers)
            && state
                .web_auth
                .validate_session(&token, &cfg.admin_password)
                .is_some()
        {
            return Ok(Self);
        }
        Err(api_unauthorized_response())
    }
}

fn classify_cdn_mode(cdn_server: &str) -> &'static str {
    let trimmed = cdn_server.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("idolfestive")
        || trimmed.eq_ignore_ascii_case("local")
    {
        return "local";
    }
    if trimmed.eq_ignore_ascii_case("idolfestive_tls") {
        return "local_tls";
    }
    "custom"
}

fn validate_http_cdn_url(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Custom CDN server URL cannot be empty.");
    }
    // Security best practice: restrict operator-supplied upstream CDN URLs to explicit
    // http/https schemes with a valid host and no control/whitespace characters.
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("Custom CDN server URL cannot contain whitespace or control characters.");
    }
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .ok_or("Custom CDN server URL must start with http:// or https://.")?;
    let host_port = rest.split('/').next().unwrap_or("");
    if host_port.is_empty() || host_port.starts_with('@') || host_port.contains('@') {
        return Err("Custom CDN server URL must include a valid host without credentials.");
    }
    Ok(trimmed.to_string())
}

fn resolve_cdn_server(mode: &str, custom_url: &str) -> Result<String, &'static str> {
    match mode.trim() {
        "local" | "idolfestive" => Ok("idolfestive".to_string()),
        "local_tls" | "idolfestive_tls" => Ok("idolfestive_tls".to_string()),
        "custom" | "" => validate_http_cdn_url(custom_url),
        _ => Err("Unknown CDN mode selected."),
    }
}

fn classify_fallback_mode(_fallback_url: &str) -> &'static str {
    "custom"
}

fn format_uptime(secs: u64) -> String {
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    let rem = secs % 60;
    if days > 0 {
        format!("{}d {}h {}m", days, hours, mins)
    } else if hours > 0 {
        format!("{}h {}m {}s", hours, mins, rem)
    } else if mins > 0 {
        format!("{}m {}s", mins, rem)
    } else {
        format!("{}s", rem)
    }
}

fn format_utc_timestamp(ts: i64) -> String {
    DateTime::<Utc>::from_timestamp(ts, 0)
        .map(|dt| dt.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|| ts.to_string())
}

fn card_rarity_label(rarity: i32) -> &'static str {
    match rarity {
        CARD_RARITY_TYPE_RARE => "R",
        CARD_RARITY_TYPE_S_RARE => "SR",
        CARD_RARITY_TYPE_U_RARE => "UR",
        _ => "Card",
    }
}

const DURATION_SELECT_OPTIONS: &str = r#"<option value="permanent">Permanent</option>
<option value="30m">30 minutes (30m)</option>
<option value="1h">1 hour (1h)</option>
<option value="24h">24 hours (24h)</option>
<option value="7d">7 days (7d)</option>
<option value="30d">30 days (30d)</option>"#;

fn truncate_identifier(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "-".to_string();
    }
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let keep = max_chars.saturating_sub(3);
    let head: String = trimmed.chars().take(keep).collect();
    format!("{}...", head)
}

fn ban_kind_badge(ban_kind: &str) -> String {
    match ban_kind.trim() {
        BAN_KIND_FULL => "<span class=\"tag-err\">Full Ban</span>".to_string(),
        BAN_KIND_WARNING => "<span class=\"tag-skip\">Warning</span>".to_string(),
        BAN_KIND_SCENE => "<span class=\"tag-skip\">Scene Restriction</span>".to_string(),
        other => format!("<span class=\"tag-neutral\">{}</span>", escape_html(other)),
    }
}

fn audit_action_badge(action: &str) -> String {
    let clean = action.trim();
    let cls = match clean {
        "ban" | "ban_identifier" => "tag-err",
        "warn" | "kick_session" => "tag-skip",
        "unban" | "unban_identifier" => "tag-ok",
        _ => "tag-neutral",
    };
    format!("<span class=\"{}\">{}</span>", cls, escape_html(clean))
}

fn crash_source_badge(source: &str) -> String {
    let clean = source.trim();
    if clean.is_empty() {
        return "<span class=\"tag-neutral\">unknown</span>".to_string();
    }
    let cls = match clean {
        "crashlytics_report" | "crashlytics_minidump" | "unity_error" => "tag-err",
        "smartbeat_error" | "smartbeat_minidump" => "tag-skip",
        _ => "tag-neutral",
    };
    format!("<span class=\"{}\">{}</span>", cls, escape_html(clean))
}

fn is_safe_relative_crash_path(rel: &str) -> bool {
    let trimmed = rel.trim();
    if trimmed.is_empty() {
        return false;
    }
    let p = Path::new(trimmed);
    if p.is_absolute() {
        return false;
    }
    let mut saw_normal = false;
    for comp in p.components() {
        match comp {
            Component::Normal(_) => saw_normal = true,
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    saw_normal
}

fn purge_crash_files_on_disk(workspace_root: &Path, recorded_paths: &[String]) -> usize {
    let mut removed = 0usize;
    for rel in recorded_paths {
        if !is_safe_relative_crash_path(rel) {
            continue;
        }
        let full = workspace_root.join(rel.trim());
        if full.is_file() && fs::remove_file(&full).is_ok() {
            removed += 1;
        }
    }
    let crash_dir = workspace_root.join("crashes");
    if let Ok(entries) = fs::read_dir(&crash_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let is_bin = path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("bin"));
            if is_bin && path.is_file() && fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
    }
    removed
}

fn build_diagnostics_json(state: &AppState) -> Value {
    let mem = MemorySnapshot::current();
    let cfg = state.config.read().clone();
    let user_count = state.userdata.user_count().unwrap_or(0);
    let active_bans = state.userdata.active_ban_count().unwrap_or(0);
    let crash_reports = state.userdata.crash_report_count().unwrap_or(0);
    let active_events = state.serverstate.active_events().unwrap_or_default();
    let scheduled_tasks = state.serverstate.scheduled_tasks().unwrap_or_default();
    let default_locale = state.locales.get(None);

    let offline_readiness = state.local_cdn.evaluate_offline_readiness(
        &state.paths,
        &cfg,
        Some(&state.asset_index),
        false,
    );

    json!({
        "uptime_seconds": state.started_at.elapsed().as_secs_f64(),
        "run_mode": state.run_mode,
        "runtime_environment": idolfestive_core::RuntimeEnvironment::detect().label(),
        "region_init_mode": state.region_init_mode.to_string(),
        "web_admin_configured": cfg.is_web_admin_configured(),
        "offline_readiness": offline_readiness,
        "memory": mem,
        "server_state": {
            "active_events": active_events,
            "scheduled_tasks": scheduled_tasks,
        },
        "data_source": {
            "requested_mode": state.paths.requested_mode.to_string(),
            "effective_mode": state.paths.effective_mode,
            "static_dir": state.paths.static_dir,
            "gl_db_dir": state.paths.gl_db_dir,
            "jp_db_dir": state.paths.jp_db_dir,
            "decisions": state.paths.decisions,
        },
        "regions": state.region_reports,
        "startup_phases": state.startup_phases,
        "loaded_counts": {
            "locales": state.locales.locales.keys().cloned().collect::<Vec<_>>(),
            "cards": default_locale.masterdata.cards.len(),
            "members": default_locale.masterdata.members.len(),
            "lives": default_locale.masterdata.lives.len(),
            "live_difficulties": default_locale.masterdata.live_difficulties.len(),
            "missions": default_locale.masterdata.missions.len(),
            "training_trees": default_locale.masterdata.training_trees.len(),
            "gachas": state.locales.serverdata.gachas.len(),
            "trades": state.locales.serverdata.trades.len(),
            "asset_metapacks": state.asset_index.metapacks.len(),
            "asset_packs": state.asset_index.packs.len(),
            "registered_users": user_count,
            "active_bans": active_bans,
            "crash_reports": crash_reports,
        },
        "runtime_config": {
            "server_address": cfg.server_address,
            "cdn_server": cfg.cdn_server,
            "local_cdn_path": cfg.local_cdn_path,
            "cdn_partial_file_capability": cfg.cdn_partial_file_capability,
            "cdn_fallback_enabled": cfg.cdn_fallback_enabled,
            "cdn_fallback_url": cfg.cdn_fallback_url,
            "region_init_mode": cfg.region_init_mode.to_string(),
            "resource_config_type": cfg.resource_config_type,
            "timezone": cfg.timezone,
            "tutorial": cfg.tutorial,
            "tap_bond_gain": cfg.tap_bond_gain,
            "mission_multiplier": cfg.mission_multiplier,
            "maintenance_url": cfg.maintenance_url,
            "telemetry_mode": cfg.telemetry_mode,
            "crash_retention_days": cfg.crash_retention_days,
            "server_notice_enabled": cfg.server_notice_enabled,
            "server_notice_version": cfg.server_notice_version,
            "web_admin_configured": cfg.is_web_admin_configured(),
        }
    })
}

async fn api_diagnostics(_auth: ApiAuth, State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(build_diagnostics_json(&state))
}

async fn api_offline_readiness(_auth: ApiAuth, State(state): State<Arc<AppState>>) -> Json<Value> {
    let cfg = state.config.read().clone();
    let report = state.local_cdn.evaluate_offline_readiness(
        &state.paths,
        &cfg,
        Some(&state.asset_index),
        true,
    );
    Json(json!(report))
}

#[derive(Debug, Deserialize)]
struct HttpLogQuery {
    #[serde(default)]
    limit: Option<usize>,
}

async fn api_http_log(
    _auth: ApiAuth,
    State(state): State<Arc<AppState>>,
    Query(q): Query<HttpLogQuery>,
) -> Json<Value> {
    let snap = state.http_log.snapshot(q.limit.unwrap_or(200));
    Json(json!(snap))
}

async fn api_http_log_clear(_auth: ApiAuth, State(state): State<Arc<AppState>>) -> Json<Value> {
    state.http_log.clear();
    Json(json!({ "status": "cleared" }))
}

#[derive(Debug, Deserialize)]
struct CreateBackupRequest {
    #[serde(default)]
    label: Option<String>,
}

async fn api_list_backups(_auth: ApiAuth, State(state): State<Arc<AppState>>) -> Response {
    match list_workspace_backups(&state.paths.backup_dir) {
        Ok(list) => Json(json!({ "backups": list })).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_create_backup(
    _auth: ApiAuth,
    State(state): State<Arc<AppState>>,
    body: Option<Json<CreateBackupRequest>>,
) -> Response {
    let label = body.and_then(|b| b.0.label);
    match create_workspace_backup(&state.paths, label.as_deref(), state.region_init_mode) {
        Ok(manifest) => Json(json!(manifest)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_verify_backup(
    _auth: ApiAuth,
    State(state): State<Arc<AppState>>,
    AxumPath(snapshot_id): AxumPath<String>,
) -> Response {
    match verify_workspace_backup(&state.paths.backup_dir, &snapshot_id) {
        Ok(report) => Json(json!(report)).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

async fn api_restore_backup(
    _auth: ApiAuth,
    State(state): State<Arc<AppState>>,
    AxumPath(snapshot_id): AxumPath<String>,
) -> Response {
    match restore_workspace_backup(&state.paths, &snapshot_id) {
        Ok(report) => Json(json!(report)).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Debug, Deserialize)]
struct ProcessQuery {
    #[serde(default)]
    idolfestive_only: bool,
    #[serde(default)]
    limit: Option<usize>,
}

async fn api_sysmon_processes(_auth: ApiAuth, Query(q): Query<ProcessQuery>) -> Response {
    match read_processes(q.idolfestive_only, q.limit.unwrap_or(80)) {
        Ok(snap) => Json(json!(snap)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_sysmon_irqs(_auth: ApiAuth) -> Response {
    match read_irq_snapshot() {
        Ok(snap) => Json(json!(snap)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_adb_status(_auth: ApiAuth, State(state): State<Arc<AppState>>) -> Json<Value> {
    let cfg = state.config.read().clone();
    let preferred = if cfg.adb.preferred_serial.trim().is_empty() {
        None
    } else {
        Some(cfg.adb.preferred_serial.as_str())
    };
    let snap = inspect_adb(preferred);
    Json(json!({
        "config": cfg.adb,
        "snapshot": snap,
    }))
}

async fn api_control_shutdown(_auth: ApiAuth, State(state): State<Arc<AppState>>) -> Json<Value> {
    state.shutdown_notify.notify_waiters();
    Json(json!({
        "status": "shutting_down",
        "pid": std::process::id(),
        "run_mode": state.run_mode,
    }))
}

const SHARED_CSS: &str = r#"
@property --drawer-backdrop {
  syntax: "<number>";
  inherits: true;
  initial-value: 0;
}
:root {
  --bg: #f8fafc;
  --surface: #ffffff;
  --surface-alt: #f1f5f9;
  --header-bg: rgba(255, 255, 255, 0.9);
  --border: #cbd5e1;
  --border-subtle: #e2e8f0;
  --ink: #0f172a;
  --muted: #475569;
  --accent: #2563eb;
  --accent-hover: #1d4ed8;
  --accent-ink: #ffffff;
  --accent-soft: #eff6ff;
  --danger: #dc2626;
  --danger-hover: #b91c1c;
  --danger-ink: #ffffff;
  --ok-bg: #dcfce7;
  --ok-ink: #166534;
  --warn-bg: #fef3c7;
  --warn-ink: #92400e;
  --err-bg: #fee2e2;
  --err-ink: #991b1b;
  --shadow-sm: 0 1px 2px rgba(15, 23, 42, 0.05);
  --shadow-lg: 0 14px 32px rgba(15, 23, 42, 0.18);
  --scrollbar-track: #f1f5f9;
  --scrollbar-thumb: #94a3b8;
  --sidebar-w: 248px;
  --sidebar-collapsed-w: 68px;
  --drawer-w: min(84vw, 288px);
  color-scheme: light dark;
  accent-color: var(--accent);
  scrollbar-color: var(--scrollbar-thumb) var(--scrollbar-track);
}
[data-theme="light"] {
  color-scheme: light;
}
[data-theme="dark"] {
  --bg: #0b1120;
  --surface: #111827;
  --surface-alt: #1e293b;
  --header-bg: rgba(17, 24, 39, 0.9);
  --border: #334155;
  --border-subtle: #1f2937;
  --ink: #f8fafc;
  --muted: #94a3b8;
  --accent: #38bdf8;
  --accent-hover: #7dd3fc;
  --accent-ink: #082f49;
  --accent-soft: rgba(56, 189, 248, 0.14);
  --danger: #f87171;
  --danger-hover: #fca5a5;
  --danger-ink: #450a0a;
  --ok-bg: rgba(34, 197, 94, 0.16);
  --ok-ink: #86efac;
  --warn-bg: rgba(245, 158, 11, 0.18);
  --warn-ink: #fde68a;
  --err-bg: rgba(239, 68, 68, 0.18);
  --err-ink: #fca5a5;
  --shadow-sm: 0 1px 2px rgba(0, 0, 0, 0.35);
  --shadow-lg: 0 18px 40px rgba(0, 0, 0, 0.55);
  --scrollbar-track: #111827;
  --scrollbar-thumb: #475569;
  color-scheme: dark;
}
@supports not (scrollbar-color: auto) {
  ::-webkit-scrollbar { width: 10px; height: 10px; }
  ::-webkit-scrollbar-track { background: var(--scrollbar-track); }
  ::-webkit-scrollbar-thumb { background: var(--scrollbar-thumb); border-radius: 999px; }
}
*, *::before, *::after { box-sizing: border-box; }
html {
  scroll-behavior: smooth;
  overflow-x: clip;
}
body {
  margin: 0;
  background: var(--bg);
  color: var(--ink);
  font-family: system-ui, -apple-system, "Segoe UI", Roboto, sans-serif;
  font-size: 1rem;
  line-height: 1.5;
  overflow-x: clip;
}
a[href], button, select, summary, input[type="checkbox"], label[for] { cursor: pointer; }
button:disabled, input:disabled, select:disabled, textarea:disabled { cursor: not-allowed; opacity: 0.6; }
:focus-visible { outline: 3px solid var(--accent); outline-offset: 2px; }
:target { scroll-margin-top: 4.5rem; }

/* Public auth header (Login / Setup Required pages) */
.site-header {
  position: sticky;
  inset-block-start: 0;
  z-index: 30;
  background: var(--header-bg);
  backdrop-filter: blur(12px);
  -webkit-backdrop-filter: blur(12px);
  border-bottom: 1px solid var(--border);
  padding: 0.45rem 0.95rem;
}
.header-inner {
  max-width: 1120px;
  margin: 0 auto;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 0.75rem;
  min-block-size: 3rem;
}
.brand-group {
  display: flex;
  align-items: center;
  gap: 0.55rem;
  min-width: 0;
}
.brand {
  font-weight: 700;
  font-size: 1rem;
  letter-spacing: -0.01em;
  color: var(--ink);
  text-decoration: none;
  display: inline-flex;
  align-items: center;
  gap: 0.45rem;
  min-height: 44px;
}
.brand-dot {
  width: 0.55rem;
  height: 0.55rem;
  border-radius: 999px;
  background: var(--accent);
  flex-shrink: 0;
}
.user-pill {
  font-size: 0.78rem;
  color: var(--muted);
  background: var(--surface-alt);
  border: 1px solid var(--border);
  padding: 0.2rem 0.55rem;
  border-radius: 999px;
  white-space: nowrap;
}

/* Authenticated app shell: collapsible desktop sidebar + mobile swipe drawer */
.app-shell {
  display: block;
  min-height: 100dvh;
}
.mobile-topbar {
  position: sticky;
  inset-block-start: 0;
  z-index: 30;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 0.6rem;
  min-height: 3.5rem;
  padding: 0.45rem 0.85rem;
  background: var(--header-bg);
  backdrop-filter: blur(12px);
  -webkit-backdrop-filter: blur(12px);
  border-bottom: 1px solid var(--border);
}
.mobile-topbar-left {
  display: flex;
  align-items: center;
  gap: 0.55rem;
  min-width: 0;
}
.mobile-page-title {
  font-size: 0.92rem;
  font-weight: 600;
  color: var(--ink);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.app-main-col {
  min-width: 0;
  display: flex;
  flex-direction: column;
  min-height: calc(100dvh - 3.5rem);
}

/* Drawer defaults for narrow screens (< 960px); switches to persistent sidebar at 960px+ */
.app-drawer {
  position: fixed;
  inset: 0;
  width: 100%;
  height: 100%;
  margin: 0;
  padding: 0;
  border: 0;
  background: rgba(15, 23, 42, var(--drawer-backdrop, 0));
  color: var(--ink);
  display: none;
  grid-template-columns: var(--drawer-w) 100%;
  overflow-x: auto;
  overflow-y: hidden;
  overscroll-behavior-x: contain;
  scroll-snap-type: x mandatory;
  scrollbar-width: none;
  z-index: 60;
}
.app-drawer::-webkit-scrollbar { display: none; }
.app-drawer:popover-open,
.app-drawer.is-open {
  display: grid;
}
.app-drawer::backdrop {
  background: transparent;
}
.drawer-panel {
  width: var(--drawer-w);
  height: 100svh;
  background: var(--surface);
  border-right: 1px solid var(--border);
  box-shadow: var(--shadow-lg);
  display: flex;
  flex-direction: column;
  overflow: hidden;
  scroll-snap-align: start;
  scroll-snap-stop: always;
}
.drawer-scrim {
  display: block;
  width: 100%;
  height: 100svh;
  scroll-snap-align: start;
  scroll-initial-target: nearest;
}
@supports (animation-timeline: scroll()) {
  @keyframes drawer-backdrop-fade {
    from { --drawer-backdrop: 0.48; }
    to { --drawer-backdrop: 0; }
  }
  .app-drawer {
    animation: drawer-backdrop-fade linear both;
    animation-timeline: scroll(self inline);
  }
}

/* Sidebar internals matching Desktop GUI categories */
.sidebar-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 0.5rem;
  padding: 0.85rem 0.85rem 0.75rem;
  border-bottom: 1px solid var(--border-subtle);
  flex-shrink: 0;
}
.sidebar-brand {
  display: flex;
  align-items: center;
  gap: 0.55rem;
  min-width: 0;
  text-decoration: none;
  color: var(--ink);
}
.sidebar-brand-text {
  display: flex;
  flex-direction: column;
  min-width: 0;
  line-height: 1.2;
}
.sidebar-brand-title {
  font-size: 0.98rem;
  font-weight: 700;
  letter-spacing: -0.01em;
}
.sidebar-brand-sub {
  font-size: 0.74rem;
  color: var(--muted);
}
.icon-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 38px;
  height: 38px;
  padding: 0;
  border-radius: 8px;
  border: 1px solid transparent;
  background: transparent;
  color: var(--muted);
  flex-shrink: 0;
  transition: background-color 140ms ease, color 140ms ease, border-color 140ms ease;
}
.icon-btn:hover {
  background: var(--surface-alt);
  color: var(--ink);
  border-color: var(--border-subtle);
}
.sidebar-collapse-btn { display: none; }
.drawer-close-btn { display: inline-flex; width: 44px; height: 44px; }

.sidebar-nav {
  flex: 1 1 auto;
  overflow-y: auto;
  padding: 0.65rem 0.6rem;
  display: flex;
  flex-direction: column;
  gap: 0.85rem;
}
.nav-group {
  display: flex;
  flex-direction: column;
  gap: 0.15rem;
}
.nav-group-label {
  font-size: 0.72rem;
  font-weight: 700;
  letter-spacing: 0.04em;
  text-transform: uppercase;
  color: var(--muted);
  padding: 0.2rem 0.65rem 0.25rem;
}
.nav-list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 0.15rem;
}
.side-link,
.side-action {
  display: flex;
  align-items: center;
  gap: 0.65rem;
  width: 100%;
  min-height: 40px;
  padding: 0.45rem 0.65rem;
  border-radius: 8px;
  border: 1px solid transparent;
  background: transparent;
  color: var(--ink);
  text-decoration: none;
  font: inherit;
  font-size: 0.9rem;
  font-weight: 500;
  white-space: nowrap;
  overflow: hidden;
  transition: background-color 140ms ease, color 140ms ease, border-color 140ms ease;
}
.side-link:hover,
.side-action:hover {
  background: var(--surface-alt);
}
.side-link[aria-current="page"] {
  background: var(--accent-soft);
  color: var(--accent);
  border-color: color-mix(in srgb, var(--accent) 35%, transparent);
  font-weight: 600;
}
.side-link .nav-icon,
.side-action .nav-icon {
  color: var(--muted);
}
.side-link[aria-current="page"] .nav-icon {
  color: var(--accent);
}
.nav-label {
  overflow: hidden;
  text-overflow: ellipsis;
}
.sidebar-footer {
  flex-shrink: 0;
  border-top: 1px solid var(--border-subtle);
  padding: 0.6rem;
  display: flex;
  flex-direction: column;
  gap: 0.2rem;
}
.sidebar-user-meta {
  font-size: 0.78rem;
  color: var(--muted);
  padding: 0.25rem 0.65rem 0.35rem;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.sidebar-footer .inline-form { width: 100%; }
.inline-form { display: inline-flex; margin: 0; }
.nav-icon {
  width: 1.1rem;
  height: 1.1rem;
  flex-shrink: 0;
}

/* Desktop persistent collapsible sidebar (960px+) */
@media (min-width: 960px) {
  .app-shell {
    display: flex;
    align-items: stretch;
  }
  .mobile-topbar {
    display: none;
  }
  .app-main-col {
    flex: 1 1 0;
    min-height: 100dvh;
  }
  .app-drawer {
    position: sticky;
    top: 0;
    inset-inline-start: 0;
    inset-inline-end: auto;
    inset-block-end: auto;
    display: block;
    width: var(--sidebar-w);
    flex: 0 0 var(--sidebar-w);
    height: 100dvh;
    background: var(--surface);
    border-right: 1px solid var(--border);
    overflow: visible;
    animation: none;
    z-index: 20;
    transition: width 180ms ease, flex-basis 180ms ease;
  }
  .drawer-panel {
    width: 100%;
    height: 100%;
    border-right: 0;
    box-shadow: none;
    scroll-snap-align: none;
  }
  .drawer-scrim { display: none; }
  .drawer-close-btn { display: none; }
  .sidebar-collapse-btn { display: inline-flex; }

  html[data-sidebar="collapsed"] .app-drawer {
    width: var(--sidebar-collapsed-w);
    flex-basis: var(--sidebar-collapsed-w);
  }
  html[data-sidebar="collapsed"] .sidebar-head {
    justify-content: center;
    padding: 0.85rem 0.5rem 0.75rem;
  }
  html[data-sidebar="collapsed"] .sidebar-brand,
  html[data-sidebar="collapsed"] .nav-group-label,
  html[data-sidebar="collapsed"] .nav-label,
  html[data-sidebar="collapsed"] .sidebar-user-meta {
    display: none;
  }
  html[data-sidebar="collapsed"] .sidebar-nav {
    padding: 0.65rem 0.45rem;
    gap: 0.5rem;
  }
  html[data-sidebar="collapsed"] .nav-group + .nav-group {
    padding-top: 0.5rem;
    border-top: 1px solid var(--border-subtle);
  }
  html[data-sidebar="collapsed"] .side-link,
  html[data-sidebar="collapsed"] .side-action {
    justify-content: center;
    padding: 0;
    width: 44px;
    height: 40px;
    margin: 0 auto;
  }
  html[data-sidebar="collapsed"] .sidebar-footer {
    align-items: center;
    padding: 0.6rem 0.45rem;
  }
  html[data-sidebar="collapsed"] .sidebar-footer .inline-form {
    width: auto;
  }
  html[data-sidebar="collapsed"] .sidebar-collapse-btn svg {
    transform: rotate(180deg);
  }
}

/* Buttons */
.btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 0.4rem;
  min-height: 44px;
  padding: 0 0.95rem;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--surface);
  color: var(--ink);
  font: inherit;
  font-size: 0.9rem;
  font-weight: 600;
  text-decoration: none;
  white-space: nowrap;
  transition: background-color 140ms ease, border-color 140ms ease, transform 100ms ease;
}
.btn:hover { background: var(--surface-alt); }
.btn:active { transform: translateY(1px); }
.btn-primary {
  background: var(--accent);
  border-color: var(--accent);
  color: var(--accent-ink);
}
.btn-primary:hover { background: var(--accent-hover); border-color: var(--accent-hover); }
.btn-danger {
  background: var(--danger);
  border-color: var(--danger);
  color: var(--danger-ink);
}
.btn-danger:hover { background: var(--danger-hover); border-color: var(--danger-hover); }
.btn-sm {
  min-height: 40px;
  padding: 0 0.75rem;
  font-size: 0.85rem;
}
.btn-row {
  display: flex;
  flex-wrap: wrap;
  gap: 0.55rem;
  margin-top: 1rem;
}

/* Main workspace container */
main {
  width: 100%;
  max-width: 1120px;
  margin: 0 auto;
  padding: 1rem 0.9rem 2.5rem;
  flex: 1 0 auto;
}
.auth-main {
  max-width: 540px;
  margin: 1.25rem auto 2.5rem;
}
.page-head {
  display: flex;
  flex-wrap: wrap;
  align-items: flex-start;
  justify-content: space-between;
  gap: 0.65rem 1rem;
  margin-bottom: 1.15rem;
}
.page-head-text { min-width: 0; flex: 1 1 260px; }
h1 {
  margin: 0 0 0.25rem;
  font-size: clamp(1.3rem, 1.15rem + 0.75vw, 1.65rem);
  line-height: 1.22;
  letter-spacing: -0.02em;
}
h2 {
  margin: 0 0 0.75rem;
  font-size: clamp(1rem, 0.95rem + 0.3vw, 1.14rem);
  line-height: 1.3;
  letter-spacing: -0.01em;
}
h3 { margin: 1rem 0 0.45rem; font-size: 0.96rem; }
.lead { margin: 0; color: var(--muted); font-size: 0.92rem; max-width: 72ch; }
.muted { color: var(--muted); font-size: 0.88rem; }

/* Single-row horizontal scrolling tabs (modern-web-guidance/tabs) */
.tabs-wrap {
  margin-bottom: 1rem;
}
.tablist {
  display: flex;
  align-items: stretch;
  gap: 0.15rem;
  overflow-x: auto;
  overscroll-behavior-x: contain;
  scroll-snap-type: inline proximity;
  scrollbar-width: none;
  border-bottom: 1px solid var(--border);
  margin-bottom: 1rem;
}
.tablist::-webkit-scrollbar { display: none; }
.tab-btn {
  flex: none;
  position: relative;
  display: inline-flex;
  align-items: center;
  gap: 0.4rem;
  min-height: 44px;
  padding: 0.5rem 0.88rem;
  background: transparent;
  border: 0;
  border-radius: 8px 8px 0 0;
  color: var(--muted);
  font: inherit;
  font-size: 0.9rem;
  font-weight: 600;
  white-space: nowrap;
  scroll-snap-align: start;
  transition: color 140ms ease, background-color 140ms ease;
}
.tab-btn:hover {
  color: var(--ink);
  background: var(--surface-alt);
}
.tab-btn[aria-selected="true"] {
  color: var(--accent);
}
.tab-btn[aria-selected="true"]::after {
  content: "";
  position: absolute;
  inset-inline: 0.35rem;
  inset-block-end: 0;
  border-block-end: 2.5px solid var(--accent);
  border-radius: 2px 2px 0 0;
}
.tab-count {
  font-size: 0.74rem;
  font-weight: 600;
  padding: 0.06rem 0.42rem;
  border-radius: 999px;
  background: var(--surface-alt);
  color: var(--muted);
  border: 1px solid var(--border-subtle);
  font-variant-numeric: tabular-nums;
}
.tab-btn[aria-selected="true"] .tab-count {
  background: var(--accent-soft);
  color: var(--accent);
  border-color: color-mix(in srgb, var(--accent) 45%, transparent);
}
/* Keep [role="tabpanel"] boxless so hidden="until-found" collapses cleanly */
[role="tabpanel"] {
  margin: 0;
  padding: 0;
  border: 0;
  background: transparent;
}

/* Panels, fieldsets & disclosures */
.panel {
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 12px;
  padding: 0.95rem;
  margin-bottom: 1rem;
  box-shadow: var(--shadow-sm);
}
.panel-head {
  display: flex;
  flex-wrap: wrap;
  justify-content: space-between;
  align-items: center;
  gap: 0.5rem 0.75rem;
  margin-bottom: 0.75rem;
}
.panel-head h2 { margin: 0; }
.subpanel {
  background: var(--surface-alt);
  border: 1px solid var(--border-subtle);
  border-radius: 10px;
  padding: 0.9rem;
  margin-top: 0.9rem;
}
.subpanel h3 { margin-top: 0; }
.settings-group {
  border: 1px solid var(--border-subtle);
  border-radius: 10px;
  padding: 0.9rem;
  margin: 0 0 1rem;
  background: var(--surface);
}
.settings-group:last-of-type { margin-bottom: 0; }
.settings-group legend {
  padding: 0 0.45rem;
  font-size: 0.92rem;
  font-weight: 700;
  color: var(--ink);
}
.kv-list {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 0.55rem 1rem;
  margin: 0.75rem 0 0;
}
.kv-item {
  background: var(--surface-alt);
  border: 1px solid var(--border-subtle);
  border-radius: 8px;
  padding: 0.55rem 0.75rem;
  min-width: 0;
}
.kv-item dt {
  font-size: 0.76rem;
  font-weight: 600;
  color: var(--muted);
  margin: 0;
}
.kv-item dd {
  margin: 0.15rem 0 0;
  font-size: 0.86rem;
  word-break: break-all;
}
details.disclosure {
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 12px;
  margin-bottom: 1rem;
  box-shadow: var(--shadow-sm);
}
details.disclosure.disclosure-nested {
  background: var(--surface-alt);
  border-color: var(--border-subtle);
  border-radius: 10px;
  margin: 0.85rem 0 0;
  box-shadow: none;
}
details.disclosure > summary {
  list-style: none;
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 0.5rem 0.75rem;
  min-height: 48px;
  padding: 0.7rem 0.95rem;
  font-weight: 600;
  font-size: 0.98rem;
  color: var(--ink);
  border-radius: 11px;
  transition: background-color 140ms ease;
}
details.disclosure > summary::-webkit-details-marker { display: none; }
details.disclosure > summary:hover { background: var(--surface-alt); }
details.disclosure.disclosure-nested > summary:hover { background: var(--border-subtle); }
details.disclosure[open] > summary {
  border-bottom: 1px solid var(--border-subtle);
  border-bottom-left-radius: 0;
  border-bottom-right-radius: 0;
}
.summary-title {
  display: inline-flex;
  align-items: center;
  gap: 0.5rem;
  min-width: 0;
}
.summary-title::before {
  content: "";
  width: 0.45rem;
  height: 0.45rem;
  border-right: 2px solid var(--muted);
  border-bottom: 2px solid var(--muted);
  transform: rotate(-45deg);
  transition: transform 160ms ease;
  flex-shrink: 0;
}
details.disclosure[open] > summary .summary-title::before {
  transform: rotate(45deg);
}
.summary-meta {
  display: inline-flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.4rem;
  font-size: 0.82rem;
  font-weight: 500;
  color: var(--muted);
}
.disclosure-body {
  padding: 0.95rem;
}

/* 3-tier responsive stat grid (2-col mobile -> 3-col tablet -> 4-col desktop) */
.stat-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 0.6rem;
}
.stat {
  background: var(--surface-alt);
  border: 1px solid var(--border-subtle);
  border-radius: 10px;
  padding: 0.7rem 0.8rem;
  min-width: 0;
}
.stat-label { font-size: 0.78rem; color: var(--muted); font-weight: 500; }
.stat-value {
  font-size: clamp(0.98rem, 0.92rem + 0.32vw, 1.15rem);
  font-weight: 700;
  font-variant-numeric: tabular-nums;
  margin-top: 0.2rem;
  word-break: break-word;
}
.stat-link {
  color: inherit;
  text-decoration: none;
  display: inline-flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.4rem;
  min-height: 32px;
}
.stat-link:hover { text-decoration: underline; text-underline-offset: 2px; }
.inline-link {
  color: var(--accent);
  font-weight: 600;
  text-decoration: underline;
  text-underline-offset: 2px;
  display: inline-flex;
  align-items: center;
  min-height: 44px;
}

/* Selected account header banner */
.account-banner {
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 12px;
  padding: 0.9rem 1rem;
  margin-bottom: 1rem;
  box-shadow: var(--shadow-sm);
}
.account-banner-top {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 0.6rem 0.85rem;
  margin-bottom: 0.75rem;
}
.account-banner-id {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.5rem;
}
.account-banner-name {
  font-size: 1.05rem;
  font-weight: 700;
}

/* Container-query responsive tables (card layout below 680px, sticky table at 680px+) */
.table-wrap {
  width: 100%;
  max-inline-size: 100%;
  overflow-x: auto;
  container-type: inline-size;
}
.table-wrap:focus-visible { outline: 3px solid var(--accent); outline-offset: 2px; border-radius: 8px; }
table {
  width: 100%;
  border-collapse: separate;
  border-spacing: 0;
  font-size: 0.88rem;
}
thead {
  position: sticky;
  inset-block-start: 0;
  z-index: 1;
}
th, td {
  text-align: left;
  padding: 0.58rem 0.68rem;
  border-bottom: 1px solid var(--border-subtle);
  vertical-align: middle;
}
th {
  color: var(--muted);
  font-size: 0.76rem;
  text-transform: uppercase;
  letter-spacing: 0.03em;
  font-weight: 700;
  background: var(--surface-alt);
  border-bottom: 1px solid var(--border);
  white-space: nowrap;
}
th:first-child { border-top-left-radius: 8px; }
th:last-child { border-top-right-radius: 8px; }
tbody tr:hover td { background: var(--surface-alt); }
tr.row-selected td { background: var(--accent-soft); }
.num { font-variant-numeric: tabular-nums; white-space: nowrap; }
.actions-cell { display: flex; flex-wrap: wrap; gap: 0.45rem; align-items: center; }

@container (width < 680px) {
  .table-wrap { overflow-x: visible; }
  table, tbody, tr, td { display: block; width: 100%; }
  thead { display: none; }
  tbody tr {
    background: var(--surface-alt);
    border: 1px solid var(--border);
    border-radius: 10px;
    padding: 0.65rem 0.85rem;
    margin-block-end: 0.7rem;
  }
  tbody tr:last-child { margin-block-end: 0; }
  tbody tr:hover td { background: transparent; }
  tbody tr.row-selected {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  tbody tr.row-selected td { background: transparent; }
  tbody td {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.25rem 0.75rem;
    padding: 0.36rem 0;
    border-bottom: 1px solid var(--border-subtle);
    text-align: right;
  }
  tbody td:last-child { border-bottom: 0; padding-bottom: 0.1rem; }
  tbody td::before {
    content: attr(data-label);
    font-size: 0.76rem;
    font-weight: 600;
    color: var(--muted);
    text-align: left;
    flex: 0 0 auto;
    margin-inline-end: auto;
  }
  tbody td.actions-cell {
    display: flex;
    justify-content: flex-start;
    padding-top: 0.6rem;
    margin-top: 0.2rem;
    gap: 0.5rem;
    text-align: left;
  }
  tbody td.actions-cell::before { display: none; }
  tbody td.actions-cell .btn,
  tbody td.actions-cell .inline-form {
    flex: 1 1 auto;
  }
  tbody td.actions-cell .inline-form .btn {
    width: 100%;
  }
  .num { white-space: normal; }
}

.ban-meta {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(min(170px, 100%), 1fr));
  gap: 0.55rem 1rem;
  margin: 0.65rem 0 0;
}
.ban-meta dt { font-size: 0.78rem; font-weight: 600; opacity: 0.85; }
.ban-meta dd { margin: 0.1rem 0 0; font-weight: 500; word-break: break-word; }
.audit-json {
  display: inline-block;
  max-width: 100%;
  white-space: pre-wrap;
  word-break: break-word;
  font-size: 0.82em;
  text-align: left;
}
.crash-inspector {
  margin-bottom: 1rem;
  padding: 1rem;
  border: 1px solid var(--border);
  border-left: 3px solid var(--accent);
  border-radius: var(--radius);
  background: var(--surface-alt);
}
.crash-dump {
  margin: 0.45rem 0 0;
  padding: 0.75rem;
  max-height: 22rem;
  overflow: auto;
  border: 1px solid var(--border);
  border-radius: var(--radius);
  background: var(--surface);
  font-size: 0.8rem;
  line-height: 1.45;
  white-space: pre-wrap;
  word-break: break-word;
}
.crash-dump-hex {
  white-space: pre;
  word-break: normal;
}
tr.row-selected {
  background: color-mix(in srgb, var(--accent) 9%, transparent);
}
code, pre {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 0.86em;
}
pre {
  background: var(--surface-alt);
  border: 1px solid var(--border);
  border-radius: 8px;
  padding: 0.75rem 0.9rem;
  overflow-x: auto;
  margin: 0.5rem 0;
}
.tag-ok, .tag-skip, .tag-err, .tag-neutral {
  display: inline-flex;
  align-items: center;
  padding: 0.16rem 0.52rem;
  border-radius: 999px;
  font-weight: 600;
  font-size: 0.76rem;
  line-height: 1.3;
  white-space: nowrap;
}
.tag-ok { background: var(--ok-bg); color: var(--ok-ink); }
.tag-skip { background: var(--warn-bg); color: var(--warn-ink); }
.tag-err { background: var(--err-bg); color: var(--err-ink); }
.tag-neutral {
  background: var(--surface-alt);
  color: var(--ink);
  border: 1px solid var(--border);
}
.notice {
  padding: 0.8rem 0.95rem;
  border-radius: 10px;
  border: 1px solid var(--border);
  margin-bottom: 1rem;
  font-size: 0.9rem;
}
.notice-ok { background: var(--ok-bg); color: var(--ok-ink); border-color: var(--ok-ink); }
.notice-warn { background: var(--warn-bg); color: var(--warn-ink); border-color: var(--warn-ink); }
.notice-err { background: var(--err-bg); color: var(--err-ink); border-color: var(--err-ink); }

/* Mobile-first forms */
.form-grid {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 0.85rem;
}
.field { display: flex; flex-direction: column; gap: 0.3rem; min-width: 0; }
.field-wide { grid-column: 1 / -1; }
.field label { font-size: 0.88rem; font-weight: 600; }
.field-help { font-size: 0.8rem; color: var(--muted); }
.form-section-title {
  font-size: 0.82rem;
  font-weight: 700;
  text-transform: uppercase;
  letter-spacing: 0.04em;
  color: var(--muted);
  margin: 0 0 0.7rem;
}
.form-section-divider {
  margin: 1.15rem 0 0.9rem;
  padding-top: 1rem;
  border-top: 1px solid var(--border-subtle);
}
.pass-tweak-bar {
  display: flex;
  flex-wrap: wrap;
  align-items: flex-end;
  gap: 0.65rem;
}
.pass-tweak-bar .field {
  flex: 0 1 160px;
}
.tier-preset-row {
  display: flex;
  flex-wrap: wrap;
  gap: 0.4rem;
  margin-top: 0.65rem;
}
.pass-actions-divider {
  margin-top: 0.9rem;
  padding-top: 0.85rem;
  border-top: 1px solid var(--border-subtle);
}
.field input, .field select, .field textarea, .filter-bar input, .filter-bar select {
  min-height: 44px;
  width: 100%;
  padding: 0.5rem 0.7rem;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--bg);
  color: var(--ink);
  font: inherit;
  font-size: 0.94rem;
}
.field input:user-invalid, .field select:user-invalid, .field textarea:user-invalid {
  border-color: var(--danger);
}
.field textarea {
  min-height: 88px;
  resize: vertical;
  line-height: 1.45;
}
.filter-bar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.6rem;
  margin-bottom: 0.85rem;
}
.filter-bar input { flex: 1 1 220px; }
.filter-bar select { flex: 1 1 150px; }
.filter-count { font-size: 0.84rem; color: var(--muted); font-variant-numeric: tabular-nums; }
.status-bar {
  margin-top: 0.8rem;
  padding: 0.75rem 0.9rem;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--surface-alt);
  color: var(--ink);
  font-size: 0.88rem;
  word-break: break-word;
}
.guide-grid {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 0.75rem;
}
.guide-card {
  background: var(--surface-alt);
  border: 1px solid var(--border-subtle);
  border-radius: 10px;
  padding: 0.9rem;
}
.guide-card h3 { margin-top: 0; }
.guide-card p { margin: 0.4rem 0 0; font-size: 0.88rem; color: var(--muted); }
.empty-state {
  padding: 1.25rem;
  text-align: center;
  color: var(--muted);
  border: 1px dashed var(--border);
  border-radius: 10px;
  font-size: 0.9rem;
}
.hidden { display: none !important; }
footer {
  width: 100%;
  max-width: 1120px;
  margin: 0 auto;
  padding: 0.9rem 0.9rem 1.75rem;
  color: var(--muted);
  font-size: 0.82rem;
  border-top: 1px solid var(--border-subtle);
  word-break: break-word;
}

/* Tablet breakpoint (640px+) */
@media (min-width: 640px) {
  main { padding: 1.3rem 1.25rem 2.75rem; }
  footer { padding: 0.95rem 1.25rem 1.85rem; }
  .panel { padding: 1.15rem; margin-bottom: 1.15rem; }
  .settings-group { padding: 1.05rem; }
  .disclosure-body { padding: 1.05rem; }
  .stat-grid { grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 0.75rem; }
  .form-grid { grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 0.9rem; }
  .guide-grid { grid-template-columns: repeat(2, minmax(0, 1fr)); }
  .kv-list { grid-template-columns: repeat(2, minmax(0, 1fr)); }
}

/* Desktop breakpoint (960px+) */
@media (min-width: 960px) {
  main { padding: 1.5rem 1.75rem 3rem; }
  footer { padding: 0.95rem 1.75rem 1.85rem; }
  .stat-grid { grid-template-columns: repeat(4, minmax(0, 1fr)); }
  .audit-json { max-width: 400px; }
}

@media (max-width: 479px) {
  .user-pill { display: none; }
  .btn-row .btn { flex: 1 1 100%; }
}

@media (forced-colors: active) {
  .side-link[aria-current="page"] { outline: 2px solid Highlight; }
  .tab-btn[aria-selected="true"]::after { border-block-end-color: Highlight; }
}

@media (prefers-reduced-motion: reduce) {
  * { transition: none !important; animation: none !important; scroll-behavior: auto !important; }
}
"#;

const THEME_INIT_SCRIPT: &str = r#"<script>
(function () {
  var saved = localStorage.getItem('idolfestive_theme');
  if (saved === 'dark' || saved === 'light') {
    document.documentElement.setAttribute('data-theme', saved);
  } else if (window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches) {
    document.documentElement.setAttribute('data-theme', 'dark');
  }
  if (localStorage.getItem('idolfestive_sidebar') === 'collapsed') {
    document.documentElement.setAttribute('data-sidebar', 'collapsed');
  }
})();
</script>"#;

const THEME_TOGGLE_SCRIPT: &str = r#"<script>
(function () {
  // Theme switcher with system preference fallback.
  var themeBtns = document.querySelectorAll('[data-theme-toggle]');
  var mqTheme = window.matchMedia ? window.matchMedia('(prefers-color-scheme: dark)') : null;
  function syncThemeLabels() {
    var dark = document.documentElement.getAttribute('data-theme') === 'dark';
    for (var i = 0; i < themeBtns.length; i++) {
      var b = themeBtns[i];
      var lbl = b.querySelector('.theme-label');
      if (lbl) lbl.textContent = dark ? 'Light theme' : 'Dark theme';
      b.setAttribute('aria-pressed', dark ? 'true' : 'false');
      b.setAttribute('title', dark ? 'Switch to light theme' : 'Switch to dark theme');
    }
  }
  syncThemeLabels();
  for (var i = 0; i < themeBtns.length; i++) {
    themeBtns[i].addEventListener('click', function () {
      var next = document.documentElement.getAttribute('data-theme') === 'dark' ? 'light' : 'dark';
      document.documentElement.setAttribute('data-theme', next);
      localStorage.setItem('idolfestive_theme', next);
      syncThemeLabels();
    });
  }
  if (mqTheme && mqTheme.addEventListener) {
    mqTheme.addEventListener('change', function (e) {
      if (!localStorage.getItem('idolfestive_theme')) {
        document.documentElement.setAttribute('data-theme', e.matches ? 'dark' : 'light');
        syncThemeLabels();
      }
    });
  }

  // Desktop sidebar collapse toggle (persisted in localStorage).
  var collapseBtn = document.getElementById('sidebar-collapse-btn');
  function syncCollapseBtn() {
    if (!collapseBtn) return;
    var collapsed = document.documentElement.getAttribute('data-sidebar') === 'collapsed';
    collapseBtn.setAttribute('aria-expanded', collapsed ? 'false' : 'true');
    collapseBtn.setAttribute('aria-label', collapsed ? 'Expand sidebar' : 'Collapse sidebar');
    collapseBtn.setAttribute('title', collapsed ? 'Expand sidebar' : 'Collapse sidebar');
  }
  syncCollapseBtn();
  if (collapseBtn) {
    collapseBtn.addEventListener('click', function () {
      var collapsed = document.documentElement.getAttribute('data-sidebar') === 'collapsed';
      if (collapsed) {
        document.documentElement.removeAttribute('data-sidebar');
        localStorage.setItem('idolfestive_sidebar', 'expanded');
      } else {
        document.documentElement.setAttribute('data-sidebar', 'collapsed');
        localStorage.setItem('idolfestive_sidebar', 'collapsed');
      }
      syncCollapseBtn();
    });
  }

  // Sidebar / mobile swipeable drawer (modern-web-guidance/navigation-drawer).
  var drawer = document.getElementById('nav-drawer');
  var panel = drawer ? drawer.querySelector('.drawer-panel') : null;
  var scrim = drawer ? drawer.querySelector('.drawer-scrim') : null;
  var openBtn = document.getElementById('drawer-open-btn');
  var closeBtn = document.getElementById('drawer-close-btn');
  var mainCol = document.querySelector('.app-main-col');
  var mobileTopbar = document.querySelector('.mobile-topbar');
  var mqDesktop = window.matchMedia ? window.matchMedia('(min-width: 960px)') : null;
  var hasPopover = typeof HTMLElement !== 'undefined' && Object.hasOwn(HTMLElement.prototype, 'showPopover');
  var supportsScrollTimeline = window.CSS && CSS.supports && CSS.supports('animation-timeline', 'scroll()');
  var supportsScrollInitialTarget = window.CSS && CSS.supports && CSS.supports('scroll-initial-target', 'nearest');
  var reducedMotion = window.matchMedia && window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  var drawerOpen = false;
  var drawerObserver = null;

  function isDesktop() {
    return mqDesktop ? mqDesktop.matches : window.innerWidth >= 960;
  }

  function finishDrawerClose(restoreFocus) {
    if (!drawer) return;
    drawerOpen = false;
    if (drawerObserver) {
      drawerObserver.disconnect();
      drawerObserver = null;
    }
    if (hasPopover) {
      try { if (drawer.matches(':popover-open')) drawer.hidePopover(); } catch (_) {}
    }
    drawer.classList.remove('is-open');
    drawer.removeAttribute('aria-modal');
    drawer.style.removeProperty('--drawer-backdrop');
    if (mainCol) mainCol.inert = false;
    if (mobileTopbar) mobileTopbar.inert = false;
    if (openBtn) openBtn.setAttribute('aria-expanded', 'false');
    if (restoreFocus && openBtn) openBtn.focus();
  }

  function syncDrawerMode() {
    if (!drawer) return;
    if (isDesktop()) {
      finishDrawerClose(false);
      drawer.removeAttribute('role');
      drawer.removeAttribute('popover');
    } else {
      drawer.setAttribute('role', 'dialog');
      drawer.setAttribute('popover', 'manual');
    }
  }

  function openDrawer() {
    if (!drawer || !panel || isDesktop() || drawerOpen) return;
    drawerOpen = true;
    drawer.setAttribute('role', 'dialog');
    drawer.setAttribute('aria-modal', 'true');
    if (hasPopover) {
      try { drawer.showPopover(); } catch (_) { drawer.classList.add('is-open'); }
    } else {
      drawer.classList.add('is-open');
    }
    if (mainCol) mainCol.inert = true;
    if (mobileTopbar) mobileTopbar.inert = true;
    if (openBtn) openBtn.setAttribute('aria-expanded', 'true');

    // Start off-screen and animate open when scroll-initial-target is unsupported.
    if (!supportsScrollInitialTarget) {
      drawer.scrollTo({ left: panel.offsetWidth || 288, behavior: 'instant' });
      requestAnimationFrame(function () {
        requestAnimationFrame(function () {
          drawer.scrollTo({ left: 0, behavior: reducedMotion ? 'instant' : 'smooth' });
        });
      });
    } else {
      drawer.scrollTo({ left: 0, behavior: reducedMotion ? 'instant' : 'smooth' });
    }
    if (!supportsScrollTimeline) {
      drawer.style.setProperty('--drawer-backdrop', '0.48');
    }

    if (window.IntersectionObserver) {
      var sawVisible = false;
      drawerObserver = new IntersectionObserver(function (entries) {
        var entry = entries[0];
        if (!entry) return;
        if (entry.isIntersecting) {
          sawVisible = true;
        } else if (sawVisible && drawerOpen) {
          finishDrawerClose(true);
        }
      }, { root: drawer, threshold: 0 });
      drawerObserver.observe(panel);
    }

    if (closeBtn) closeBtn.focus({ preventScroll: true });
  }

  function closeDrawer(restoreFocus) {
    if (!drawer || !panel || !drawerOpen) return;
    var targetX = panel.offsetWidth || 288;
    if (reducedMotion || !window.IntersectionObserver) {
      drawer.scrollTo({ left: targetX, behavior: 'instant' });
      finishDrawerClose(restoreFocus);
    } else {
      drawer.scrollTo({ left: targetX, behavior: 'smooth' });
      setTimeout(function () {
        if (drawerOpen) finishDrawerClose(restoreFocus);
      }, 360);
    }
  }

  if (drawer) {
    syncDrawerMode();
    if (mqDesktop && mqDesktop.addEventListener) {
      mqDesktop.addEventListener('change', syncDrawerMode);
    }
    if (openBtn) openBtn.addEventListener('click', openDrawer);
    if (closeBtn) closeBtn.addEventListener('click', function () { closeDrawer(true); });
    if (scrim) scrim.addEventListener('click', function () { closeDrawer(true); });
    if (!supportsScrollTimeline && panel) {
      drawer.addEventListener('scroll', function () {
        if (!drawerOpen || isDesktop()) return;
        var w = panel.offsetWidth || 288;
        var ratio = Math.max(0, Math.min(1, 1 - drawer.scrollLeft / w));
        drawer.style.setProperty('--drawer-backdrop', (ratio * 0.48).toFixed(3));
      }, { passive: true });
    }
    document.addEventListener('keydown', function (ev) {
      if (ev.key === 'Escape' && drawerOpen && !isDesktop()) {
        ev.preventDefault();
        closeDrawer(true);
      }
    });
  }

  // Accessible single-row scrolling tabs (modern-web-guidance/tabs).
  var tabContainers = document.querySelectorAll('[data-tabs]');
  for (var tc = 0; tc < tabContainers.length; tc++) {
    (function (container) {
      var tabs = Array.prototype.slice.call(container.querySelectorAll('[role="tab"]'));
      var panels = Array.prototype.slice.call(container.querySelectorAll('[role="tabpanel"]'));
      if (!tabs.length) return;

      function activateTab(nextTab, moveFocus, updateUrl) {
        if (!nextTab) return;
        var targetId = nextTab.getAttribute('aria-controls');
        for (var k = 0; k < tabs.length; k++) {
          var t = tabs[k];
          var isSelected = t === nextTab;
          t.setAttribute('aria-selected', isSelected ? 'true' : 'false');
          t.setAttribute('tabindex', isSelected ? '0' : '-1');
          if (isSelected) t.setAttribute('focusgroupstart', '');
          else t.removeAttribute('focusgroupstart');
        }
        for (var p = 0; p < panels.length; p++) {
          var pnl = panels[p];
          if (pnl.id === targetId) {
            pnl.removeAttribute('hidden');
          } else {
            pnl.setAttribute('hidden', 'until-found');
          }
        }
        try {
          nextTab.scrollIntoView({ block: 'nearest', inline: 'nearest', container: 'nearest' });
        } catch (_) {
          nextTab.scrollIntoView({ block: 'nearest', inline: 'nearest' });
        }
        if (moveFocus) nextTab.focus({ preventScroll: true });
        if (updateUrl && window.history && window.history.replaceState) {
          var key = nextTab.getAttribute('data-tab-key');
          if (key) {
            try {
              var u = new URL(window.location.href);
              u.searchParams.set('tab', key);
              window.history.replaceState(null, '', u.pathname + u.search + u.hash);
            } catch (_) {}
          }
        }
      }

      for (var k = 0; k < tabs.length; k++) {
        tabs[k].addEventListener('click', function () {
          activateTab(this, false, true);
        });
        tabs[k].addEventListener('keydown', function (ev) {
          var idx = tabs.indexOf(this);
          var nextIdx = -1;
          if (ev.key === 'ArrowRight') nextIdx = (idx + 1) % tabs.length;
          else if (ev.key === 'ArrowLeft') nextIdx = (idx - 1 + tabs.length) % tabs.length;
          else if (ev.key === 'Home') nextIdx = 0;
          else if (ev.key === 'End') nextIdx = tabs.length - 1;
          if (nextIdx !== -1) {
            ev.preventDefault();
            activateTab(tabs[nextIdx], true, true);
          }
        });
      }

      // Sync browser Find-in-Page (hidden="until-found") matches to the owning tab.
      for (var p = 0; p < panels.length; p++) {
        panels[p].addEventListener('beforematch', function () {
          var owner = container.querySelector('[role="tab"][aria-controls="' + this.id + '"]');
          if (owner) activateTab(owner, false, false);
        });
      }

      // Activate matching tab if deep-linked via hash anchor inside a panel.
      function syncHash() {
        var hash = window.location.hash ? window.location.hash.slice(1) : '';
        if (!hash) return;
        var el = document.getElementById(hash);
        if (!el) return;
        var owningPanel = el.closest ? el.closest('[role="tabpanel"]') : null;
        if (owningPanel && container.contains(owningPanel)) {
          var owner = container.querySelector('[role="tab"][aria-controls="' + owningPanel.id + '"]');
          if (owner) activateTab(owner, false, false);
        }
      }
      syncHash();
      window.addEventListener('hashchange', syncHash);
    })(tabContainers[tc]);
  }

  // Responsive card-table labels: mirror each thead th into tbody td[data-label].
  var tables = document.querySelectorAll('.table-wrap table');
  for (var t = 0; t < tables.length; t++) {
    var ths = tables[t].querySelectorAll('thead th');
    var labels = [];
    for (var h = 0; h < ths.length; h++) labels.push(ths[h].textContent.trim());
    var rows = tables[t].querySelectorAll('tbody tr');
    for (var r = 0; r < rows.length; r++) {
      var tds = rows[r].querySelectorAll('td');
      for (var c = 0; c < tds.length && c < labels.length; c++) {
        if (!tds[c].hasAttribute('data-label')) {
          tds[c].setAttribute('data-label', labels[c]);
        }
      }
    }
  }
})();
</script>"#;

const ADMIN_CONFIG_SCRIPT: &str = r#"<script>
(function () {
  var cdnMode = document.getElementById('cdn_mode');
  var cdnCustomWrap = document.getElementById('cdn_custom_wrap');
  var cdnInput = document.getElementById('cdn_server');
  var capSelect = document.getElementById('cdn_partial_file_capability');
  var capHelp = document.getElementById('cdn-cap-help');

  var CAP_DESCRIPTIONS = {
    mapped_file: 'Recommended for Local Offline CDN: serves byte slices directly from your local .tar archive or folder (/static_map/).',
    nothing: 'Recommended for external HTTP(S) mirrors: proxies partial slices through this server (/static_virtual/).',
    has_range_api: 'Advanced: hands the phone /static_api?file=...&start=...&size=... URLs (only for custom range-API mirrors).',
    static_file: 'Advanced: assumes every pack is already split into its own standalone file at /static/<pack>.'
  };

  function syncCapHelp() {
    if (!capSelect || !capHelp) return;
    capHelp.textContent = CAP_DESCRIPTIONS[capSelect.value] || 'Controls how partial SIFAS asset bundles are fetched.';
  }

  function syncCdnMode(autoAdjustCap) {
    if (!cdnMode || !cdnCustomWrap || !cdnInput) return;
    var isCustom = cdnMode.value === 'custom';
    cdnCustomWrap.classList.toggle('hidden', !isCustom);
    cdnInput.required = isCustom;
    if (autoAdjustCap && capSelect) {
      if (cdnMode.value === 'local' || cdnMode.value === 'local_tls') {
        capSelect.value = 'mapped_file';
      } else if (cdnMode.value === 'custom') {
        capSelect.value = 'nothing';
      }
      syncCapHelp();
    }
  }
  if (cdnMode) {
    cdnMode.addEventListener('change', function () { syncCdnMode(true); });
    syncCdnMode(false);
  }
  if (capSelect) {
    capSelect.addEventListener('change', syncCapHelp);
    syncCapHelp();
  }

  var fbEnabled = document.getElementById('cdn_fallback_enabled');
  var fbMode = document.getElementById('cdn_fallback_mode');
  var fbModeWrap = document.getElementById('cdn_fallback_mode_wrap');
  var fbUrlWrap = document.getElementById('cdn_fallback_url_wrap');
  var fbUrlInput = document.getElementById('cdn_fallback_url');
  function syncFallback() {
    if (!fbEnabled || !fbMode || !fbModeWrap || !fbUrlWrap || !fbUrlInput) return;
    var enabled = fbEnabled.value === 'true';
    var isCustom = fbMode.value === 'custom';
    fbModeWrap.classList.toggle('hidden', !enabled);
    fbUrlWrap.classList.toggle('hidden', !(enabled && isCustom));
    fbUrlInput.required = enabled && isCustom;
  }
  if (fbEnabled && fbMode) {
    fbEnabled.addEventListener('change', syncFallback);
    fbMode.addEventListener('change', syncFallback);
    syncFallback();
  }
})();
</script>"#;

const USER_PRESENT_SCRIPT: &str = r#"<script>
(function () {
  var typeSelect = document.getElementById('content_type');
  var presetSelect = document.getElementById('present_preset');
  var presetFilter = document.getElementById('present_preset_filter');
  var presetCount = document.getElementById('present_preset_count');
  var idInput = document.getElementById('content_id');
  var idInputRow = document.getElementById('content-id-input-row');
  var idScalarNote = document.getElementById('content-id-scalar-note');
  var amtInput = document.getElementById('content_amount');
  var titleInput = document.getElementById('title');
  var hintBox = document.getElementById('content-type-hint');

  function updateHint(applyDefaults) {
    if (!typeSelect || !hintBox) return;
    var opt = typeSelect.options[typeSelect.selectedIndex];
    if (!opt) return;
    var rule = opt.getAttribute('data-rule') || '';
    var isScalar = opt.getAttribute('data-scalar') === 'true';
    hintBox.textContent = rule;
    if (idInputRow) idInputRow.classList.toggle('hidden', isScalar);
    if (idScalarNote) idScalarNote.classList.toggle('hidden', !isScalar);
    if (isScalar && idInput) {
      idInput.value = '0';
    }
    if (applyDefaults) {
      var defId = opt.getAttribute('data-default-id');
      var defAmt = opt.getAttribute('data-default-amount');
      if (idInput && defId !== null) idInput.value = isScalar ? '0' : defId;
      if (amtInput && defAmt !== null) amtInput.value = defAmt;
    }
  }

  if (typeSelect) {
    typeSelect.addEventListener('change', function () {
      if (presetSelect) presetSelect.value = '';
      updateHint(true);
    });
    updateHint(false);
  }

  if (presetSelect) {
    presetSelect.addEventListener('change', function () {
      var opt = presetSelect.options[presetSelect.selectedIndex];
      if (!opt || !opt.value) return;
      var ct = opt.getAttribute('data-type');
      var cid = opt.getAttribute('data-id');
      var amt = opt.getAttribute('data-amount');
      var title = opt.getAttribute('data-title');
      if (typeSelect && ct) typeSelect.value = ct;
      if (idInput && cid !== null) idInput.value = cid;
      if (amtInput && amt !== null) amtInput.value = amt;
      if (titleInput && title) titleInput.value = title;
      updateHint(false);
    });
  }

  if (presetFilter && presetSelect) {
    function applyPresetFilter() {
      var q = presetFilter.value.trim().toLowerCase();
      var total = 0;
      var visible = 0;
      var groups = presetSelect.getElementsByTagName('optgroup');
      for (var g = 0; g < groups.length; g++) {
        var group = groups[g];
        var opts = group.getElementsByTagName('option');
        var groupVisible = 0;
        for (var i = 0; i < opts.length; i++) {
          var opt = opts[i];
          total++;
          var hay = (opt.getAttribute('data-search') || opt.textContent || '').toLowerCase();
          var matched = q === '' || hay.indexOf(q) !== -1;
          opt.hidden = !matched;
          opt.disabled = !matched;
          if (matched) {
            visible++;
            groupVisible++;
          }
        }
        group.hidden = groupVisible === 0;
      }
      if (presetCount) {
        presetCount.textContent = q === ''
          ? (total + ' presets available')
          : (visible + ' of ' + total + ' presets match "' + presetFilter.value.trim() + '"');
      }
    }
    presetFilter.addEventListener('input', applyPresetFilter);
    applyPresetFilter();
  }

  var banKind = document.getElementById('ban_kind');
  var banTitle = document.getElementById('ban_title');
  if (banKind && banTitle) {
    banKind.addEventListener('change', function () {
      var cur = banTitle.value.trim();
      if (banKind.value === 'warning' && (cur === '' || cur === 'Account Suspended')) {
        banTitle.value = 'Administrator Notice';
      } else if (banKind.value === 'full' && (cur === '' || cur === 'Administrator Notice')) {
        banTitle.value = 'Account Suspended';
      }
    });
  }

  var subMonthsInput = document.getElementById('sub_months');
  var subTierPreview = document.getElementById('sub-tier-preview');
  function tierForMonths(m) {
    if (m >= 30) return 'Rainbow';
    if (m >= 24) return 'Star';
    if (m >= 18) return 'Diamond';
    if (m >= 12) return 'Platinum';
    if (m >= 6) return 'Gold';
    if (m >= 2) return 'Silver';
    return 'Bronze';
  }
  function updateSubPreview() {
    if (!subMonthsInput || !subTierPreview) return;
    var raw = subMonthsInput.value.trim();
    var parsed = parseInt(raw, 10);
    if (isNaN(parsed) || parsed < 0 || parsed > 120) {
      subTierPreview.textContent = 'Enter 0 to 120';
      subTierPreview.className = 'tag-warn';
    } else if (parsed === 0) {
      subTierPreview.textContent = 'Will revoke & reset';
      subTierPreview.className = 'tag-err';
    } else {
      subTierPreview.textContent = tierForMonths(parsed) + ' (' + parsed + 'm)';
      subTierPreview.className = 'tag-ok';
    }
  }
  if (subMonthsInput) {
    subMonthsInput.addEventListener('input', updateSubPreview);
    var presetBtns = document.querySelectorAll('[data-pass-months]');
    for (var p = 0; p < presetBtns.length; p++) {
      presetBtns[p].addEventListener('click', function () {
        var val = this.getAttribute('data-pass-months');
        if (val !== null) {
          subMonthsInput.value = val;
          updateSubPreview();
        }
      });
    }
    updateSubPreview();
  }
})();
</script>"#;

const CONFIRM_FORM_SCRIPT: &str = r#"<script>
(function () {
  var confirmForms = document.querySelectorAll('form[data-confirm]');
  for (var i = 0; i < confirmForms.length; i++) {
    confirmForms[i].addEventListener('submit', function (ev) {
      var msg = this.getAttribute('data-confirm');
      if (msg && !window.confirm(msg)) {
        ev.preventDefault();
      }
    });
  }
})();
</script>"#;

const HELP_FILTER_SCRIPT: &str = r#"<script>
(function () {
  function wireTableFilter(inputId, tbodyId, countId, emptyId, extraSelectId, noun) {
    var input = document.getElementById(inputId);
    var tbody = document.getElementById(tbodyId);
    var countEl = document.getElementById(countId);
    var emptyEl = document.getElementById(emptyId);
    var extraSelect = extraSelectId ? document.getElementById(extraSelectId) : null;
    if (!input || !tbody) return;
    var rows = Array.prototype.slice.call(tbody.querySelectorAll('tr'));
    var total = rows.length;

    function applyFilter() {
      var q = input.value.trim().toLowerCase();
      var rarity = extraSelect ? extraSelect.value : '';
      var shown = 0;
      for (var i = 0; i < total; i++) {
        var row = rows[i];
        var hay = row.getAttribute('data-search') || '';
        var rowRarity = row.getAttribute('data-rarity') || '';
        var ok = (!q || hay.indexOf(q) !== -1) && (!rarity || rowRarity === rarity);
        row.hidden = !ok;
        if (ok) shown++;
      }
      if (countEl) countEl.textContent = 'Showing ' + shown + ' of ' + total + ' ' + noun;
      if (emptyEl) emptyEl.classList.toggle('hidden', shown !== 0);
    }

    input.addEventListener('input', applyFilter);
    if (extraSelect) extraSelect.addEventListener('change', applyFilter);
    applyFilter();
  }

  wireTableFilter('ctype-filter', 'ctype-tbody', 'ctype-count', 'ctype-empty', null, 'active types');
  wireTableFilter('preset-filter', 'preset-tbody', 'preset-count', 'preset-empty', null, 'presets');
  wireTableFilter('card-filter', 'card-tbody', 'card-count', 'card-empty', 'card-rarity-filter', 'cards');
})();
</script>"#;

const TRAFFIC_FILTER_SCRIPT: &str = r#"<script>
(function () {
  var input = document.getElementById('traffic-filter');
  var statusSel = document.getElementById('traffic-status-filter');
  var tbody = document.getElementById('traffic-tbody');
  var countEl = document.getElementById('traffic-count');
  var emptyEl = document.getElementById('traffic-empty');
  if (!input || !tbody) return;
  var rows = Array.prototype.slice.call(tbody.querySelectorAll('tr'));
  var total = rows.length;
  function applyFilter() {
    var q = input.value.trim().toLowerCase();
    var statusBand = statusSel ? statusSel.value : '';
    var shown = 0;
    for (var i = 0; i < total; i++) {
      var row = rows[i];
      var hay = row.getAttribute('data-search') || '';
      var band = row.getAttribute('data-band') || '';
      var ok = (!q || hay.indexOf(q) !== -1) && (!statusBand || band === statusBand);
      row.hidden = !ok;
      if (ok) shown++;
    }
    if (countEl) countEl.textContent = 'Showing ' + shown + ' of ' + total + ' requests';
    if (emptyEl) emptyEl.classList.toggle('hidden', shown !== 0);
  }
  input.addEventListener('input', applyFilter);
  if (statusSel) statusSel.addEventListener('change', applyFilter);
  applyFilter();
})();
</script>"#;

#[derive(Clone, Copy, PartialEq, Eq)]
enum NavPage {
    Overview,
    Sources,
    Traffic,
    User,
    Notices,
    Events,
    Moderation,
    Apk,
    Settings,
    Help,
}

impl NavPage {
    fn label(self) -> &'static str {
        match self {
            NavPage::Overview => "Overview",
            NavPage::Sources => "Data Sources",
            NavPage::Traffic => "HTTP Traffic",
            NavPage::User => "Accounts",
            NavPage::Notices => "Notices",
            NavPage::Events => "Live Events",
            NavPage::Moderation => "Moderation",
            NavPage::Apk => "APK Patcher",
            NavPage::Settings => "Settings",
            NavPage::Help => "Help & Resources",
        }
    }
}

fn render_auth_header(active: NavPage, username: &str) -> String {
    let curr = |page: NavPage| -> &'static str {
        if active == page {
            " aria-current=\"page\""
        } else {
            ""
        }
    };
    format!(
        r#"<div class="app-drawer" id="nav-drawer" popover="manual" role="dialog" aria-label="Navigation">
  <aside class="drawer-panel">
    <div class="sidebar-head">
      <a class="sidebar-brand" href="/webui/admin/">
        <span class="brand-dot" aria-hidden="true"></span>
        <span class="sidebar-brand-text">
          <span class="sidebar-brand-title">IdolFestive</span>
          <span class="sidebar-brand-sub">Rust Web Admin</span>
        </span>
      </a>
      <button type="button" id="sidebar-collapse-btn" class="icon-btn sidebar-collapse-btn" aria-expanded="true" aria-label="Collapse sidebar" title="Collapse sidebar">
        <svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="3" width="18" height="18" rx="2"/><line x1="9" y1="3" x2="9" y2="21"/><polyline points="15 9 12 12 15 15"/></svg>
      </button>
      <button type="button" id="drawer-close-btn" class="icon-btn drawer-close-btn" aria-label="Close navigation">
        <svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><line x1="18" y1="6" x2="6" y2="18"/><line x1="6" y1="6" x2="18" y2="18"/></svg>
      </button>
    </div>

    <nav class="sidebar-nav" aria-label="Primary navigation">
      <div class="nav-group">
        <div class="nav-group-label">Runtime</div>
        <ul class="nav-list">
          <li><a class="side-link" href="/webui/admin/" title="Overview"{ov_curr}><svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="3" width="7" height="7" rx="1"/><rect x="14" y="3" width="7" height="7" rx="1"/><rect x="14" y="14" width="7" height="7" rx="1"/><rect x="3" y="14" width="7" height="7" rx="1"/></svg><span class="nav-label">Overview</span></a></li>
          <li><a class="side-link" href="/webui/sources/" title="Data Sources"{src_curr}><svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"/></svg><span class="nav-label">Data Sources</span></a></li>
          <li><a class="side-link" href="/webui/traffic/" title="HTTP Traffic"{trf_curr}><svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="10"/><line x1="2" y1="12" x2="22" y2="12"/><path d="M12 2a15.3 15.3 0 0 1 4 10 15.3 15.3 0 0 1-4 10 15.3 15.3 0 0 1-4-10 15.3 15.3 0 0 1 4-10z"/></svg><span class="nav-label">HTTP Traffic</span></a></li>
          <li><a class="side-link" href="/api/diagnostics" title="Diagnostics JSON"><svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="16 18 22 12 16 6"/><polyline points="8 6 2 12 8 18"/></svg><span class="nav-label">Diagnostics JSON</span></a></li>
        </ul>
      </div>

      <div class="nav-group">
        <div class="nav-group-label">Game &amp; Accounts</div>
        <ul class="nav-list">
          <li><a class="side-link" href="/webui/user/" title="Accounts"{usr_curr}><svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M17 21v-2a4 4 0 0 0-4-4H5a4 4 0 0 0-4 4v2"/><circle cx="9" cy="7" r="4"/><path d="M23 21v-2a4 4 0 0 0-3-3.87"/><path d="M16 3.13a4 4 0 0 1 0 7.75"/></svg><span class="nav-label">Accounts</span></a></li>
          <li><a class="side-link" href="/webui/notices/" title="Notices"{ntc_curr}><svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M18 8A6 6 0 0 0 6 8c0 7-3 9-3 9h18s-3-2-3-9"/><path d="M13.73 21a2 2 0 0 1-3.46 0"/></svg><span class="nav-label">Notices</span></a></li>
          <li><a class="side-link" href="/webui/events/" title="Live Events"{evt_curr}><svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="20 12 20 22 4 22 4 12"/><rect x="2" y="7" width="20" height="5"/><line x1="12" y1="22" x2="12" y2="7"/><path d="M12 7H7.5a2.5 2.5 0 0 1 0-5C11 2 12 7 12 7z"/><path d="M12 7h4.5a2.5 2.5 0 0 0 0-5C13 2 12 7 12 7z"/></svg><span class="nav-label">Live Events</span></a></li>
          <li><a class="side-link" href="/webui/moderation/" title="Moderation"{mod_curr}><svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"/></svg><span class="nav-label">Moderation</span></a></li>
        </ul>
      </div>

      <div class="nav-group">
        <div class="nav-group-label">System</div>
        <ul class="nav-list">
          <li><a class="side-link" href="/webui/apk/" title="APK Patcher"{apk_curr}><svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polygon points="13 2 3 14 12 14 11 22 21 10 12 10 13 2"/></svg><span class="nav-label">APK Patcher</span></a></li>
          <li><a class="side-link" href="/webui/settings/" title="Settings"{set_curr}><svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/></svg><span class="nav-label">Settings</span></a></li>
          <li><a class="side-link" href="/webui/help/" title="Help &amp; Resources"{hlp_curr}><svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M2 3h6a4 4 0 0 1 4 4v14a3 3 0 0 0-3-3H2z"/><path d="M22 3h-6a4 4 0 0 0-4 4v14a3 3 0 0 1 3-3h7z"/></svg><span class="nav-label">Help &amp; Resources</span></a></li>
        </ul>
      </div>
    </nav>

    <div class="sidebar-footer">
      <div class="sidebar-user-meta" title="Signed in as {username}">Signed in: <strong>{username}</strong></div>
      <button type="button" id="theme-toggle" data-theme-toggle class="side-action" title="Toggle theme">
        <svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z"/></svg>
        <span class="nav-label theme-label">Dark theme</span>
      </button>
      <form method="post" action="/webui/logout" class="inline-form">
        <button type="submit" class="side-action" title="Sign out">
          <svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4"/><polyline points="16 17 21 12 16 7"/><line x1="21" y1="12" x2="9" y2="12"/></svg>
          <span class="nav-label">Sign out</span>
        </button>
      </form>
    </div>
  </aside>
  <div class="drawer-scrim" aria-hidden="true"></div>
</div>
<header class="mobile-topbar">
  <div class="mobile-topbar-left">
    <button type="button" id="drawer-open-btn" class="btn btn-sm" aria-controls="nav-drawer" aria-expanded="false">
      <svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><line x1="4" y1="6" x2="20" y2="6"/><line x1="4" y1="12" x2="20" y2="12"/><line x1="4" y1="18" x2="20" y2="18"/></svg>
      <span>Menu</span>
    </button>
    <span class="brand-dot" aria-hidden="true"></span>
    <span class="mobile-page-title">{page_label}</span>
  </div>
  <button type="button" data-theme-toggle class="icon-btn" aria-label="Toggle theme" title="Toggle theme">
    <svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z"/></svg>
  </button>
</header>"#,
        username = escape_html(username),
        ov_curr = curr(NavPage::Overview),
        src_curr = curr(NavPage::Sources),
        trf_curr = curr(NavPage::Traffic),
        usr_curr = curr(NavPage::User),
        ntc_curr = curr(NavPage::Notices),
        evt_curr = curr(NavPage::Events),
        mod_curr = curr(NavPage::Moderation),
        apk_curr = curr(NavPage::Apk),
        set_curr = curr(NavPage::Settings),
        hlp_curr = curr(NavPage::Help),
        page_label = escape_html(active.label()),
    )
}

fn render_auth_page(
    active: NavPage,
    username: &str,
    title: &str,
    main_html: &str,
    footer_html: &str,
    extra_scripts: &str,
) -> String {
    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="color-scheme" content="light dark">
<title>{title} - IdolFestive</title>
<style>{css}</style>
{theme_init}
</head>
<body>
<div class="app-shell">
{sidebar_and_topbar}
<div class="app-main-col">
<main>
{main_html}
</main>
<footer>{footer_html}</footer>
</div>
</div>
{theme_toggle}
{extra_scripts}
</body>
</html>"#,
        title = title,
        css = SHARED_CSS,
        theme_init = THEME_INIT_SCRIPT,
        sidebar_and_topbar = render_auth_header(active, username),
        main_html = main_html,
        footer_html = footer_html,
        theme_toggle = THEME_TOGGLE_SCRIPT,
        extra_scripts = extra_scripts,
    )
}

fn render_public_header() -> &'static str {
    r#"<header class="site-header">
  <div class="header-inner">
    <div class="brand-group">
      <span class="brand"><span class="brand-dot" aria-hidden="true"></span>IdolFestive</span>
      <span class="user-pill">Argon2id Gate</span>
    </div>
    <nav class="site-nav" aria-label="Display options">
      <button type="button" id="theme-toggle" data-theme-toggle class="btn btn-sm"><span class="theme-label">Dark theme</span></button>
    </nav>
  </div>
</header>"#
}

fn render_setup_required_response(state: &AppState) -> Response {
    let config_path = escape_html(&state.paths.config_json.display().to_string());
    let html = format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="color-scheme" content="light dark">
<title>Web Admin Security Setup Required - IdolFestive</title>
<style>{css}</style>
{theme_init}
</head>
<body>
{header}
<main class="auth-main">
  <section class="panel" aria-labelledby="setup-heading">
    <span class="tag-err">HTTP 403 Locked</span>
    <h1 id="setup-heading" style="margin-top:0.5rem">Web Admin Security Setup Required</h1>
    <p class="lead">The Web Admin console and management API are locked until an Argon2id administrator password is configured locally.</p>

    <div class="notice notice-warn" role="alert">
      <strong>Security protocol:</strong> Initial credential setup and password resets cannot be performed over HTTP. Credentials must be set locally on the server host, where an Argon2id v0x13 PHC hash is written to <code>config.json</code>.
    </div>

    <h2>Option 1: Configure via CLI</h2>
    <p class="muted">Run the command below in your workspace directory. The running server reloads the new Argon2id hash from disk automatically without a restart.</p>
    <pre><code>idolfestive --set-webadmin-password
# Optional custom username:
idolfestive --set-webadmin-password --webadmin-user &lt;name&gt;</code></pre>

    <h2>Option 2: Configure via Desktop GUI</h2>
    <p class="muted">Open <code>idolfestive-gui</code> and go to <strong>Settings -&gt; Web Admin Security (Argon2id)</strong> to set a username and password.</p>

    <div class="btn-row">
      <a class="btn btn-primary" href="/webui/login">Check again / Sign in</a>
    </div>
  </section>
</main>
<footer>Config file: <code>{config_path}</code></footer>
{theme_toggle}
</body>
</html>"#,
        css = SHARED_CSS,
        theme_init = THEME_INIT_SCRIPT,
        header = render_public_header(),
        config_path = config_path,
        theme_toggle = THEME_TOGGLE_SCRIPT,
    );
    html_response_no_store(StatusCode::FORBIDDEN, html)
}

fn render_altcha_widget(enabled: bool) -> (&'static str, &'static str) {
    if !enabled {
        return ("", "");
    }
    let widget_html = r#"<div class="altcha-box" id="altcha-box" data-state="idle">
        <button type="button" class="altcha-trigger" id="altcha-btn" aria-pressed="false" aria-describedby="altcha-meta">
          <span class="altcha-check" id="altcha-icon" aria-hidden="true"></span>
          <span class="altcha-label" id="altcha-status" role="status" aria-live="polite">I'm not a robot</span>
        </button>
        <div class="altcha-meta" id="altcha-meta">
          <span>ALTCHA</span>
          <span class="muted">Self-hosted SHA-256 PoW</span>
        </div>
        <input type="hidden" name="altcha" id="altcha-payload" value="">
      </div>"#;
    let widget_script = r#"<style>
.altcha-box {
  margin-top: 0.9rem;
  padding: 0.72rem 0.85rem;
  border: 1px solid var(--border);
  border-radius: 10px;
  background: var(--surface-alt);
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 0.75rem;
  flex-wrap: wrap;
}
.altcha-box[data-state="verified"] { border-color: var(--ok); }
.altcha-box[data-state="error"] { border-color: var(--err); }
.altcha-trigger {
  display: inline-flex;
  align-items: center;
  gap: 0.6rem;
  background: transparent;
  border: 0;
  padding: 0.25rem 0;
  color: var(--ink);
  font: inherit;
  font-weight: 600;
  cursor: pointer;
  min-height: 36px;
}
.altcha-check {
  width: 20px;
  height: 20px;
  border-radius: 5px;
  border: 2px solid var(--border);
  background: var(--surface);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
  transition: border-color 140ms ease, background-color 140ms ease;
}
.altcha-box[data-state="verifying"] .altcha-check {
  border-color: var(--accent);
  border-top-color: transparent;
  border-radius: 999px;
  animation: altcha-spin 0.7s linear infinite;
}
.altcha-box[data-state="verified"] .altcha-check {
  border-color: var(--ok);
  background: var(--ok);
  color: #fff;
}
.altcha-box[data-state="verified"] .altcha-check::after {
  content: "";
  width: 5px;
  height: 9px;
  border: solid #fff;
  border-width: 0 2px 2px 0;
  transform: rotate(45deg) translate(-1px, -1px);
}
.altcha-box[data-state="error"] .altcha-check {
  border-color: var(--err);
}
.altcha-meta {
  display: flex;
  flex-direction: column;
  align-items: flex-end;
  font-size: 0.72rem;
  line-height: 1.25;
  color: var(--muted);
}
.altcha-meta span:first-child { font-weight: 700; letter-spacing: 0.04em; color: var(--ink); }
@keyframes altcha-spin { to { transform: rotate(360deg); } }
</style>
<script>
(function() {
  const box = document.getElementById('altcha-box');
  const btn = document.getElementById('altcha-btn');
  const statusEl = document.getElementById('altcha-status');
  const input = document.getElementById('altcha-payload');
  const form = box ? box.closest('form') : null;
  if (!box || !btn || !statusEl || !input || !form) return;

  // Compact RFC-6234 SHA-256 fallback for plain-HTTP LAN access where crypto.subtle is unavailable.
  const K = new Uint32Array([
    0x428a2f98,0x71374491,0xb5c0fbcf,0xe9b5dba5,0x3956c25b,0x59f111f1,0x923f82a4,0xab1c5ed5,
    0xd807aa98,0x12835b01,0x243185be,0x550c7dc3,0x72be5d74,0x80deb1fe,0x9bdc06a7,0xc19bf174,
    0xe49b69c1,0xefbe4786,0x0fc19dc6,0x240ca1cc,0x2de92c6f,0x4a7484aa,0x5cb0a9dc,0x76f988da,
    0x983e5152,0xa831c66d,0xb00327c8,0xbf597fc7,0xc6e00bf3,0xd5a79147,0x06ca6351,0x14292967,
    0x27b70a85,0x2e1b2138,0x4d2c6dfc,0x53380d13,0x650a7354,0x766a0abb,0x81c2c92e,0x92722c85,
    0xa2bfe8a1,0xa81a664b,0xc24b8b70,0xc76c51a3,0xd192e819,0xd6990624,0xf40e3585,0x106aa070,
    0x19a4c116,0x1e376c08,0x2748774c,0x34b0bcb5,0x391c0cb3,0x4ed8aa4a,0x5b9cca4f,0x682e6ff3,
    0x748f82ee,0x78a5636f,0x84c87814,0x8cc70208,0x90befffa,0xa4506ceb,0xbef9a3f7,0xc67178f2
  ]);
  const enc = new TextEncoder();
  const hexTbl = Array.from({ length: 256 }, (_, i) => i.toString(16).padStart(2, '0'));
  function sha256JsHex(str) {
    const bytes = enc.encode(str);
    const bitLen = bytes.length * 8;
    const paddedLen = ((bytes.length + 9 + 63) & ~63);
    const buf = new Uint8Array(paddedLen);
    buf.set(bytes);
    buf[bytes.length] = 0x80;
    const dv = new DataView(buf.buffer);
    dv.setUint32(paddedLen - 8, Math.floor(bitLen / 0x100000000), false);
    dv.setUint32(paddedLen - 4, bitLen >>> 0, false);
    let h0=0x6a09e667,h1=0xbb67ae85,h2=0x3c6ef372,h3=0xa54ff53a,h4=0x510e527f,h5=0x9b05688c,h6=0x1f83d9ab,h7=0x5be0cd19;
    const w = new Uint32Array(64);
    for (let off = 0; off < paddedLen; off += 64) {
      for (let i = 0; i < 16; i++) w[i] = dv.getUint32(off + i * 4, false);
      for (let i = 16; i < 64; i++) {
        const s0 = ((w[i-15]>>>7)|(w[i-15]<<25)) ^ ((w[i-15]>>>18)|(w[i-15]<<14)) ^ (w[i-15]>>>3);
        const s1 = ((w[i-2]>>>17)|(w[i-2]<<15)) ^ ((w[i-2]>>>19)|(w[i-2]<<13)) ^ (w[i-2]>>>10);
        w[i] = (w[i-16] + s0 + w[i-7] + s1) >>> 0;
      }
      let a=h0,b=h1,c=h2,d=h3,e=h4,f=h5,g=h6,h=h7;
      for (let i = 0; i < 64; i++) {
        const S1 = ((e>>>6)|(e<<26)) ^ ((e>>>11)|(e<<21)) ^ ((e>>>25)|(e<<7));
        const ch = (e & f) ^ ((~e) & g);
        const t1 = (h + S1 + ch + K[i] + w[i]) >>> 0;
        const S0 = ((a>>>2)|(a<<30)) ^ ((a>>>13)|(a<<19)) ^ ((a>>>22)|(a<<10));
        const maj = (a & b) ^ (a & c) ^ (b & c);
        const t2 = (S0 + maj) >>> 0;
        h=g; g=f; f=e; e=(d+t1)>>>0; d=c; c=b; b=a; a=(t1+t2)>>>0;
      }
      h0=(h0+a)>>>0; h1=(h1+b)>>>0; h2=(h2+c)>>>0; h3=(h3+d)>>>0;
      h4=(h4+e)>>>0; h5=(h5+f)>>>0; h6=(h6+g)>>>0; h7=(h7+h)>>>0;
    }
    const out = new Uint8Array(32);
    const odv = new DataView(out.buffer);
    odv.setUint32(0,h0,false); odv.setUint32(4,h1,false); odv.setUint32(8,h2,false); odv.setUint32(12,h3,false);
    odv.setUint32(16,h4,false); odv.setUint32(20,h5,false); odv.setUint32(24,h6,false); odv.setUint32(28,h7,false);
    let hex = '';
    for (let i = 0; i < 32; i++) hex += hexTbl[out[i]];
    return hex;
  }

  async function sha256Hex(str) {
    if (window.crypto && window.crypto.subtle) {
      const digest = await window.crypto.subtle.digest('SHA-256', enc.encode(str));
      const bytes = new Uint8Array(digest);
      let hex = '';
      for (let i = 0; i < bytes.length; i++) hex += hexTbl[bytes[i]];
      return hex;
    }
    return sha256JsHex(str);
  }

  let solving = false;
  async function solveAltcha() {
    if (solving) return false;
    solving = true;
    input.value = '';
    box.dataset.state = 'verifying';
    btn.setAttribute('aria-pressed', 'false');
    statusEl.textContent = 'Verifying...';
    const t0 = performance.now();
    try {
      const res = await fetch('/webui/altcha/challenge', { cache: 'no-store' });
      if (!res.ok) throw new Error('HTTP ' + res.status);
      const ch = await res.json();
      const maxNum = Number(ch.maxnumber || 50000);
      const target = String(ch.challenge || '').toLowerCase();
      const salt = String(ch.salt || '');
      let found = -1;
      for (let n = 0; n <= maxNum; n++) {
        const h = await sha256Hex(salt + n);
        if (h === target) { found = n; break; }
        if ((n & 1023) === 1023) await new Promise(r => setTimeout(r, 0));
      }
      if (found < 0) throw new Error('No solution found');
      const took = Math.max(1, Math.round(performance.now() - t0));
      const payload = {
        algorithm: ch.algorithm || 'SHA-256',
        challenge: target,
        number: found,
        salt: salt,
        signature: ch.signature,
        took: took
      };
      input.value = btoa(JSON.stringify(payload));
      box.dataset.state = 'verified';
      btn.setAttribute('aria-pressed', 'true');
      statusEl.textContent = 'Verified (' + took + ' ms)';
      solving = false;
      return true;
    } catch (err) {
      box.dataset.state = 'error';
      btn.setAttribute('aria-pressed', 'false');
      statusEl.textContent = 'Verification failed. Click to retry.';
      solving = false;
      return false;
    }
  }

  btn.addEventListener('click', () => {
    if (box.dataset.state !== 'verified') solveAltcha();
  });
  form.addEventListener('submit', async (ev) => {
    if (input.value) return;
    ev.preventDefault();
    const ok = await solveAltcha();
    if (ok) form.submit();
  });
})();
</script>"#;
    (widget_html, widget_script)
}

fn render_login_page(
    state: &AppState,
    prefill_username: &str,
    error_message: Option<&str>,
) -> String {
    let altcha_enabled = state.config.read().web_admin_altcha_enabled;
    let (altcha_widget, altcha_script) = render_altcha_widget(altcha_enabled);
    let error_block = match error_message {
        Some(msg) => format!(
            "<div class=\"notice notice-err\" role=\"alert\">{}</div>",
            escape_html(msg)
        ),
        None => String::new(),
    };
    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="color-scheme" content="light dark">
<title>Sign In - IdolFestive Web Admin</title>
<style>{css}</style>
{theme_init}
</head>
<body>
{header}
<main class="auth-main">
  <section class="panel" aria-labelledby="login-heading">
    <h1 id="login-heading">Sign in to IdolFestive</h1>
    <p class="lead">Enter your Web Admin credentials verified against the local Argon2id hash.</p>
    {error_block}
    <form method="post" action="/webui/login">
      <div class="form-grid">
        <div class="field field-wide">
          <label for="username">Username</label>
          <input id="username" name="username" type="text" value="{prefill_username}" autocomplete="username" placeholder="admin" required>
        </div>
        <div class="field field-wide">
          <label for="password">Password</label>
          <input id="password" name="password" type="password" autocomplete="current-password" required>
        </div>
      </div>
      {altcha_widget}
      <div class="btn-row">
        <button type="submit" class="btn btn-primary">Sign in</button>
      </div>
    </form>
  </section>

  <section class="panel" aria-labelledby="reset-heading">
    <h2 id="reset-heading">Forgot your password?</h2>
    <p class="muted">Password resets are intentionally disabled over HTTP. Reset credentials locally on the server host; existing browser sessions are invalidated automatically:</p>
    <pre><code>idolfestive --reset-webadmin-password</code></pre>
    <p class="muted" style="margin-bottom:0">Or use the Desktop GUI: <strong>Settings -&gt; Web Admin Security</strong>.</p>
  </section>
</main>
<footer>Workspace: <code>{workspace}</code></footer>
{altcha_script}
{theme_toggle}
</body>
</html>"#,
        css = SHARED_CSS,
        theme_init = THEME_INIT_SCRIPT,
        header = render_public_header(),
        error_block = error_block,
        prefill_username = escape_html(prefill_username),
        altcha_widget = altcha_widget,
        altcha_script = altcha_script,
        workspace = escape_html(&state.paths.workspace_root.display().to_string()),
        theme_toggle = THEME_TOGGLE_SCRIPT,
    )
}

async fn altcha_challenge_endpoint(State(state): State<Arc<AppState>>) -> Response {
    let cfg = state.config.read().clone();
    if !cfg.web_admin_altcha_enabled {
        return (
            StatusCode::NOT_FOUND,
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({ "error": "ALTCHA protection is disabled" })),
        )
            .into_response();
    }
    let challenge = state
        .web_auth
        .create_altcha_challenge(cfg.web_admin_altcha_max_number);
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        Json(challenge),
    )
        .into_response()
}

async fn login_page(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    state.sync_web_admin_from_disk();
    let cfg = state.config.read().clone();
    if !cfg.is_web_admin_configured() {
        return render_setup_required_response(&state);
    }
    if let Some(token) = extract_session_cookie(&headers)
        && state
            .web_auth
            .validate_session(&token, &cfg.admin_password)
            .is_some()
    {
        return Redirect::to("/webui/admin/").into_response();
    }
    html_response_no_store(StatusCode::OK, render_login_page(&state, "", None))
}

#[derive(Debug, Deserialize)]
struct LoginForm {
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    altcha: String,
}

async fn login_submit(
    guard: LoginGuard,
    State(state): State<Arc<AppState>>,
    Form(form): Form<LoginForm>,
) -> Response {
    if let Some(retry_secs) = state.web_auth.check_rate_limit(&guard.client_ip) {
        let msg = format!(
            "Too many failed sign-in attempts from this address. Try again in {} seconds.",
            retry_secs
        );
        let mut resp = html_response_no_store(
            StatusCode::TOO_MANY_REQUESTS,
            render_login_page(&state, form.username.trim(), Some(&msg)),
        );
        if let Ok(hv) = HeaderValue::from_str(&retry_secs.to_string()) {
            resp.headers_mut().insert(header::RETRY_AFTER, hv);
        }
        return resp;
    }

    let cfg = state.config.read().clone();
    if !cfg.is_web_admin_configured() {
        return render_setup_required_response(&state);
    }

    // Verify self-hosted ALTCHA Proof-of-Work BEFORE Argon2id password hashing so automated bots
    // cannot burn server CPU or stuff credentials without paying the client-side PoW cost.
    if cfg.web_admin_altcha_enabled
        && let Err(altcha_err) = state.web_auth.verify_altcha_payload(&form.altcha)
    {
        return html_response_no_store(
            StatusCode::BAD_REQUEST,
            render_login_page(&state, form.username.trim(), Some(&altcha_err.to_string())),
        );
    }

    let cfg_verify = cfg.clone();
    let username_input = form.username.clone();
    let password_input = form.password.clone();
    let valid = tokio::task::spawn_blocking(move || {
        cfg_verify.verify_web_admin_credentials(&username_input, &password_input)
    })
    .await
    .unwrap_or(false);

    if !valid {
        let lockout = state.web_auth.record_failure(&guard.client_ip);
        let msg = match lockout {
            Some(secs) => format!(
                "Invalid username or password. Too many failures: sign-in is locked for {} seconds.",
                secs
            ),
            None => "Invalid username or password.".to_string(),
        };
        return html_response_no_store(
            StatusCode::UNAUTHORIZED,
            render_login_page(&state, form.username.trim(), Some(&msg)),
        );
    }

    state.web_auth.clear_failures(&guard.client_ip);
    let token = state.web_auth.create_session(
        cfg.effective_admin_username().to_string(),
        cfg.admin_password.clone(),
    );
    let cookie = build_session_cookie_header(&token);

    let mut resp = Redirect::to("/webui/admin/").into_response();
    if let Ok(hv) = HeaderValue::from_str(&cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, hv);
    }
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

async fn logout_submit(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    state.sync_web_admin_from_disk();
    if let Some(token) = extract_session_cookie(&headers) {
        state.web_auth.revoke_session(&token);
    }
    let clear_cookie = build_clear_cookie_header();
    let configured = state.config.read().is_web_admin_configured();
    let mut resp = if configured {
        Redirect::to("/webui/login").into_response()
    } else {
        render_setup_required_response(&state)
    };
    if let Ok(hv) = HeaderValue::from_str(&clear_cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, hv);
    }
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

fn render_error_page(
    active: NavPage,
    username: &str,
    status: StatusCode,
    title: &str,
    message: &str,
    back_href: &str,
    back_label: &str,
) -> Response {
    let body = format!(
        r#"<section class="panel" style="max-width:600px" aria-labelledby="err-heading">
  <span class="tag-err">HTTP {code}</span>
  <h1 id="err-heading" style="margin-top:0.5rem">{title}</h1>
  <div class="notice notice-err" role="alert">{message}</div>
  <div class="btn-row">
    <a class="btn btn-primary" href="{back_href}">{back_label}</a>
  </div>
</section>"#,
        code = status.as_u16(),
        title = escape_html(title),
        message = escape_html(message),
        back_href = escape_html(back_href),
        back_label = escape_html(back_label),
    );
    let html = render_auth_page(
        active,
        username,
        &escape_html(title),
        &body,
        "IdolFestive Web Admin",
        "",
    );
    html_response_no_store(status, html)
}

#[derive(Debug, Default, Deserialize)]
struct AdminDashboardQuery {
    #[serde(default)]
    saved: Option<String>,
}

async fn admin_dashboard(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Query(query): Query<AdminDashboardQuery>,
) -> Response {
    let mem = MemorySnapshot::current();
    let cfg = state.config.read().clone();
    let default_locale = state.locales.get(None);
    let user_count = state.userdata.user_count().unwrap_or(0);
    let active_bans = state.userdata.active_ban_count().unwrap_or(0);
    let crash_reports = state.userdata.crash_report_count().unwrap_or(0);
    let active_bans_display = if active_bans > 0 {
        format!(
            "<a href=\"/webui/moderation/\" class=\"stat-link\">{} <span class=\"tag-err\">Active</span></a>",
            format_commas(active_bans as i32)
        )
    } else {
        format!(
            "<a href=\"/webui/moderation/\" class=\"stat-link\">{}</a>",
            format_commas(active_bans as i32)
        )
    };
    let crash_reports_count_fmt = format_commas(crash_reports.clamp(0, i32::MAX as i64) as i32);
    let crash_reports_display = if crash_reports > 0 {
        format!(
            "<a href=\"/webui/moderation/?tab=crashes\" class=\"stat-link\">{} <span class=\"tag-skip\">Inspect</span></a>",
            crash_reports_count_fmt
        )
    } else if cfg.is_crash_collection_enabled() {
        format!(
            "<a href=\"/webui/moderation/?tab=crashes\" class=\"stat-link\">{} <span class=\"tag-ok\">Collect</span></a>",
            crash_reports_count_fmt
        )
    } else {
        format!(
            "<a href=\"/webui/moderation/?tab=crashes\" class=\"stat-link\">{} <span class=\"tag-neutral\">Sink</span></a>",
            crash_reports_count_fmt
        )
    };
    let offline = state.local_cdn.evaluate_offline_readiness(
        &state.paths,
        &cfg,
        Some(&state.asset_index),
        false,
    );

    let rss_display = mem
        .map(|m| format!("{:.2} MiB (peak {:.2} MiB)", m.rss_mib(), m.hwm_mib()))
        .unwrap_or_else(|| "Unavailable on this OS".into());

    let saved_banner = if query.saved.as_deref() == Some("1") {
        "<div class=\"notice notice-ok\" role=\"status\">Runtime configuration saved to <code>config.json</code> and applied immediately.</div>"
    } else {
        ""
    };

    let offline_badge = if offline.fully_independent {
        "<span class=\"tag-ok\">OFFLINE INDEPENDENT</span>"
    } else {
        "<span class=\"tag-skip\">EXTERNAL / ACTION NEEDED</span>"
    };

    let metapack_summary = match (offline.matched_metapacks, offline.total_metapacks) {
        (Some(matched), Some(total)) => {
            format!(
                "{} / {}",
                format_commas(matched as i32),
                format_commas(total as i32)
            )
        }
        _ => "Not evaluated".to_string(),
    };

    let failsafe_summary = if cfg.cdn_fallback_enabled {
        match cfg.resolved_fallback_cdn_url() {
            Some(url) => format!(
                "<span class=\"tag-skip\">Enabled</span> <code>{}</code>",
                escape_html(&url)
            ),
            None => "<span class=\"tag-err\">Enabled (invalid URL)</span>".to_string(),
        }
    } else {
        "<span class=\"tag-ok\">Disabled (strict 404 local-only)</span>".to_string()
    };

    let mut offline_rows = String::new();
    for item in &offline.checks {
        let badge = if item.passed {
            "<span class=\"tag-ok\">PASS</span>"
        } else {
            "<span class=\"tag-skip\">CHECK</span>"
        };
        offline_rows.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td>{}</td></tr>",
            badge,
            escape_html(&item.label),
            escape_html(&item.detail),
        ));
    }

    let blockers_html = if offline.blocking_reasons.is_empty() {
        String::new()
    } else {
        let mut items = String::new();
        for reason in &offline.blocking_reasons {
            items.push_str(&format!("<li>{}</li>", escape_html(reason)));
        }
        format!(
            "<div class=\"notice notice-warn\" style=\"margin-top:0.85rem\"><strong>Offline blockers:</strong><ul style=\"margin:0.4rem 0 0 1.2rem\">{}</ul></div>",
            items
        )
    };

    let mut phase_rows = String::new();
    for p in &state.startup_phases {
        let rss_str = p
            .rss_after_kib
            .map(|k| format!("{:.2} MiB", k as f64 / 1024.0))
            .unwrap_or_else(|| "n/a".into());
        phase_rows.push_str(&format!(
            "<tr><td><code>{}</code></td><td class=\"num\">{:.2} ms</td><td class=\"num\">{}</td><td>{}</td></tr>",
            escape_html(&p.name),
            p.elapsed_ms,
            rss_str,
            escape_html(&p.detail)
        ));
    }

    let main_html = format!(
        r#"  <div class="page-head">
    <div class="page-head-text">
      <h1>Overview</h1>
      <p class="lead">Live process metrics, offline asset readiness, and boot performance.</p>
    </div>
    <div class="actions-cell">
      <a class="btn btn-sm" href="/webui/settings/">Settings</a>
      <a class="btn btn-sm" href="/webui/sources/">Data Sources</a>
    </div>
  </div>
  {saved_banner}

  <section class="panel" aria-labelledby="metrics-heading">
    <h2 id="metrics-heading">Live Process &amp; Data Snapshot</h2>
    <div class="stat-grid">
      <div class="stat"><div class="stat-label">Data Source Mode</div><div class="stat-value">{effective_mode}</div></div>
      <div class="stat"><div class="stat-label">Execution Mode</div><div class="stat-value">{run_mode}</div></div>
      <div class="stat"><div class="stat-label">Active Region Layer</div><div class="stat-value">{active_region_mode}</div></div>
      <div class="stat"><div class="stat-label">Process Memory (VmRSS)</div><div class="stat-value">{rss}</div></div>
      <div class="stat"><div class="stat-label">Server Uptime</div><div class="stat-value">{uptime}</div></div>
      <div class="stat"><div class="stat-label">Masterdata Cards</div><div class="stat-value">{cards}</div></div>
      <div class="stat"><div class="stat-label">Live Difficulties</div><div class="stat-value">{diffs}</div></div>
      <div class="stat"><div class="stat-label">Indexed Asset Packs</div><div class="stat-value">{packs}</div></div>
      <div class="stat"><div class="stat-label">Registered Accounts</div><div class="stat-value"><a href="/webui/user/" class="stat-link">{users}</a></div></div>
      <div class="stat"><div class="stat-label">Active Bans</div><div class="stat-value">{active_bans_display}</div></div>
      <div class="stat"><div class="stat-label">Local Crash Reports</div><div class="stat-value">{crash_reports_display}</div></div>
    </div>
  </section>

  <section class="panel" aria-labelledby="offline-heading">
    <div class="panel-head">
      <h2 id="offline-heading">Offline Independence Status</h2>
      <div class="actions-cell">
        {offline_badge}
        <a class="btn btn-sm" href="/webui/settings/">Configure CDN</a>
      </div>
    </div>
    <div class="stat-grid" style="margin-bottom:0.85rem">
      <div class="stat"><div class="stat-label">Local Indexed Assets</div><div class="stat-value">{indexed_assets}</div></div>
      <div class="stat"><div class="stat-label">Local .tar Archives</div><div class="stat-value">{tar_count}</div></div>
      <div class="stat"><div class="stat-label">Unpacked Asset Dirs</div><div class="stat-value">{dir_count}</div></div>
      <div class="stat"><div class="stat-label">Matched Metapacks</div><div class="stat-value">{metapack_summary}</div></div>
    </div>
    <p class="muted" style="margin:0">Primary CDN: <code>{cdn_server_display}</code> | Missing-Asset Failsafe: {failsafe_summary}</p>
    {blockers_html}
    <details class="disclosure disclosure-nested">
      <summary>
        <span class="summary-title">Detailed Offline Checks</span>
        <span class="summary-meta">Expand checklist</span>
      </summary>
      <div class="disclosure-body">
        <div class="table-wrap" tabindex="0" role="region" aria-label="Offline independence checks">
          <table>
            <thead><tr><th>Status</th><th>Check</th><th>Details</th></tr></thead>
            <tbody>{offline_rows}</tbody>
          </table>
        </div>
      </div>
    </details>
  </section>

  <details class="disclosure" open>
    <summary id="phases-heading">
      <span class="summary-title">Startup Performance Breakdown</span>
      <span class="summary-meta">Boot phase timings</span>
    </summary>
    <div class="disclosure-body">
      <div class="table-wrap" tabindex="0" role="region" aria-labelledby="phases-heading">
        <table>
          <thead><tr><th>Phase</th><th>Elapsed</th><th>RSS After</th><th>Details</th></tr></thead>
          <tbody>{phase_rows}</tbody>
        </table>
      </div>
    </div>
  </details>"#,
        saved_banner = saved_banner,
        effective_mode = escape_html(&state.paths.effective_mode),
        run_mode = escape_html(&state.run_mode),
        active_region_mode = escape_html(&state.region_init_mode.to_string()),
        rss = escape_html(&rss_display),
        uptime = escape_html(&format_uptime(state.started_at.elapsed().as_secs())),
        cards = format_commas(default_locale.masterdata.cards.len() as i32),
        diffs = format_commas(default_locale.masterdata.live_difficulties.len() as i32),
        packs = format_commas(state.asset_index.packs.len() as i32),
        users = format_commas(user_count as i32),
        active_bans_display = active_bans_display,
        crash_reports_display = crash_reports_display,
        offline_badge = offline_badge,
        indexed_assets = format_commas(offline.indexed_assets as i32),
        tar_count = offline.tar_archive_count,
        dir_count = offline.unpacked_root_count,
        metapack_summary = escape_html(&metapack_summary),
        cdn_server_display = escape_html(&cfg.cdn_server),
        failsafe_summary = failsafe_summary,
        offline_rows = offline_rows,
        blockers_html = blockers_html,
        phase_rows = phase_rows,
    );
    let footer = format!(
        "Workspace: <code>{}</code> | Mode: <code>{}</code> | Region: <code>{}</code>",
        escape_html(&state.paths.workspace_root.display().to_string()),
        escape_html(&state.paths.effective_mode),
        escape_html(&state.region_init_mode.to_string()),
    );
    let html = render_auth_page(
        NavPage::Overview,
        &auth.username,
        "Overview",
        &main_html,
        &footer,
        "",
    );
    html_response_no_store(StatusCode::OK, html)
}

async fn data_sources_page(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
) -> Response {
    let mut locales: Vec<String> = state.locales.locales.keys().cloned().collect();
    locales.sort();
    let locales_label = if locales.is_empty() {
        "none".to_string()
    } else {
        locales.join(", ")
    };

    let mut decision_rows = String::new();
    for d in &state.paths.decisions {
        let badge = if d.accepted {
            "<span class=\"tag-ok\">ACCEPT</span>"
        } else {
            "<span class=\"tag-skip\">SKIP</span>"
        };
        let target_col = match &d.link_target {
            Some(t) => format!(
                "<code>{}</code> -&gt; <code>{}</code>",
                escape_html(&d.candidate.display().to_string()),
                escape_html(&t.display().to_string())
            ),
            None => format!(
                "<code>{}</code>",
                escape_html(&d.candidate.display().to_string())
            ),
        };
        decision_rows.push_str(&format!(
            "<tr><td>{}</td><td><code>{}</code></td><td>{}</td><td>{}</td><td>{}</td></tr>",
            badge,
            escape_html(&d.resource),
            escape_html(&d.kind.to_string()),
            target_col,
            escape_html(&d.reason)
        ));
    }

    let main_html = format!(
        r#"  <div class="page-head">
    <div class="page-head-text">
      <h1>Data Sources</h1>
      <p class="lead">Dual-mode path resolution, active regional database directories, and workspace roots.</p>
    </div>
  </div>

  <section class="panel" aria-labelledby="sources-summary-heading">
    <h2 id="sources-summary-heading">Active Resolution Summary</h2>
    <div class="stat-grid">
      <div class="stat"><div class="stat-label">Requested Mode</div><div class="stat-value">{req_mode}</div></div>
      <div class="stat"><div class="stat-label">Effective Mode</div><div class="stat-value">{eff_mode}</div></div>
      <div class="stat"><div class="stat-label">Region Layer</div><div class="stat-value">{region_mode}</div></div>
      <div class="stat"><div class="stat-label">Loaded Locales</div><div class="stat-value">{locales_label}</div></div>
    </div>
    <dl class="kv-list">
      <div class="kv-item"><dt>Workspace Root</dt><dd><code>{workspace}</code></dd></div>
      <div class="kv-item"><dt>Static Assets Root</dt><dd><code>{static_root}</code></dd></div>
      <div class="kv-item"><dt>GL Masterdata Dir</dt><dd><code>{gl_dir}</code></dd></div>
      <div class="kv-item"><dt>JP Masterdata Dir</dt><dd><code>{jp_dir}</code></dd></div>
      <div class="kv-item"><dt>User Database</dt><dd><code>{userdata_db}</code></dd></div>
      <div class="kv-item"><dt>Runtime Config</dt><dd><code>{config_json}</code></dd></div>
    </dl>
  </section>

  <section class="panel" aria-labelledby="resolver-heading">
    <div class="panel-head">
      <h2 id="resolver-heading">Dual-Mode Data Resolver Decisions</h2>
      <span class="tag-neutral">{decision_count} entries</span>
    </div>
    <div class="table-wrap" tabindex="0" role="region" aria-labelledby="resolver-heading">
      <table>
        <thead><tr><th>Decision</th><th>Resource</th><th>Kind</th><th>Path</th><th>Reason</th></tr></thead>
        <tbody>{decision_rows}</tbody>
      </table>
    </div>
  </section>"#,
        req_mode = escape_html(&state.paths.requested_mode.to_string()),
        eff_mode = escape_html(&state.paths.effective_mode),
        region_mode = escape_html(&state.region_init_mode.to_string()),
        locales_label = escape_html(&locales_label),
        workspace = escape_html(&state.paths.workspace_root.display().to_string()),
        static_root = escape_html(&state.paths.static_dir.canonical_path.display().to_string()),
        gl_dir = escape_html(
            &state
                .paths
                .gl_db_dir
                .as_ref()
                .map(|p| p.canonical_path.display().to_string())
                .unwrap_or_else(|| "Not detected".to_string()),
        ),
        jp_dir = escape_html(
            &state
                .paths
                .jp_db_dir
                .as_ref()
                .map(|p| p.canonical_path.display().to_string())
                .unwrap_or_else(|| "Not detected".to_string()),
        ),
        userdata_db = escape_html(&state.paths.userdata_db.display().to_string()),
        config_json = escape_html(&state.paths.config_json.display().to_string()),
        decision_count = state.paths.decisions.len(),
        decision_rows = decision_rows,
    );
    let footer = format!(
        "Static root: <code>{}</code>",
        escape_html(&state.paths.static_dir.canonical_path.display().to_string())
    );
    let html = render_auth_page(
        NavPage::Sources,
        &auth.username,
        "Data Sources",
        &main_html,
        &footer,
        "",
    );
    html_response_no_store(StatusCode::OK, html)
}

#[derive(Debug, Default, Deserialize)]
struct TrafficQuery {
    #[serde(default)]
    notice: Option<String>,
}

async fn http_traffic_page(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Query(query): Query<TrafficQuery>,
) -> Response {
    let snap = state.http_log.snapshot(200);
    let notice_html = match &query.notice {
        Some(msg) if !msg.trim().is_empty() => format!(
            "<div class=\"notice notice-ok\" role=\"status\">{}</div>",
            escape_html(msg)
        ),
        _ => String::new(),
    };

    let traffic_body = if snap.records.is_empty() {
        "<div class=\"empty-state\">No HTTP requests are buffered yet. Reload or interact with the game client to inspect live requests.</div>".to_string()
    } else {
        let mut rows = String::new();
        for rec in &snap.records {
            let status_class = if rec.status >= 500 {
                "tag-err"
            } else if rec.status >= 400 {
                "tag-skip"
            } else if rec.status >= 300 {
                "tag-neutral"
            } else {
                "tag-ok"
            };
            let band = format!("{}xx", rec.status / 100);
            let full_path = match &rec.query {
                Some(q) if !q.is_empty() => format!("{}?{}", rec.path, q),
                _ => rec.path.clone(),
            };
            let ts_short = rec
                .timestamp_utc
                .split('T')
                .nth(1)
                .and_then(|t| t.split('.').next())
                .unwrap_or(&rec.timestamp_utc);
            let search_blob = format!(
                "{} {} {} {} {}",
                rec.method,
                full_path,
                rec.status,
                rec.effective_client_ip,
                rec.user_agent.as_deref().unwrap_or("")
            )
            .to_ascii_lowercase();
            rows.push_str(&format!(
                "<tr data-band=\"{band}\" data-search=\"{search}\"><td class=\"num\">#{id}</td><td class=\"num\"><code>{ts}</code></td><td><span class=\"tag-neutral\">{method}</span></td><td><code>{path}</code></td><td><span class=\"{scls}\">{status}</span></td><td class=\"num\">{lat:.1} ms</td><td><code>{ip}</code></td></tr>",
                band = band,
                search = escape_html(&search_blob),
                id = rec.id,
                ts = escape_html(ts_short),
                method = escape_html(&rec.method),
                path = escape_html(&truncate_identifier(&full_path, 72)),
                scls = status_class,
                status = rec.status,
                lat = rec.latency_ms,
                ip = escape_html(&rec.effective_client_ip),
            ));
        }
        format!(
            r#"<div class="filter-bar">
      <label for="traffic-filter" class="muted" style="font-weight:600">Filter:</label>
      <input id="traffic-filter" type="search" placeholder="Search path, method, IP, status, or user-agent...">
      <label for="traffic-status-filter" class="muted" style="font-weight:600">Status:</label>
      <select id="traffic-status-filter">
        <option value="">All statuses</option>
        <option value="2xx">2xx OK</option>
        <option value="3xx">3xx Redirect</option>
        <option value="4xx">4xx Client Error</option>
        <option value="5xx">5xx Server Error</option>
      </select>
      <span id="traffic-count" class="filter-count">Showing {shown} of {shown} requests</span>
    </div>
    <div class="table-wrap" tabindex="0" role="region" aria-labelledby="traffic-heading">
      <table>
        <thead><tr><th>ID</th><th>Time UTC</th><th>Method</th><th>Path</th><th>Status</th><th>Latency</th><th>Client IP</th></tr></thead>
        <tbody id="traffic-tbody">{rows}</tbody>
      </table>
    </div>
    <div id="traffic-empty" class="empty-state hidden" style="margin-top:0.75rem">No buffered requests match your filter.</div>"#,
            shown = snap.records.len(),
            rows = rows,
        )
    };

    let main_html = format!(
        r#"  <div class="page-head">
    <div class="page-head-text">
      <h1>HTTP Traffic</h1>
      <p class="lead">Recent HTTP requests captured by the server ring buffer, with effective client IPs and response latency.</p>
    </div>
    <div class="actions-cell">
      <a class="btn btn-sm" href="/webui/traffic/">Refresh</a>
      <form method="post" action="/webui/traffic/clear" class="inline-form" data-confirm="Clear the buffered HTTP traffic log?">
        <button type="submit" class="btn btn-sm btn-danger">Clear Log</button>
      </form>
    </div>
  </div>
  {notice_html}

  <section class="panel" aria-labelledby="traffic-summary-heading">
    <h2 id="traffic-summary-heading">Traffic Buffer</h2>
    <div class="stat-grid">
      <div class="stat"><div class="stat-label">Total Recorded</div><div class="stat-value">{total}</div></div>
      <div class="stat"><div class="stat-label">Buffered In Ring</div><div class="stat-value">{buffered}</div></div>
      <div class="stat"><div class="stat-label">Displayed</div><div class="stat-value">{shown}</div></div>
      <div class="stat"><div class="stat-label">Raw API Endpoint</div><div class="stat-value"><a class="stat-link" href="/api/http-log"><code>/api/http-log</code></a></div></div>
    </div>
  </section>

  <section class="panel" aria-labelledby="traffic-heading">
    <h2 id="traffic-heading">Recent Requests (Newest First)</h2>
    {traffic_body}
  </section>"#,
        notice_html = notice_html,
        total = format_commas(snap.total_recorded.min(i32::MAX as u64) as i32),
        buffered = format_commas(snap.buffered as i32),
        shown = format_commas(snap.records.len() as i32),
        traffic_body = traffic_body,
    );
    let scripts = format!("{}\n{}", TRAFFIC_FILTER_SCRIPT, CONFIRM_FORM_SCRIPT);
    let html = render_auth_page(
        NavPage::Traffic,
        &auth.username,
        "HTTP Traffic",
        &main_html,
        "Live in-memory HTTP request ring buffer",
        &scripts,
    );
    html_response_no_store(StatusCode::OK, html)
}

async fn clear_http_traffic(
    _auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
) -> Response {
    state.http_log.clear();
    let notice = "Cleared buffered HTTP traffic log.";
    Redirect::to(&format!(
        "/webui/traffic/?notice={}",
        url_encode_query(notice)
    ))
    .into_response()
}

#[derive(Debug, Default, Deserialize)]
struct SettingsQuery {
    #[serde(default)]
    saved: Option<String>,
    #[serde(default)]
    tab: Option<String>,
}

async fn settings_page(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Query(query): Query<SettingsQuery>,
) -> Response {
    let cfg = state.config.read().clone();
    let saved_banner = if query.saved.as_deref() == Some("1") {
        "<div class=\"notice notice-ok\" role=\"status\">Runtime configuration saved to <code>config.json</code> and applied immediately.</div>"
    } else {
        ""
    };

    let active_tab = match query.tab.as_deref() {
        Some("security") => "security",
        _ => "runtime",
    };
    let runtime_sel = active_tab == "runtime";
    let security_sel = active_tab == "security";

    let cdn_mode = classify_cdn_mode(&cfg.cdn_server);
    let custom_cdn_value = if cdn_mode == "custom" {
        cfg.cdn_server.as_str()
    } else {
        ""
    };
    let fb_mode = classify_fallback_mode(&cfg.cdn_fallback_url);
    let custom_fb_value = if fb_mode == "custom" {
        cfg.cdn_fallback_url.as_str()
    } else {
        DEFAULT_CDN_URL
    };

    let local_cdn_locations_html = {
        let search_dirs = LocalCdnStore::default_search_dirs(&state.paths);
        let mut detected_items = String::new();
        for a in &state.local_cdn.tar_archives {
            let gib = a.size_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
            detected_items.push_str(&format!(
                "<div><code>[TAR] {}</code> <span class=\"muted\">({:.2} GiB, {} entries)</span></div>",
                escape_html(&a.path.display().to_string()),
                gib,
                format_commas(a.entry_count as i32),
            ));
        }
        for d in &state.local_cdn.unpacked_roots {
            detected_items.push_str(&format!(
                "<div><code>[DIR] {}</code></div>",
                escape_html(&d.display().to_string()),
            ));
        }
        let detected_block = if detected_items.is_empty() {
            "<div class=\"muted\">No local <code>sifas-*-cdn-assets-*.tar</code> archive or unpacked <code>meta*/</code> folder detected yet.</div>".to_string()
        } else {
            detected_items
        };
        let mut scan_items = String::new();
        for dir in search_dirs {
            let state_tag = if dir.is_dir() {
                "<span class=\"tag-ok\">present</span>"
            } else {
                "<span class=\"tag-neutral\">not created</span>"
            };
            scan_items.push_str(&format!(
                "<div style=\"display:flex;flex-wrap:wrap;justify-content:space-between;gap:0.4rem;align-items:center\"><code>{}</code>{}</div>",
                escape_html(&dir.display().to_string()),
                state_tag,
            ));
        }
        format!(
            r#"<div class="status-bar" style="margin-top:0.45rem">
              <div style="font-weight:600;margin-bottom:0.35rem">Detected local CDN files ({indexed} assets indexed)</div>
              <div style="display:flex;flex-direction:column;gap:0.25rem;margin-bottom:0.55rem">{detected_block}</div>
              <div style="font-weight:600;padding-top:0.45rem;border-top:1px solid var(--border-subtle);margin-bottom:0.3rem">Auto-scanned locations (checked up to 2 levels deep)</div>
              <div style="display:flex;flex-direction:column;gap:0.25rem">{scan_items}</div>
            </div>"#,
            indexed = format_commas(state.local_cdn.entry_count() as i32),
            detected_block = detected_block,
            scan_items = scan_items,
        )
    };

    let main_html = format!(
        r#"  <div class="page-head">
    <div class="page-head-text">
      <h1>Settings</h1>
      <p class="lead">Configure network listeners, offline CDN failover, gameplay multipliers, client telemetry, and inspect Argon2id Web Admin status.</p>
    </div>
  </div>
  {saved_banner}

  <div class="tabs-wrap" data-tabs>
    <div class="tablist" role="tablist" aria-label="Settings sections" focusgroup="tablist nomemory">
      <button type="button" class="tab-btn" role="tab" id="tab-runtime" data-tab-key="runtime" aria-controls="panel-runtime" aria-selected="{rt_aria}" tabindex="{rt_ti}"{rt_fg}>Runtime &amp; Gameplay</button>
      <button type="button" class="tab-btn" role="tab" id="tab-security" data-tab-key="security" aria-controls="panel-security" aria-selected="{sec_aria}" tabindex="{sec_ti}"{sec_fg}>Web Admin Security</button>
    </div>

    <div role="tabpanel" id="panel-runtime" aria-labelledby="tab-runtime"{rt_hidden}>
      <div class="tabpanel-inner">
        <section class="panel" aria-labelledby="config-heading">
          <div class="panel-head">
            <h2 id="config-heading">Runtime Configuration</h2>
            <span class="tag-neutral">Writes to config.json</span>
          </div>
          <form method="post" action="/webui/admin/edit_config" aria-labelledby="config-heading">
            <fieldset class="settings-group">
              <legend>Network &amp; Asset CDN</legend>
              <div class="form-grid">
                <div class="field">
                  <label for="server_address">Server listen address [Restart required]</label>
                  <input id="server_address" name="server_address" value="{server_address}" required>
                  <span class="field-help">Host IP and port to bind (0.0.0.0:8080 accepts both USB ADB and Wi-Fi LAN). Restart required after changing.</span>
                </div>
                <div class="field">
                  <label for="cdn_mode">Primary CDN mode</label>
                  <select id="cdn_mode" name="cdn_mode">
                    <option value="local" {cdn_opt_local}>Local offline CDN</option>
                    <option value="local_tls" {cdn_opt_tls}>Self-hosted HTTPS (idolfestive_tls)</option>
                    <option value="custom" {cdn_opt_custom}>Custom CDN URL</option>
                  </select>
                </div>
                <div class="field" id="cdn_custom_wrap">
                  <label for="cdn_server">Custom primary CDN URL</label>
                  <input id="cdn_server" name="cdn_server" value="{custom_cdn_value}" placeholder="https://example.com/static/">
                  <span class="field-help">Used only when Primary CDN mode is Custom CDN URL.</span>
                </div>
                <div class="field field-wide">
                  <label for="local_cdn_path">Local CDN path (optional)</label>
                  <input id="local_cdn_path" name="local_cdn_path" value="{local_cdn_path}" placeholder="Blank = auto-detect .tar or meta*/">
                  <span class="field-help">Explicit directory or <code>sifas-*-cdn-assets-*.tar</code> path.</span>
                  {local_cdn_locations_html}
                </div>
                <div class="field">
                  <label for="cdn_fallback_enabled">Missing-Asset CDN Failsafe</label>
                  <select id="cdn_fallback_enabled" name="cdn_fallback_enabled">
                    <option value="false" {fb_off}>Disabled (strict 404 local-only)</option>
                    <option value="true" {fb_on}>Enabled (redirect/proxy missing local assets to failsafe CDN)</option>
                  </select>
                  <span class="field-help">Useful when hosting GL-only local packs while allowing absent JP assets upstream.</span>
                </div>
                <div class="field" id="cdn_fallback_mode_wrap">
                  <label for="cdn_fallback_mode">Failsafe CDN mode</label>
                  <select id="cdn_fallback_mode" name="cdn_fallback_mode">
                    <option value="custom" {fb_opt_custom}>Custom failsafe CDN URL</option>
                  </select>
                </div>
                <div class="field" id="cdn_fallback_url_wrap">
                  <label for="cdn_fallback_url">Failsafe CDN URL</label>
                  <input id="cdn_fallback_url" name="cdn_fallback_url" value="{custom_fb_value}" placeholder="https://example.com/static/">
                  <span class="field-help">Must start with http:// or https:// when failsafe is enabled.</span>
                </div>
                <div class="field">
                  <label for="cdn_partial_file_capability">Asset slice delivery mode (Advanced, auto-selected)</label>
                  <select id="cdn_partial_file_capability" name="cdn_partial_file_capability" aria-describedby="cdn-cap-help">
                    <option value="mapped_file" {cap_mapped}>Mapped local slice (mapped_file) - Best for Local Offline CDN</option>
                    <option value="nothing" {cap_nothing}>Server range proxy (nothing) - Best for external HTTP(S) mirrors</option>
                    <option value="has_range_api" {cap_range}>Query range API (has_range_api) - Custom range-API mirrors only</option>
                    <option value="static_file" {cap_static}>Standalone files (static_file) - Pre-extracted static hosts only</option>
                  </select>
                  <span id="cdn-cap-help" class="field-help">Auto-selected when switching Primary CDN mode. Controls how partial SIFAS asset bundles are fetched.</span>
                </div>
                <div class="field">
                  <label for="region_init_mode">Region initialization layer [Restart required]</label>
                  <select id="region_init_mode" name="region_init_mode">
                    <option value="all" {reg_all}>all (All detected regions)</option>
                    <option value="en" {reg_en}>en (GL English only)</option>
                    <option value="jp" {reg_jp}>jp (JP Japanese only)</option>
                  </select>
                  <span class="field-help">Applied on next server restart unless overridden by --region-mode.</span>
                </div>
                <div class="field">
                  <label for="server_run_mode">Server execution mode (GUI / launcher)</label>
                  <select id="server_run_mode" name="server_run_mode">
                    <option value="auto" {run_auto}>Auto (Daemon on desktop, Foreground in Flatpak/Termux)</option>
                    <option value="daemon" {run_daemon}>Background daemon (keeps running after GUI closes)</option>
                    <option value="foreground" {run_fg}>Foreground child (stops when GUI closes)</option>
                  </select>
                  <span class="field-help">Detected host: {host_env}. Applies on next Start or Restart from GUI; CLI flags always override.</span>
                </div>
                <div class="field">
                  <label for="web_admin_altcha_enabled">WebUI ALTCHA bot protection</label>
                  <select id="web_admin_altcha_enabled" name="web_admin_altcha_enabled">
                    <option value="true" {altcha_on}>Enabled (Recommended for exposed servers)</option>
                    <option value="false" {altcha_off}>Disabled</option>
                  </select>
                  <span class="field-help">Self-hosted SHA-256 Proof-of-Work on /webui/login (zero third-party tracking or external requests).</span>
                </div>
                <div class="field">
                  <label for="web_admin_altcha_max_number">ALTCHA PoW difficulty</label>
                  <select id="web_admin_altcha_max_number" name="web_admin_altcha_max_number">
                    <option value="15000" {altcha_low}>Low (15,000 hashes, fastest on phones)</option>
                    <option value="50000" {altcha_bal}>Balanced (50,000 hashes, default)</option>
                    <option value="150000" {altcha_high}>High (150,000 hashes, stronger bot deterrent)</option>
                    <option value="300000" {altcha_strict}>Strict (300,000 hashes, internet-facing)</option>
                  </select>
                  <span class="field-help">Higher difficulty slows down brute-force bots while keeping normal sign-in under a second.</span>
                </div>
              </div>
            </fieldset>

            <fieldset class="settings-group">
              <legend>Gameplay &amp; Progression</legend>
              <div class="form-grid">
                <div class="field">
                  <label for="resource_config_type">Resource policy</label>
                  <select id="resource_config_type" name="resource_config_type">
                    <option value="original" {res_orig}>original (consume all resources)</option>
                    <option value="comfortable" {res_comf}>comfortable (free LP/AP/gacha, keep progression)</option>
                    <option value="free" {res_free}>free (no resource consumption)</option>
                  </select>
                </div>
                <div class="field">
                  <label for="subscription_mode">All Stars Pass (Membership Card) mode</label>
                  <select id="subscription_mode" name="subscription_mode">
                    <option value="free_auto" {sub_free_auto}>Free Auto (Default: active automatically + daily Member Coins)</option>
                    <option value="in_game_exchange" {sub_exchange}>In-Game Exchange (Economy: buy 30d passes with Gold or Member Coins)</option>
                  </select>
                  <span class="field-help">In Economy mode, players unlock and renew their Membership Card in Gold Exchange or Member Coin Exchange.</span>
                </div>
                <div class="field">
                  <label for="subscription_gold_price">Pass Gold Exchange price (30d)</label>
                  <input id="subscription_gold_price" name="subscription_gold_price" type="number" min="1" max="2000000000" value="{sub_gold_price}" required>
                  <span class="field-help">Gold price for 30 days + Ticket #9034 in Gold Exchange (default 10,000,000).</span>
                </div>
                <div class="field">
                  <label for="subscription_coin_price">Pass Member Coin Renewal price (30d)</label>
                  <input id="subscription_coin_price" name="subscription_coin_price" type="number" min="1" max="1000000" value="{sub_coin_price}" required>
                  <span class="field-help">Member Coin cost to renew 30 days + Ticket #9034 (default 500).</span>
                </div>
                <div class="field">
                  <label for="tutorial">Enable tutorial for new accounts</label>
                  <select id="tutorial" name="tutorial">
                    <option value="true" {tut_true}>Enabled</option>
                    <option value="false" {tut_false}>Disabled (skip straight to Home screen)</option>
                  </select>
                </div>
                <div class="field">
                  <label for="tap_bond_gain">Partner tap bond gain</label>
                  <input id="tap_bond_gain" name="tap_bond_gain" type="number" min="0" max="20000000" value="{tap_bond_gain}" required>
                  <span class="field-help">Bond points granted each time you tap your Home partner.</span>
                </div>
                <div class="field">
                  <label for="mission_multiplier">Mission progress multiplier</label>
                  <input id="mission_multiplier" name="mission_multiplier" type="number" min="1" max="10000" value="{mission_multiplier}" required>
                  <span class="field-help">Multiplier for daily and free mission progress (1 = normal).</span>
                </div>
                <div class="field">
                  <label for="timezone">Server timezone (IANA)</label>
                  <input id="timezone" name="timezone" value="{timezone}" required>
                  <span class="field-help">Used for daily reset timestamps (e.g. Asia/Tokyo).</span>
                </div>
                <div class="field">
                  <label for="maintenance_url">Maintenance notice URL</label>
                  <input id="maintenance_url" name="maintenance_url" value="{maintenance_url}">
                  <span class="field-help">Web page link shown in-game if maintenance mode is active (safe to leave at default).</span>
                </div>
              </div>
            </fieldset>

            <fieldset class="settings-group" id="telemetry-settings">
              <legend>Telemetry &amp; First-Login Notice</legend>
              <div class="form-grid">
                <div class="field">
                  <label for="telemetry_mode">Client telemetry policy</label>
                  <select id="telemetry_mode" name="telemetry_mode" aria-describedby="telemetry-mode-help">
                    <option value="sink" {tel_sink}>Sink Only (204/200, zero storage)</option>
                    <option value="collect" {tel_collect}>Collect Crash Reports Locally</option>
                  </select>
                  <span id="telemetry-mode-help" class="field-help">Controls redirected APK crash endpoints (Crashlytics and SmartBeat). Analytics endpoints remain sink-only.</span>
                </div>
                <div class="field">
                  <label for="crash_retention_days">Crash report retention (days)</label>
                  <input id="crash_retention_days" name="crash_retention_days" type="number" min="1" max="365" value="{crash_retention_days}" aria-describedby="crash-retention-help" required>
                  <span id="crash-retention-help" class="field-help">Retention window in days (1 to 365) before older crash reports are pruned automatically.</span>
                </div>
                <div class="field">
                  <label for="server_notice_enabled">Server first-login notice</label>
                  <select id="server_notice_enabled" name="server_notice_enabled" aria-describedby="notice-enabled-help">
                    <option value="false" {notice_off}>Disabled</option>
                    <option value="true" {notice_on}>Enabled (show once on login with Understood checkbox)</option>
                  </select>
                  <span id="notice-enabled-help" class="field-help">Shows a built-in in-game popup once per account on login when a message is set.</span>
                </div>
                <div class="field">
                  <label for="server_notice_version">Server notice version</label>
                  <input id="server_notice_version" name="server_notice_version" type="number" min="1" max="999999" value="{server_notice_version}" aria-describedby="notice-version-help" required>
                  <span id="notice-version-help" class="field-help">Increment version to re-show once to all players.</span>
                </div>
                <div class="field field-wide">
                  <label for="server_notice_title">Server notice title (max 80 chars)</label>
                  <input id="server_notice_title" name="server_notice_title" maxlength="80" value="{server_notice_title}" placeholder="Server Notice" aria-describedby="notice-title-help">
                  <span id="notice-title-help" class="field-help">Dialog title shown above the first-login notice (defaults to Server Notice if blank).</span>
                </div>
                <div class="field field-wide">
                  <label for="server_notice_message">Server notice message (optional)</label>
                  <textarea id="server_notice_message" name="server_notice_message" rows="3" maxlength="2000" aria-describedby="notice-message-help" placeholder="Optional server rules or privacy disclosure shown on first login">{server_notice_message}</textarea>
                  <span id="notice-message-help" class="field-help">Optional first-login rules or privacy disclosure shown with the native SIFAS "Understood" checkbox.</span>
                </div>
              </div>
            </fieldset>

            <div class="btn-row">
              <button type="submit" class="btn btn-primary">Save config to disk</button>
            </div>
          </form>
        </section>
      </div>
    </div>

    <div role="tabpanel" id="panel-security" aria-labelledby="tab-security"{sec_hidden}>
      <div class="tabpanel-inner">
        <section class="panel" aria-labelledby="security-heading">
          <div class="panel-head">
            <h2 id="security-heading">Web Admin Security (Read-Only)</h2>
            <span class="tag-ok">Argon2id v0x13 Active</span>
          </div>
          <div class="stat-grid" style="margin-bottom:0.9rem">
            <div class="stat"><div class="stat-label">Active Admin User</div><div class="stat-value"><code>{admin_user}</code></div></div>
            <div class="stat"><div class="stat-label">Hash Algorithm</div><div class="stat-value">Argon2id v0x13</div></div>
            <div class="stat"><div class="stat-label">Session Policy</div><div class="stat-value">12h HttpOnly</div></div>
            <div class="stat"><div class="stat-label">ALTCHA Bot Guard</div><div class="stat-value">{altcha_status}</div></div>
            <div class="stat"><div class="stat-label">Remote Password Reset</div><div class="stat-value">Blocked</div></div>
          </div>
          <p class="muted">
            Sessions use <code>HttpOnly; SameSite=Strict</code> cookies and revoke immediately whenever the Argon2id hash changes in <code>config.json</code>.
            Password updates and resets are blocked over HTTP by design. Manage credentials locally on the host:
          </p>
          <pre><code>idolfestive --set-webadmin-password
idolfestive --reset-webadmin-password
idolfestive --disable-webadmin</code></pre>
          <p class="muted" style="margin-bottom:0">Or use the Desktop GUI: <strong>Settings -&gt; Web Admin Security (Argon2id)</strong>.</p>
        </section>
      </div>
    </div>
  </div>"#,
        saved_banner = saved_banner,
        rt_aria = if runtime_sel { "true" } else { "false" },
        rt_ti = if runtime_sel { "0" } else { "-1" },
        rt_fg = if runtime_sel { " focusgroupstart" } else { "" },
        rt_hidden = if runtime_sel {
            ""
        } else {
            " hidden=\"until-found\""
        },
        sec_aria = if security_sel { "true" } else { "false" },
        sec_ti = if security_sel { "0" } else { "-1" },
        sec_fg = if security_sel { " focusgroupstart" } else { "" },
        sec_hidden = if security_sel {
            ""
        } else {
            " hidden=\"until-found\""
        },
        server_address = escape_html(&cfg.server_address),
        cdn_opt_local = if cdn_mode == "local" {
            "selected"
        } else {
            ""
        },
        cdn_opt_tls = if cdn_mode == "local_tls" {
            "selected"
        } else {
            ""
        },
        cdn_opt_custom = if cdn_mode == "custom" { "selected" } else { "" },
        custom_cdn_value = escape_html(custom_cdn_value),
        local_cdn_path = escape_html(&cfg.local_cdn_path),
        local_cdn_locations_html = local_cdn_locations_html,
        fb_off = if !cfg.cdn_fallback_enabled {
            "selected"
        } else {
            ""
        },
        fb_on = if cfg.cdn_fallback_enabled {
            "selected"
        } else {
            ""
        },
        fb_opt_custom = if fb_mode == "custom" { "selected" } else { "" },
        custom_fb_value = escape_html(custom_fb_value),
        cap_nothing = if cfg.cdn_partial_file_capability == "nothing" {
            "selected"
        } else {
            ""
        },
        cap_static = if cfg.cdn_partial_file_capability == "static_file" {
            "selected"
        } else {
            ""
        },
        cap_mapped = if cfg.cdn_partial_file_capability == "mapped_file" {
            "selected"
        } else {
            ""
        },
        cap_range = if cfg.cdn_partial_file_capability == "has_range_api" {
            "selected"
        } else {
            ""
        },
        reg_all = if cfg.region_init_mode == RegionInitMode::All {
            "selected"
        } else {
            ""
        },
        reg_en = if cfg.region_init_mode == RegionInitMode::EnOnly {
            "selected"
        } else {
            ""
        },
        reg_jp = if cfg.region_init_mode == RegionInitMode::JpOnly {
            "selected"
        } else {
            ""
        },
        run_auto = if idolfestive_core::ServerRunMode::parse_lossy(&cfg.server_run_mode)
            == idolfestive_core::ServerRunMode::Auto
        {
            "selected"
        } else {
            ""
        },
        run_daemon = if idolfestive_core::ServerRunMode::parse_lossy(&cfg.server_run_mode)
            == idolfestive_core::ServerRunMode::Daemon
        {
            "selected"
        } else {
            ""
        },
        run_fg = if idolfestive_core::ServerRunMode::parse_lossy(&cfg.server_run_mode)
            == idolfestive_core::ServerRunMode::Foreground
        {
            "selected"
        } else {
            ""
        },
        host_env = escape_html(idolfestive_core::RuntimeEnvironment::detect().label()),
        altcha_on = if cfg.web_admin_altcha_enabled {
            "selected"
        } else {
            ""
        },
        altcha_off = if !cfg.web_admin_altcha_enabled {
            "selected"
        } else {
            ""
        },
        altcha_low = if cfg.web_admin_altcha_max_number <= 25_000 {
            "selected"
        } else {
            ""
        },
        altcha_bal = if cfg.web_admin_altcha_max_number > 25_000
            && cfg.web_admin_altcha_max_number <= 100_000
        {
            "selected"
        } else {
            ""
        },
        altcha_high = if cfg.web_admin_altcha_max_number > 100_000
            && cfg.web_admin_altcha_max_number <= 225_000
        {
            "selected"
        } else {
            ""
        },
        altcha_strict = if cfg.web_admin_altcha_max_number > 225_000 {
            "selected"
        } else {
            ""
        },
        altcha_status = if cfg.web_admin_altcha_enabled {
            format!("Active (max {})", cfg.web_admin_altcha_max_number)
        } else {
            "Disabled".to_string()
        },
        res_orig = if cfg.resource_config_type == "original" {
            "selected"
        } else {
            ""
        },
        res_comf = if cfg.resource_config_type == "comfortable" {
            "selected"
        } else {
            ""
        },
        res_free = if cfg.resource_config_type == "free" {
            "selected"
        } else {
            ""
        },
        sub_free_auto = if cfg.subscription_mode == SubscriptionMode::FreeAuto {
            "selected"
        } else {
            ""
        },
        sub_exchange = if cfg.subscription_mode == SubscriptionMode::InGameExchange {
            "selected"
        } else {
            ""
        },
        sub_gold_price = cfg.subscription_gold_price.max(1),
        sub_coin_price = cfg.subscription_coin_price.max(1),
        tap_bond_gain = cfg.tap_bond_gain,
        mission_multiplier = cfg.mission_multiplier,
        timezone = escape_html(&cfg.timezone),
        tut_true = if cfg.tutorial { "selected" } else { "" },
        tut_false = if !cfg.tutorial { "selected" } else { "" },
        maintenance_url = escape_html(&cfg.maintenance_url),
        tel_sink = if !cfg.is_crash_collection_enabled() {
            "selected"
        } else {
            ""
        },
        tel_collect = if cfg.is_crash_collection_enabled() {
            "selected"
        } else {
            ""
        },
        crash_retention_days = cfg.crash_retention_days.clamp(1, 365),
        notice_off = if !cfg.server_notice_enabled {
            "selected"
        } else {
            ""
        },
        notice_on = if cfg.server_notice_enabled {
            "selected"
        } else {
            ""
        },
        server_notice_version = cfg.server_notice_version.max(1),
        server_notice_title = escape_html(&cfg.server_notice_title),
        server_notice_message = escape_html(&cfg.server_notice_message),
        admin_user = escape_html(cfg.effective_admin_username()),
    );
    let footer = format!(
        "Config file: <code>{}</code>",
        escape_html(&state.paths.config_json.display().to_string())
    );
    let html = render_auth_page(
        NavPage::Settings,
        &auth.username,
        "Settings",
        &main_html,
        &footer,
        ADMIN_CONFIG_SCRIPT,
    );
    html_response_no_store(StatusCode::OK, html)
}

#[derive(Debug, Deserialize)]
struct ConfigUpdateForm {
    server_address: String,
    #[serde(default)]
    cdn_mode: String,
    #[serde(default)]
    cdn_server: String,
    #[serde(default)]
    local_cdn_path: String,
    #[serde(default)]
    cdn_fallback_enabled: String,
    #[serde(default)]
    cdn_fallback_url: String,
    cdn_partial_file_capability: String,
    #[serde(default)]
    region_init_mode: String,
    #[serde(default)]
    server_run_mode: String,
    #[serde(default)]
    web_admin_altcha_enabled: String,
    #[serde(default)]
    web_admin_altcha_max_number: String,
    resource_config_type: String,
    #[serde(default)]
    subscription_mode: String,
    #[serde(default)]
    subscription_gold_price: String,
    #[serde(default)]
    subscription_coin_price: String,
    tap_bond_gain: String,
    mission_multiplier: String,
    timezone: String,
    tutorial: String,
    #[serde(default)]
    maintenance_url: String,
    #[serde(default)]
    telemetry_mode: String,
    #[serde(default)]
    crash_retention_days: String,
    #[serde(default)]
    server_notice_enabled: String,
    #[serde(default)]
    server_notice_version: String,
    #[serde(default)]
    server_notice_title: Option<String>,
    #[serde(default)]
    server_notice_message: Option<String>,
}

async fn update_config(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<ConfigUpdateForm>,
) -> Response {
    let tap_bond_gain: i32 = match form.tap_bond_gain.trim().parse() {
        Ok(v) if (0..=20_000_000).contains(&v) => v,
        _ => {
            return render_error_page(
                NavPage::Settings,
                &auth.username,
                StatusCode::BAD_REQUEST,
                "Invalid tap bond gain",
                "Partner tap bond gain must be an integer between 0 and 20,000,000.",
                "/webui/settings/",
                "Return to Settings",
            );
        }
    };
    let mission_multiplier: i32 = match form.mission_multiplier.trim().parse() {
        Ok(v) if (1..=10_000).contains(&v) => v,
        _ => {
            return render_error_page(
                NavPage::Settings,
                &auth.username,
                StatusCode::BAD_REQUEST,
                "Invalid mission multiplier",
                "Mission progress multiplier must be an integer between 1 and 10,000.",
                "/webui/settings/",
                "Return to Settings",
            );
        }
    };

    let resolved_cdn = match resolve_cdn_server(&form.cdn_mode, &form.cdn_server) {
        Ok(url) => url,
        Err(msg) => {
            return render_error_page(
                NavPage::Settings,
                &auth.username,
                StatusCode::BAD_REQUEST,
                "Invalid primary CDN setting",
                msg,
                "/webui/settings/",
                "Return to Settings",
            );
        }
    };

    let fallback_enabled = matches!(
        form.cdn_fallback_enabled
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "true" | "1" | "on" | "yes"
    );
    let resolved_fallback_url = form.cdn_fallback_url.trim().to_string();

    let cap = form.cdn_partial_file_capability.trim();
    if !matches!(
        cap,
        "nothing" | "static_file" | "mapped_file" | "has_range_api"
    ) {
        return render_error_page(
            NavPage::Settings,
            &auth.username,
            StatusCode::BAD_REQUEST,
            "Invalid CDN capability",
            "CDN partial file capability must be nothing, static_file, mapped_file, or has_range_api.",
            "/webui/settings/",
            "Return to Settings",
        );
    }

    let res_policy = form.resource_config_type.trim();
    if !matches!(res_policy, "original" | "comfortable" | "free") {
        return render_error_page(
            NavPage::Settings,
            &auth.username,
            StatusCode::BAD_REQUEST,
            "Invalid resource policy",
            "Resource policy must be original, comfortable, or free.",
            "/webui/settings/",
            "Return to Settings",
        );
    }

    let telemetry_mode_trimmed = form.telemetry_mode.trim();
    let resolved_telemetry_mode = if telemetry_mode_trimmed.is_empty() {
        None
    } else if telemetry_mode_trimmed.eq_ignore_ascii_case("sink") {
        Some("sink".to_string())
    } else if telemetry_mode_trimmed.eq_ignore_ascii_case("collect") {
        Some("collect".to_string())
    } else {
        return render_error_page(
            NavPage::Settings,
            &auth.username,
            StatusCode::BAD_REQUEST,
            "Invalid telemetry mode",
            "Client telemetry policy must be sink or collect.",
            "/webui/settings/",
            "Return to Settings",
        );
    };

    let parsed_retention_days: Option<i32> = if form.crash_retention_days.trim().is_empty() {
        None
    } else {
        match form.crash_retention_days.trim().parse::<i32>() {
            Ok(v) => Some(v.clamp(1, 365)),
            Err(_) => {
                return render_error_page(
                    NavPage::Settings,
                    &auth.username,
                    StatusCode::BAD_REQUEST,
                    "Invalid crash retention days",
                    "Crash report retention days must be an integer between 1 and 365.",
                    "/webui/settings/",
                    "Return to Settings",
                );
            }
        }
    };

    let parsed_notice_enabled: Option<bool> = if form.server_notice_enabled.trim().is_empty() {
        None
    } else {
        Some(matches!(
            form.server_notice_enabled
                .trim()
                .to_ascii_lowercase()
                .as_str(),
            "true" | "1" | "on" | "yes"
        ))
    };

    let parsed_notice_version: Option<i32> = if form.server_notice_version.trim().is_empty() {
        None
    } else {
        match form.server_notice_version.trim().parse::<i32>() {
            Ok(v) => Some(v.max(1)),
            Err(_) => {
                return render_error_page(
                    NavPage::Settings,
                    &auth.username,
                    StatusCode::BAD_REQUEST,
                    "Invalid server notice version",
                    "Server notice version must be a positive integer (1 or higher).",
                    "/webui/settings/",
                    "Return to Settings",
                );
            }
        }
    };

    let mut next: RuntimeConfig = state.config.read().clone();
    next.server_address = form.server_address.trim().to_string();
    next.cdn_server = resolved_cdn;
    next.local_cdn_path = form.local_cdn_path.trim().to_string();
    next.cdn_fallback_enabled = fallback_enabled;
    next.cdn_fallback_url = resolved_fallback_url;
    next.cdn_partial_file_capability = cap.to_string();
    next.resource_config_type = res_policy.to_string();
    if !form.subscription_mode.trim().is_empty() {
        next.subscription_mode = match form.subscription_mode.trim() {
            "in_game_exchange" => SubscriptionMode::InGameExchange,
            _ => SubscriptionMode::FreeAuto,
        };
    }
    if let Ok(gp) = form.subscription_gold_price.trim().parse::<i32>()
        && gp >= 1
    {
        next.subscription_gold_price = gp;
    }
    if let Ok(cp) = form.subscription_coin_price.trim().parse::<i32>()
        && cp >= 1
    {
        next.subscription_coin_price = cp;
    }
    next.tap_bond_gain = tap_bond_gain;
    next.mission_multiplier = mission_multiplier;
    next.timezone = form.timezone.trim().to_string();
    next.tutorial = form.tutorial.trim() == "true";
    next.maintenance_url = form.maintenance_url.trim().to_string();
    if let Some(mode) = resolved_telemetry_mode {
        next.telemetry_mode = mode;
    }
    if let Some(days) = parsed_retention_days {
        next.crash_retention_days = days;
    } else {
        next.crash_retention_days = next.crash_retention_days.clamp(1, 365);
    }
    if let Some(enabled) = parsed_notice_enabled {
        next.server_notice_enabled = enabled;
    }
    if let Some(version) = parsed_notice_version {
        next.server_notice_version = version;
    } else {
        next.server_notice_version = next.server_notice_version.max(1);
    }
    if let Some(raw_title) = form.server_notice_title {
        let clean_title: String = raw_title.trim().chars().take(80).collect();
        next.server_notice_title = if clean_title.is_empty() {
            "Server Notice".to_string()
        } else {
            clean_title
        };
    }
    if let Some(raw_message) = form.server_notice_message {
        next.server_notice_message = raw_message.trim().chars().take(2000).collect();
    }

    if !form.server_run_mode.trim().is_empty() {
        next.server_run_mode = idolfestive_core::ServerRunMode::parse_lossy(&form.server_run_mode)
            .as_str()
            .to_string();
    }
    if !form.web_admin_altcha_enabled.trim().is_empty() {
        next.web_admin_altcha_enabled = form.web_admin_altcha_enabled.trim() == "true";
    }
    if let Ok(parsed_max) = form.web_admin_altcha_max_number.trim().parse::<u64>() {
        next.web_admin_altcha_max_number = parsed_max.clamp(
            idolfestive_core::MIN_ALTCHA_MAX_NUMBER,
            idolfestive_core::MAX_ALTCHA_MAX_NUMBER,
        );
    }
    if !form.region_init_mode.trim().is_empty() {
        match RegionInitMode::from_str(form.region_init_mode.trim()) {
            Ok(mode) => next.region_init_mode = mode,
            Err(e) => {
                return render_error_page(
                    NavPage::Settings,
                    &auth.username,
                    StatusCode::BAD_REQUEST,
                    "Invalid region initialization mode",
                    &e.to_string(),
                    "/webui/settings/",
                    "Return to Settings",
                );
            }
        }
    }

    if next.cdn_fallback_enabled && next.resolved_fallback_cdn_url().is_none() {
        return render_error_page(
            NavPage::Settings,
            &auth.username,
            StatusCode::BAD_REQUEST,
            "Invalid failsafe CDN URL",
            "When Missing-Asset CDN Failsafe is enabled, the failsafe URL must start with http:// or https://.",
            "/webui/settings/",
            "Return to Settings",
        );
    }

    if let Err(e) = next.parse_timezone() {
        return render_error_page(
            NavPage::Settings,
            &auth.username,
            StatusCode::BAD_REQUEST,
            "Invalid timezone",
            &e.to_string(),
            "/webui/settings/",
            "Return to Settings",
        );
    }

    if let Err(e) = next.save(&state.paths.config_json) {
        return render_error_page(
            NavPage::Settings,
            &auth.username,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Failed to save configuration",
            &format!("Could not write config.json: {}", e),
            "/webui/settings/",
            "Return to Settings",
        );
    }
    *state.config.write() = next;
    Redirect::to("/webui/settings/?saved=1").into_response()
}

#[derive(Debug, Default, Deserialize)]
struct UserConsoleQuery {
    #[serde(default)]
    uid: Option<i32>,
    #[serde(default)]
    tab: Option<String>,
    #[serde(default)]
    tx_q: Option<String>,
    #[serde(default)]
    tx_scope: Option<String>,
    #[serde(default)]
    prefill_type: Option<i32>,
    #[serde(default)]
    prefill_id: Option<i32>,
    #[serde(default)]
    prefill_amount: Option<i32>,
    #[serde(default)]
    prefill_title: Option<String>,
    #[serde(default)]
    notice: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

async fn user_console(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Query(query): Query<UserConsoleQuery>,
) -> Response {
    let users = state.userdata.list_users(200).unwrap_or_default();
    let default_locale = state.locales.get(None);
    let max_rank = default_locale.masterdata.user_rank_max.max(320);

    let selected_uid = match query.uid {
        Some(req_uid)
            if users.iter().any(|u| u.user_id == req_uid)
                || state.userdata.user_exists(req_uid).unwrap_or(false) =>
        {
            Some(req_uid)
        }
        _ => users.first().map(|u| u.user_id),
    };

    let has_prefill = query.prefill_type.is_some()
        || query.prefill_id.is_some()
        || query.prefill_amount.is_some()
        || query.prefill_title.is_some();

    let create_open = matches!(query.tab.as_deref(), Some("create")) || selected_uid.is_none();
    let active_tab = match query.tab.as_deref() {
        Some("pass") => "pass",
        Some("present") => "present",
        Some("transactions") => "transactions",
        Some("moderation") => "moderation",
        Some("devices") => "devices",
        Some("properties") => "properties",
        _ if query.tx_q.as_deref().is_some_and(|s| !s.trim().is_empty())
            || query.tx_scope.is_some() =>
        {
            "transactions"
        }
        _ if has_prefill => "present",
        _ => "properties",
    };

    let notice_html = match (&query.notice, &query.error) {
        (_, Some(err)) if !err.trim().is_empty() => format!(
            "<div class=\"notice notice-err\" role=\"alert\">{}</div>",
            escape_html(err)
        ),
        (Some(msg), _) if !msg.trim().is_empty() => format!(
            "<div class=\"notice notice-ok\" role=\"status\">{}</div>",
            escape_html(msg)
        ),
        _ => String::new(),
    };

    let users_section = if users.is_empty() {
        "<div class=\"empty-state\">No accounts exist in <code>userdata.db</code> yet. Use the Create Account tab below or start a game client via <code>POST /login/startup</code>.</div>".to_string()
    } else {
        let mut rows = String::new();
        for u in &users {
            let is_selected = selected_uid == Some(u.user_id);
            let row_class = if is_selected {
                " class=\"row-selected\""
            } else {
                ""
            };
            let selected_tag = if is_selected {
                " <span class=\"tag-ok\">Selected</span>"
            } else {
                ""
            };
            let status_display = if u.is_banned {
                format!(
                    "<span class=\"tag-err\">BANNED</span><div class=\"muted\" style=\"font-size:0.78rem;margin-top:0.15rem\">{}</div>",
                    escape_html(&format_expiry_label(u.ban_expires_at))
                )
            } else {
                "<span class=\"tag-ok\">Active</span>".to_string()
            };
            let tutorial_display = if u.tutorial_phase >= TUTORIAL_PHASE_TUTORIAL_END {
                format!("<span class=\"tag-ok\">Done ({})</span>", u.tutorial_phase)
            } else {
                format!("<span class=\"tag-skip\">Phase {}</span>", u.tutorial_phase)
            };
            rows.push_str(&format!(
                "<tr{row_class}><td><code>{uid}</code>{selected_tag}</td><td>{name}</td><td>{status}</td><td class=\"num\">{rank}</td><td class=\"num\">{gems}</td><td class=\"num\">{gold}</td><td>{tutorial}</td><td class=\"actions-cell\"><a class=\"btn btn-sm\" href=\"/webui/user/?uid={uid}\">Select</a><a class=\"btn btn-sm\" href=\"/webui/user/export/{uid}\">Export JSON</a><form method=\"post\" action=\"/webui/user/delete\" class=\"inline-form\" data-confirm=\"Delete account #{uid} permanently?\"><input type=\"hidden\" name=\"user_id\" value=\"{uid}\"><button type=\"submit\" class=\"btn btn-sm btn-danger\">Delete</button></form></td></tr>",
                row_class = row_class,
                uid = u.user_id,
                selected_tag = selected_tag,
                name = escape_html(&u.name),
                status = status_display,
                rank = u.rank,
                gems = format_commas(u.free_sns_coin),
                gold = format_commas(u.game_money),
                tutorial = tutorial_display,
            ));
        }
        format!(
            "<div class=\"table-wrap\" tabindex=\"0\" role=\"region\" aria-labelledby=\"accounts-heading\"><table><thead><tr><th>User ID</th><th>Name</th><th>Status</th><th>Rank</th><th>Star Gems</th><th>Gold</th><th>Tutorial</th><th>Actions</th></tr></thead><tbody>{}</tbody></table></div>",
            rows
        )
    };

    let active_prefill_type = query
        .prefill_type
        .filter(|&ct| content_type_doc(ct).is_some())
        .unwrap_or(CONTENT_TYPE_SNS_COIN);
    let active_doc = content_type_doc(active_prefill_type).unwrap_or(&CONTENT_TYPE_CATALOG[0]);
    let active_prefill_id = query
        .prefill_id
        .filter(|&cid| cid >= 0)
        .unwrap_or(active_doc.default_id);
    let active_prefill_amount = query
        .prefill_amount
        .filter(|&amt| amt > 0)
        .unwrap_or(active_doc.default_amount);
    let active_prefill_title = query
        .prefill_title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Admin Gift");

    let prefill_notice = if has_prefill {
        format!(
            "<div class=\"notice notice-ok\" role=\"status\">Loaded item from Help &amp; Resources: <strong>{}</strong> (type {}, id {}, x{}). Confirm target account and submit to deliver.</div>",
            escape_html(active_prefill_title),
            active_prefill_type,
            active_prefill_id,
            format_commas(active_prefill_amount),
        )
    } else {
        String::new()
    };

    let mut content_type_options = String::new();
    for c in CONTENT_TYPE_CATALOG {
        let sel = if c.id == active_prefill_type {
            " selected"
        } else {
            ""
        };
        content_type_options.push_str(&format!(
            "<option value=\"{id}\" data-enum=\"{enum_name}\" data-rule=\"{rule}\" data-scalar=\"{scalar}\" data-default-id=\"{def_id}\" data-default-amount=\"{def_amt}\"{sel}>{id} - {cat}</option>",
            id = c.id,
            enum_name = escape_html(c.enum_name),
            rule = escape_html(c.id_rule),
            scalar = if c.is_scalar_currency() { "true" } else { "false" },
            def_id = c.default_id,
            def_amt = c.default_amount,
            sel = sel,
            cat = escape_html(c.category),
        ));
    }

    let mut preset_options = format!(
        "<option value=\"\">Choose a verified preset ({} items)...</option>",
        DELIVERABLE_ITEM_PRESETS.len()
    );
    let mut current_group: Option<&str> = None;
    for (idx, p) in DELIVERABLE_ITEM_PRESETS.iter().enumerate() {
        if current_group != Some(p.group) {
            if current_group.is_some() {
                preset_options.push_str("</optgroup>");
            }
            preset_options.push_str(&format!("<optgroup label=\"{}\">", escape_html(p.group)));
            current_group = Some(p.group);
        }
        let search_blob = format!("{} {} {} {}", p.group, p.name, p.note, p.content_id);
        preset_options.push_str(&format!(
            "<option value=\"preset_{idx}\" data-type=\"{ct}\" data-id=\"{cid}\" data-amount=\"{amt}\" data-title=\"{title}\" data-search=\"{search}\">{name} (type {ct}, id {cid}, x{amt_fmt})</option>",
            idx = idx,
            ct = p.content_type,
            cid = p.content_id,
            amt = p.suggested_amount,
            title = escape_html(p.name),
            search = escape_html(&search_blob),
            name = escape_html(p.name),
            amt_fmt = format_commas(p.suggested_amount),
        ));
    }
    if current_group.is_some() {
        preset_options.push_str("</optgroup>");
    }

    let bundle_section_html = if let Some(uid) = selected_uid {
        let mut cards = String::new();
        for b in DELIVERABLE_ITEM_BUNDLES {
            cards.push_str(&format!(
                r#"<form method="post" action="/webui/user/add_present_bundle" style="display:flex;align-items:center;justify-content:space-between;gap:0.75rem;padding:0.65rem 0.8rem;border:1px solid var(--border);border-radius:var(--radius-sm);background:var(--surface-2)">
                  <input type="hidden" name="user_id" value="{uid}">
                  <input type="hidden" name="bundle_id" value="{bid}">
                  <div style="min-width:0">
                    <div style="font-weight:600;font-size:0.9rem">{bname}</div>
                    <div class="text-muted" style="font-size:0.8rem">{bdesc}</div>
                  </div>
                  <button type="submit" class="btn btn-sm btn-primary" style="flex-shrink:0">Send Pack</button>
                </form>"#,
                uid = uid,
                bid = escape_html(b.id),
                bname = escape_html(b.name),
                bdesc = escape_html(b.description),
            ));
        }
        format!(
            r#"<details class="disclosure">
              <summary id="bundle-heading">
                <span class="summary-title">Bulk Present Bundles (1-Click for Account #{uid})</span>
                <span class="summary-meta">{bundle_count} packs</span>
              </summary>
              <div class="disclosure-body">
                <p class="muted" style="margin-top:0;font-size:0.85rem">Deliver full material packs at once (Macarons, Manuals, Plants, and Memorial Pieces), then tap Collect All in Present Box in-game.</p>
                <div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(min(280px,100%),1fr));gap:0.65rem">
                  {cards}
                </div>
              </div>
            </details>"#,
            uid = uid,
            bundle_count = DELIVERABLE_ITEM_BUNDLES.len(),
            cards = cards,
        )
    } else {
        String::new()
    };

    let present_user_field = if users.is_empty() {
        "<input id=\"present_user_id\" name=\"user_id\" type=\"number\" placeholder=\"Create an account first\" required>".to_string()
    } else {
        let mut opts = String::new();
        for u in &users {
            let sel = if selected_uid == Some(u.user_id) {
                " selected"
            } else {
                ""
            };
            opts.push_str(&format!(
                "<option value=\"{uid}\"{sel}>#{uid} - {name} (Rank {rank})</option>",
                uid = u.user_id,
                sel = sel,
                name = escape_html(&u.name),
                rank = u.rank,
            ));
        }
        format!(
            "<select id=\"present_user_id\" name=\"user_id\" required>{}</select>",
            opts
        )
    };

    let initial_rule_hint = active_doc.id_rule.to_string();
    let initial_is_scalar = active_doc.is_scalar_currency();

    let mut banner_html = String::new();
    let mut properties_panel_html =
        "<div class=\"empty-state\">Select or create an account to edit profile and currency properties.</div>".to_string();
    let mut pass_panel_html =
        "<div class=\"empty-state\">Select or create an account to manage All Stars Pass membership.</div>".to_string();
    let mut presents_list_html = String::new();
    let mut moderation_panel_html =
        "<div class=\"empty-state\">Select an account to apply bans, warnings, or session kicks.</div>".to_string();
    let mut devices_panel_html =
        "<div class=\"empty-state\">Select an account to inspect recorded devices and IP addresses.</div>".to_string();
    let mut pending_presents_count: usize = 0;
    let mut devices_count: usize = 0;
    let mut pass_tab_badge = String::new();

    if let Some(sel_uid) = selected_uid
        && let Ok(Some((model, _panels))) = state.userdata.load_user_model(sel_uid)
    {
        let st = &model.user_status;
        let inv_count = state
            .userdata
            .list_contents(sel_uid)
            .map(|m| m.len())
            .unwrap_or(0);
        let presents = state.userdata.list_presents(sel_uid).unwrap_or_default();
        pending_presents_count = presents.len();
        let active_ban = state
            .userdata
            .active_full_ban_for_user(sel_uid)
            .unwrap_or(None);
        let user_devices = state
            .userdata
            .list_user_devices(sel_uid, 20)
            .unwrap_or_default();
        devices_count = user_devices.len();

        let sub_history = state.userdata.get_subscription_history(sel_uid).ok().flatten();
        let sub_summary = SubscriptionSummary::from_model_and_history(
            &model,
            sub_history.as_ref(),
            Utc::now().timestamp(),
        );
        let sub_has_data = sub_summary.has_membership_data();

        let status_pill = if active_ban.is_some() {
            "<span class=\"tag-err\">Suspended</span>"
        } else {
            "<span class=\"tag-ok\">Active</span>"
        };
        let banner_pass_pill = if sub_summary.active {
            pass_tab_badge = format!(
                " <span class=\"tab-count\">{}m</span>",
                sub_summary.continue_count
            );
            format!(
                "<span class=\"tag-ok\">Pass: {} ({}m)</span>",
                escape_html(&sub_summary.tier_name),
                sub_summary.continue_count
            )
        } else {
            "<span class=\"tag-neutral\">Pass: Inactive</span>".to_string()
        };

        banner_html = format!(
            r#"<section class="account-banner" aria-label="Selected account summary">
    <div class="account-banner-top">
      <div class="account-banner-id">
        <span class="account-banner-name">{name}</span>
        <code>#{sel_uid}</code>
        {status_pill}
        <span class="tag-neutral">Rank {rank}</span>
        {banner_pass_pill}
      </div>
      <div class="actions-cell">
        <a class="btn btn-sm" href="/webui/user/export/{sel_uid}">Export JSON</a>
      </div>
    </div>
    <div class="stat-grid">
      <div class="stat"><div class="stat-label">Owned Cards</div><div class="stat-value">{owned_cards}</div></div>
      <div class="stat"><div class="stat-label">Unlocked Costumes</div><div class="stat-value">{owned_suits}</div></div>
      <div class="stat"><div class="stat-label">Inventory Stacks</div><div class="stat-value">{inv_count}</div></div>
      <div class="stat"><div class="stat-label">Pending Presents</div><div class="stat-value">{present_count}</div></div>
    </div>
  </section>"#,
            name = escape_html(&st.name.dot_under_text),
            sel_uid = sel_uid,
            status_pill = status_pill,
            rank = st.rank,
            banner_pass_pill = banner_pass_pill,
            owned_cards = format_commas(model.user_card_by_card_id.len() as i32),
            owned_suits = format_commas(model.user_suit_by_suit_id.len() as i32),
            inv_count = format_commas(inv_count as i32),
            present_count = format_commas(presents.len() as i32),
        );

        let has_transfer_code = state
            .userdata
            .has_transfer_password(sel_uid)
            .unwrap_or(false);
        let transfer_badge = if has_transfer_code {
            "<span class=\"tag-ok\">Active</span>"
        } else {
            "<span class=\"tag-warn\">Not set</span>"
        };
        let sub_badge = if sub_summary.active {
            format!(
                "<span class=\"tag-ok\">Active | {} ({}m)</span>",
                escape_html(&sub_summary.tier_name),
                sub_summary.continue_count
            )
        } else {
            "<span class=\"tag-neutral\">Inactive</span>".to_string()
        };
        let sub_joined = if sub_summary.start_date > 0 {
            escape_html(&format_unix_utc(sub_summary.start_date))
        } else {
            "-".to_string()
        };
        let sub_expires = if sub_summary.active && sub_summary.is_auto_renew {
            "Auto-Renew".to_string()
        } else if sub_summary.expire_date > 0 {
            escape_html(&format_unix_utc(sub_summary.expire_date))
        } else {
            "-".to_string()
        };
        let sub_status_body = if sub_summary.active {
            format!(
                r#"<div class="stat-grid" style="margin-bottom:0.9rem">
      <div class="stat"><div class="stat-label">Tier &amp; Length</div><div class="stat-value">{sub_tier} ({sub_months}m)</div></div>
      <div class="stat"><div class="stat-label">Member Coins</div><div class="stat-value">{sub_coins_fmt}</div></div>
      <div class="stat"><div class="stat-label">Joined</div><div class="stat-value">{sub_joined}</div></div>
      <div class="stat"><div class="stat-label">Expiration</div><div class="stat-value">{sub_expires}</div></div>
    </div>"#,
                sub_tier = escape_html(&sub_summary.tier_name),
                sub_months = sub_summary.continue_count,
                sub_coins_fmt = format_commas(sub_summary.subscription_coin),
                sub_joined = sub_joined,
                sub_expires = sub_expires,
            )
        } else if sub_has_data {
            format!(
                r#"<div class="notice notice-warn" role="status">
      Stale pass record remains (<strong>{sub_tier} ({sub_months}m)</strong>, joined {sub_joined}). Member Coins: <strong>{sub_coins_fmt}</strong>. Click <strong>Revoke &amp; Reset</strong> below to clear it completely, or set a new month count to reactivate.
    </div>"#,
                sub_tier = escape_html(&sub_summary.tier_name),
                sub_months = sub_summary.continue_count,
                sub_joined = sub_joined,
                sub_coins_fmt = format_commas(sub_summary.subscription_coin),
            )
        } else {
            format!(
                r#"<div class="empty-state" style="margin-bottom:0.9rem;text-align:left">
      No active All Stars Pass for <code>#{sel_uid}</code>. Member Coins: <strong>{sub_coins_fmt}</strong>. Set an activated month count below or extend by 1 month to activate.
    </div>"#,
                sel_uid = sel_uid,
                sub_coins_fmt = format_commas(sub_summary.subscription_coin),
            )
        };
        let sub_default_months = if sub_summary.continue_count > 0 {
            sub_summary.continue_count
        } else {
            1
        };
        let sub_revoke_disabled = if sub_has_data { "" } else { " disabled" };

        pass_panel_html = format!(
            r#"<section class="panel" aria-labelledby="membership-card-heading">
    <div class="panel-head">
      <h2 id="membership-card-heading">All Stars Pass (#{sel_uid})</h2>
      {sub_badge}
    </div>
    {sub_status_body}
    <form method="post" action="/webui/user/subscription/set_tier" aria-labelledby="pass-months-heading">
      <input type="hidden" name="user_id" value="{sel_uid}">
      <div id="pass-months-heading" class="form-section-title">Tweak Activated Months</div>
      <div class="pass-tweak-bar">
        <div class="field">
          <label for="sub_months">Activated months (0 to 120)</label>
          <input id="sub_months" name="months" type="number" min="0" max="120" value="{sub_default_months}" required>
        </div>
        <span id="sub-tier-preview" class="tag-ok" aria-live="polite">Bronze (1m)</span>
        <button type="submit" class="btn btn-primary">Apply Months</button>
      </div>
      <div class="tier-preset-row" aria-label="Quick tier presets">
        <button type="button" class="btn btn-sm" data-pass-months="1">1m Bronze</button>
        <button type="button" class="btn btn-sm" data-pass-months="2">2m Silver</button>
        <button type="button" class="btn btn-sm" data-pass-months="6">6m Gold</button>
        <button type="button" class="btn btn-sm" data-pass-months="12">12m Platinum</button>
        <button type="button" class="btn btn-sm" data-pass-months="18">18m Diamond</button>
        <button type="button" class="btn btn-sm" data-pass-months="24">24m Star</button>
        <button type="button" class="btn btn-sm" data-pass-months="30">30m Rainbow</button>
      </div>
      <p class="field-help" style="margin:0.55rem 0 0">Enter any count from 1 to 120 to set the Membership Card tier directly, or enter 0 to revoke and wipe all pass history.</p>
    </form>
    <div class="pass-actions-divider">
      <div class="btn-row" style="margin-top:0">
        <form method="post" action="/webui/user/subscription/extend" class="inline-form">
          <input type="hidden" name="user_id" value="{sel_uid}">
          <input type="hidden" name="months" value="1">
          <button type="submit" class="btn">+1 Month (+Veteran Bonuses)</button>
        </form>
        <form method="post" action="/webui/user/subscription/revoke" class="inline-form" data-confirm="Revoke All Stars Pass for #{sel_uid} and clear tier, months, and join/expiry dates?">
          <input type="hidden" name="user_id" value="{sel_uid}">
          <button type="submit" class="btn btn-danger"{sub_revoke_disabled}>Revoke &amp; Reset</button>
        </form>
      </div>
    </div>
  </section>"#,
            sel_uid = sel_uid,
            sub_badge = sub_badge,
            sub_status_body = sub_status_body,
            sub_default_months = sub_default_months,
            sub_revoke_disabled = sub_revoke_disabled,
        );

        properties_panel_html = format!(
            r#"<section class="panel" aria-labelledby="edit-props-heading">
    <div class="panel-head">
      <h2 id="edit-props-heading">Account Properties (#{sel_uid})</h2>
    </div>
    <form method="post" action="/webui/user/edit_properties" aria-labelledby="edit-props-heading">
      <input type="hidden" name="user_id" value="{sel_uid}">
      <div class="form-section-title">Identity &amp; Progression</div>
      <div class="form-grid">
        <div class="field">
          <label for="prop_name">Player name (1-10 chars)</label>
          <input id="prop_name" name="name" maxlength="10" value="{name}" required>
        </div>
        <div class="field">
          <label for="prop_nickname">Nickname (1-10 chars)</label>
          <input id="prop_nickname" name="nickname" maxlength="10" value="{nickname}" required>
        </div>
        <div class="field field-wide">
          <label for="prop_message">Profile bio (max 60 chars)</label>
          <input id="prop_message" name="message" maxlength="60" value="{message}">
        </div>
        <div class="field">
          <label for="prop_rank">Player rank (1-{max_rank})</label>
          <input id="prop_rank" name="rank" type="number" min="1" max="{max_rank}" value="{rank}" required>
          <span class="field-help">Syncs EXP and max friends from masterdata user_ranks.</span>
        </div>
        <div class="field">
          <label for="prop_tutorial">Tutorial phase (1-99)</label>
          <input id="prop_tutorial" name="tutorial_phase" type="number" min="1" max="99" value="{tutorial_phase}" required>
          <span class="field-help">Set to 99 to mark the tutorial complete and skip to Home.</span>
        </div>
      </div>
      <div class="form-section-divider">
        <div class="form-section-title">Currencies &amp; Stamina</div>
        <div class="form-grid">
          <div class="field">
            <label for="prop_gems">Free Star Gems</label>
            <input id="prop_gems" name="free_sns_coin" type="number" min="0" value="{gems}" required>
          </div>
          <div class="field">
            <label for="prop_gold">Gold</label>
            <input id="prop_gold" name="game_money" type="number" min="0" value="{gold}" required>
          </div>
          <div class="field">
            <label for="prop_card_exp">Card EXP</label>
            <input id="prop_card_exp" name="card_exp" type="number" min="0" value="{card_exp}" required>
          </div>
          <div class="field">
            <label for="prop_sub_coin">Member Coins</label>
            <input id="prop_sub_coin" name="subscription_coin" type="number" min="0" value="{sub_coin}" required>
            <span class="field-help">Currency used in the Member Coin shop.</span>
          </div>
          <div class="field">
            <label for="prop_lp">Bonus LP</label>
            <input id="prop_lp" name="live_point_broken" type="number" min="0" value="{lp_broken}" required>
            <span class="field-help">Extra LP stored above natural stamina cap.</span>
          </div>
          <div class="field">
            <label for="prop_ap">Training AP</label>
            <input id="prop_ap" name="activity_point_count" type="number" min="0" value="{ap_count}" required>
            <span class="field-help">Available training attempts.</span>
          </div>
        </div>
      </div>
      <div class="btn-row">
        <button type="submit" name="quick_action" value="save" class="btn btn-primary">Save Properties</button>
        <button type="submit" name="quick_action" value="complete_tutorial" class="btn">Complete Tutorial (99)</button>
        <button type="submit" name="quick_action" value="refill_stamina" class="btn">Refill LP &amp; AP</button>
      </div>
    </form>
  </section>

  <details class="disclosure">
    <summary id="transfer-code-heading">
      <span class="summary-title">Transfer Code (Multi-Device Play)</span>
      <span class="summary-meta">ID <code>{sel_uid}</code> {transfer_badge}</span>
    </summary>
    <div class="disclosure-body">
      <p class="muted" style="margin-top:0">
        Use <strong>Transfer ID</strong> <code>{sel_uid}</code> and a transfer password below via <strong>Title Screen -&gt; Menu -&gt; Data Link -&gt; Transfer ID</strong>.
      </p>
      <form method="post" action="/webui/user/set_transfer_code" aria-labelledby="transfer-code-heading">
        <input type="hidden" name="user_id" value="{sel_uid}">
        <div class="form-grid">
          <div class="field field-wide">
            <label for="existing_transfer_password">New transfer password (4-32 characters, no spaces)</label>
            <input id="existing_transfer_password" name="transfer_password" type="text" minlength="4" maxlength="32" autocomplete="off" placeholder="Type a code or click Generate Random Code">
            <span class="field-help">Stored as an Argon2id hash in <code>userdata.db</code>.</span>
          </div>
        </div>
        <div class="btn-row">
          <button type="submit" name="quick_action" value="save" class="btn btn-primary">Save Transfer Code</button>
          <button type="submit" name="quick_action" value="generate" class="btn" formnovalidate>Generate Random Code</button>
        </div>
      </form>
    </div>
  </details>"#,
            sel_uid = sel_uid,
            transfer_badge = transfer_badge,
            name = escape_html(&st.name.dot_under_text),
            nickname = escape_html(&st.nickname.dot_under_text),
            message = escape_html(&st.message.dot_under_text),
            max_rank = max_rank,
            rank = st.rank,
            gems = st.free_sns_coin,
            gold = st.game_money,
            card_exp = st.card_exp,
            sub_coin = st.subscription_coin,
            lp_broken = st.live_point_broken,
            ap_count = st.activity_point_count,
            tutorial_phase = st.tutorial_phase,
        );

        let presents_table = if presents.is_empty() {
            "<div class=\"empty-state\">No pending presents in <code>u_present</code> for this account.</div>".to_string()
        } else {
            let mut p_rows = String::new();
            for p in &presents {
                p_rows.push_str(&format!(
                    "<tr><td class=\"num\">#{}</td><td><code>{}</code> {}</td><td class=\"num\"><code>{}</code></td><td class=\"num\">{}</td><td>{}</td><td class=\"num\">{}</td></tr>",
                    p.present_id,
                    p.content_type,
                    escape_html(content_type_label(p.content_type)),
                    p.content_id,
                    format_commas(p.content_amount),
                    escape_html(&p.title),
                    escape_html(&format_utc_timestamp(p.expired_at)),
                ));
            }
            format!(
                "<div class=\"table-wrap\" tabindex=\"0\" role=\"region\" aria-labelledby=\"presents-list-heading\"><table><thead><tr><th>Present ID</th><th>Content Type</th><th>Content ID</th><th>Amount</th><th>Title</th><th>Expires</th></tr></thead><tbody>{}</tbody></table></div>",
                p_rows
            )
        };
        presents_list_html = format!(
            r#"<section class="panel" aria-labelledby="presents-list-heading">
    <div class="panel-head">
      <h2 id="presents-list-heading">Pending Presents for #{sel_uid}</h2>
      <span class="tag-neutral">{present_count} queued</span>
    </div>
    {presents_table}
  </section>"#,
            sel_uid = sel_uid,
            present_count = format_commas(presents.len() as i32),
            presents_table = presents_table,
        );

        let active_ban_html = match active_ban {
            Some(ban) => format!(
                r#"    <div class="notice notice-err" role="alert">
      <div style="display:flex;flex-wrap:wrap;justify-content:space-between;align-items:center;gap:0.5rem">
        <strong>Active Account Suspension (Ban #{ban_id})</strong>
        <span class="tag-err">BANNED</span>
      </div>
      <dl class="ban-meta">
        <div><dt>Title</dt><dd>{title}</dd></div>
        <div><dt>Reason</dt><dd>{reason}</dd></div>
        <div><dt>Expires</dt><dd>{expiry}</dd></div>
        <div><dt>Issued By</dt><dd><code>{actor}</code> ({created_at})</dd></div>
      </dl>
    </div>
    <div class="subpanel">
      <h3 id="unban-account-heading">Unban Account</h3>
      <form method="post" action="/webui/user/unban" aria-labelledby="unban-account-heading">
        <input type="hidden" name="user_id" value="{sel_uid}">
        <div class="form-grid">
          <div class="field field-wide">
            <label for="revoke_reason">Revoke reason (optional)</label>
            <input id="revoke_reason" name="revoke_reason" maxlength="300" placeholder="Appeal accepted, hold lifted, etc.">
          </div>
        </div>
        <div class="btn-row">
          <button type="submit" class="btn btn-primary">Unban Account</button>
        </div>
      </form>
    </div>"#,
                ban_id = ban.ban_id,
                title = escape_html(&ban.title),
                reason = escape_html(&ban.reason),
                expiry = escape_html(&ban.format_expiry_utc()),
                actor = escape_html(&ban.created_by),
                created_at = escape_html(&format_unix_utc(ban.created_at)),
                sel_uid = sel_uid,
            ),
            None => "<div class=\"notice notice-ok\" role=\"status\"><strong>Account status:</strong> Active. No full suspension is currently active on this account.</div>".to_string(),
        };

        moderation_panel_html = format!(
            r#"<section class="panel" aria-labelledby="moderation-heading">
    <div class="panel-head">
      <h2 id="moderation-heading">Moderation &amp; Session Enforcement (#{sel_uid})</h2>
      <a class="btn btn-sm" href="/webui/moderation/">Open Moderation Console</a>
    </div>
    {active_ban_html}
    <div class="subpanel">
      <h3 id="ban-account-heading">Ban / Warn Account</h3>
      <form method="post" action="/webui/user/ban" aria-labelledby="ban-account-heading">
        <input type="hidden" name="user_id" value="{sel_uid}">
        <div class="form-grid">
          <div class="field">
            <label for="ban_kind">Action type</label>
            <select id="ban_kind" name="ban_kind" required>
              <option value="full">Full suspension (HTTP 403 Caution popup)</option>
              <option value="warning">In-game warning notice</option>
            </select>
          </div>
          <div class="field">
            <label for="ban_duration">Duration</label>
            <select id="ban_duration" name="duration" required>
              {duration_options}
            </select>
          </div>
          <div class="field field-wide">
            <label for="ban_title">Notice title</label>
            <input id="ban_title" name="title" maxlength="120" value="Account Suspended" aria-describedby="ban-title-help">
            <span id="ban-title-help" class="field-help">Displayed as the caution dialog title in the game client.</span>
          </div>
          <div class="field field-wide">
            <label for="ban_reason">Reason (required)</label>
            <input id="ban_reason" name="reason" maxlength="500" placeholder="Reason shown to the player in-game" required>
          </div>
        </div>
        <div class="btn-row">
          <button type="submit" class="btn btn-danger">Apply Ban / Warning</button>
        </div>
      </form>
    </div>

    <details class="disclosure disclosure-nested">
      <summary id="kick-session-heading">
        <span class="summary-title">Kick Active Session</span>
        <span class="summary-meta">Rotate session_key</span>
      </summary>
      <div class="disclosure-body">
        <p class="muted" style="margin-top:0">Rotates <code>session_key</code> without banning the account, forcing the active game client to reconnect on its next RPC.</p>
        <form method="post" action="/webui/user/kick" aria-labelledby="kick-session-heading">
          <input type="hidden" name="user_id" value="{sel_uid}">
          <div class="form-grid">
            <div class="field field-wide">
              <label for="kick_reason">Reason (optional)</label>
              <input id="kick_reason" name="reason" maxlength="300" placeholder="Force reconnect or session refresh">
            </div>
          </div>
          <div class="btn-row">
            <button type="submit" class="btn">Kick Active Session</button>
          </div>
        </form>
      </div>
    </details>
  </section>"#,
            sel_uid = sel_uid,
            active_ban_html = active_ban_html,
            duration_options = DURATION_SELECT_OPTIONS,
        );

        let devices_table = if user_devices.is_empty() {
            "<div class=\"empty-state\">No recent devices or IPs recorded in <code>u_user_device_history</code> for this account.</div>".to_string()
        } else {
            let mut d_rows = String::new();
            for d in &user_devices {
                let ip_trimmed = d.last_ip.trim();
                let is_loopback = !ip_trimmed.is_empty() && is_loopback_target(ip_trimmed);
                let ip_cell = if ip_trimmed.is_empty() {
                    "<span class=\"muted\">-</span>".to_string()
                } else if is_loopback {
                    format!(
                        "<code>{}</code> <span class=\"tag-skip\">Loopback</span>",
                        escape_html(ip_trimmed)
                    )
                } else {
                    format!("<code>{}</code>", escape_html(ip_trimmed))
                };
                let dev_name = if d.device_name.trim().is_empty() {
                    "-".to_string()
                } else {
                    escape_html(d.device_name.trim())
                };
                let resemara_full = d.resemara_id.trim();
                let resemara_cell = if resemara_full.is_empty() {
                    "<span class=\"muted\">-</span>".to_string()
                } else {
                    format!(
                        "<code title=\"{}\">{}</code>",
                        escape_html(resemara_full),
                        escape_html(&truncate_identifier(resemara_full, 18))
                    )
                };
                let token_full = d.device_token.trim();
                let token_cell = if token_full.is_empty() {
                    "<span class=\"muted\">-</span>".to_string()
                } else {
                    format!(
                        "<code title=\"{}\">{}</code>",
                        escape_html(token_full),
                        escape_html(&truncate_identifier(token_full, 18))
                    )
                };
                let action_cell = if ip_trimmed.is_empty() {
                    "<span class=\"muted\">No IP</span>".to_string()
                } else if is_loopback {
                    "<span class=\"tag-neutral\">Loopback protected</span>".to_string()
                } else {
                    let ip_esc = escape_html(ip_trimmed);
                    let default_reason =
                        format!("Banned IP from account #{} device history", sel_uid);
                    format!(
                        "<form method=\"post\" action=\"/webui/moderation/ban_identifier\" class=\"inline-form\" data-confirm=\"Ban IP {ip} permanently? You can revoke it later on the Moderation page.\"><input type=\"hidden\" name=\"target_type\" value=\"ip\"><input type=\"hidden\" name=\"target_value\" value=\"{ip}\"><input type=\"hidden\" name=\"duration\" value=\"permanent\"><input type=\"hidden\" name=\"title\" value=\"Access Restricted\"><input type=\"hidden\" name=\"reason\" value=\"{reason}\"><input type=\"hidden\" name=\"return_uid\" value=\"{uid}\"><button type=\"submit\" class=\"btn btn-sm btn-danger\">Ban IP</button></form>",
                        ip = ip_esc,
                        reason = escape_html(&default_reason),
                        uid = sel_uid,
                    )
                };
                d_rows.push_str(&format!(
                    "<tr><td>{ip}</td><td>{dev}</td><td>{resemara}</td><td>{token}</td><td class=\"num\">{seen}</td><td>{action}</td></tr>",
                    ip = ip_cell,
                    dev = dev_name,
                    resemara = resemara_cell,
                    token = token_cell,
                    seen = escape_html(&format_unix_utc(d.last_seen_at)),
                    action = action_cell,
                ));
            }
            format!(
                "<div class=\"table-wrap\" tabindex=\"0\" role=\"region\" aria-labelledby=\"devices-heading\"><table><thead><tr><th>IP Address</th><th>Device Name</th><th>Resemara ID</th><th>Device Token</th><th>Last Seen</th><th>Action</th></tr></thead><tbody>{}</tbody></table></div>",
                d_rows
            )
        };
        devices_panel_html = format!(
            r#"<section class="panel" aria-labelledby="devices-heading">
    <div class="panel-head">
      <h2 id="devices-heading">Recent Devices &amp; IPs (#{sel_uid})</h2>
      <span class="tag-neutral">{device_count} recorded</span>
    </div>
    {devices_table}
  </section>"#,
            sel_uid = sel_uid,
            device_count = format_commas(user_devices.len() as i32),
            devices_table = devices_table,
        );
    }

    let tx_q_raw = query.tx_q.as_deref().unwrap_or("").trim();
    let tx_scope_all = query.tx_scope.as_deref() == Some("all") || selected_uid.is_none();
    let all_tx_total = state.userdata.billing_receipt_count().unwrap_or(0);
    let account_tx_list = selected_uid
        .and_then(|uid| state.userdata.list_user_billing_receipts(uid, 100).ok())
        .unwrap_or_default();
    let account_tx_count = account_tx_list.len();
    let tx_rows_data = if tx_scope_all {
        state
            .userdata
            .list_recent_billing_receipts(
                if tx_q_raw.is_empty() {
                    None
                } else {
                    Some(tx_q_raw)
                },
                150,
            )
            .unwrap_or_default()
    } else if tx_q_raw.is_empty() {
        account_tx_list.clone()
    } else {
        let needle = tx_q_raw.to_ascii_lowercase();
        account_tx_list
            .iter()
            .filter(|r| {
                r.order_id.to_ascii_lowercase().contains(&needle)
                    || r.sku.to_ascii_lowercase().contains(&needle)
                    || r.title.to_ascii_lowercase().contains(&needle)
                    || r.item_type.to_ascii_lowercase().contains(&needle)
                    || r.user_id.to_string().contains(&needle)
            })
            .cloned()
            .collect()
    };
    let tx_table_html = if tx_rows_data.is_empty() {
        if tx_q_raw.is_empty() {
            "<div class=\"empty-state\">No IAP transactions recorded yet. Purchases made via the in-game Shop or Private Exchange appear here with their <code>ELK-...</code> transaction ID.</div>".to_string()
        } else {
            "<div class=\"empty-state\">No transactions matched your search filter. Try clearing the search or switching scope to <strong>All accounts</strong>.</div>".to_string()
        }
    } else {
        let mut t_rows = String::new();
        for r in &tx_rows_data {
            let status_badge = if r.is_finalized() {
                format!("<span class=\"tag-ok\">{}</span>", escape_html(r.status_label()))
            } else {
                format!("<span class=\"tag-skip\">{}</span>", escape_html(r.status_label()))
            };
            let item_kind = if r.item_type.eq_ignore_ascii_case("subs") {
                "Subscription"
            } else {
                "In-App"
            };
            let deliveries = r.deliveries();
            let deliveries_cell = if deliveries.is_empty() {
                "<span class=\"muted\">-</span>".to_string()
            } else {
                escape_html(&deliveries.join(", "))
            };
            let oid_esc = escape_html(&r.order_id);
            t_rows.push_str(&format!(
                "<tr>\
                   <td><div style=\"display:flex;align-items:center;gap:0.4rem;flex-wrap:wrap\"><code>{oid}</code><button type=\"button\" class=\"btn btn-sm tx-copy-btn\" data-copy-tx=\"{oid}\">Copy</button></div></td>\
                   <td><a href=\"/webui/user/?uid={uid}&amp;tab=transactions\"><code>#{uid}</code></a></td>\
                   <td><strong>{title}</strong><div class=\"muted\" style=\"font-size:0.8rem\"><code>{sku}</code> <span class=\"tag-neutral\">{kind}</span></div></td>\
                   <td class=\"num\"><strong>{paid} {curr}</strong><div class=\"muted\" style=\"font-size:0.8rem\">Bal: {bal}</div></td>\
                   <td>{deliv}</td>\
                   <td>{status}</td>\
                   <td class=\"num\">{created}</td>\
                 </tr>",
                oid = oid_esc,
                uid = r.user_id,
                title = escape_html(&r.title),
                sku = escape_html(&r.sku),
                kind = item_kind,
                paid = format_commas(r.payment_amount),
                curr = escape_html(r.currency_label()),
                bal = format_commas(r.remaining_balance),
                deliv = deliveries_cell,
                status = status_badge,
                created = escape_html(&format_unix_utc(r.created_at)),
            ));
        }
        format!(
            "<div class=\"table-wrap\" tabindex=\"0\" role=\"region\" aria-labelledby=\"tx-heading\"><table><thead><tr><th>Transaction ID</th><th>Account</th><th>Item &amp; SKU</th><th class=\"num\">Paid &amp; Balance</th><th>Delivered</th><th>Status</th><th class=\"num\">Time (UTC)</th></tr></thead><tbody>{}</tbody></table></div>",
            t_rows
        )
    };
    let tx_uid_hidden = selected_uid
        .map(|uid| format!("<input type=\"hidden\" name=\"uid\" value=\"{uid}\">"))
        .unwrap_or_default();
    let tx_scope_options = if let Some(uid) = selected_uid {
        format!(
            "<option value=\"account\"{acc_sel}>Account #{uid} ({acc_cnt})</option><option value=\"all\"{all_sel}>All accounts ({all_cnt})</option>",
            uid = uid,
            acc_sel = if !tx_scope_all { " selected" } else { "" },
            acc_cnt = format_commas(account_tx_count as i32),
            all_sel = if tx_scope_all { " selected" } else { "" },
            all_cnt = format_commas(all_tx_total as i32),
        )
    } else {
        format!(
            "<option value=\"all\" selected>All accounts ({})</option>",
            format_commas(all_tx_total as i32)
        )
    };
    let tx_clear_link = if !tx_q_raw.is_empty() || (tx_scope_all && selected_uid.is_some()) {
        let base = selected_uid
            .map(|uid| format!("/webui/user/?uid={uid}&amp;tab=transactions"))
            .unwrap_or_else(|| "/webui/user/?tab=transactions".to_string());
        format!("<a class=\"btn\" href=\"{base}\">Reset</a>")
    } else {
        String::new()
    };
    let transactions_panel_html = format!(
        r#"<section class="panel" aria-labelledby="tx-heading">
    <div class="panel-head">
      <h2 id="tx-heading">IAP &amp; Private Exchange History</h2>
      <span class="tag-neutral">{shown} shown / {total} total</span>
    </div>
    <p class="muted" style="margin-top:0">Look up any receipt from <code>u_billing_receipts</code> by Transaction ID (<code>ELK-...</code>), SKU, item title, or account ID.</p>
    <form method="get" action="/webui/user/" style="margin-bottom:0.9rem">
      {tx_uid_hidden}
      <input type="hidden" name="tab" value="transactions">
      <div style="display:flex;flex-wrap:wrap;gap:0.5rem;align-items:center">
        <input id="tx_q" name="tx_q" type="search" value="{tx_q_val}" placeholder="Search Transaction ID (ELK-...), SKU, item title, or account ID..." style="flex:1 1 260px">
        <select id="tx_scope" name="tx_scope" style="flex:0 1 210px" aria-label="Transaction lookup scope">
          {tx_scope_options}
        </select>
        <button type="submit" class="btn btn-primary">Search</button>
        {tx_clear_link}
      </div>
    </form>
    {tx_table_html}
  </section>"#,
        shown = format_commas(tx_rows_data.len() as i32),
        total = format_commas(all_tx_total as i32),
        tx_uid_hidden = tx_uid_hidden,
        tx_q_val = escape_html(tx_q_raw),
        tx_scope_options = tx_scope_options,
        tx_clear_link = tx_clear_link,
        tx_table_html = tx_table_html,
    );
    let tx_tab_count = if selected_uid.is_some() {
        account_tx_count
    } else {
        all_tx_total as usize
    };

    let tab_attrs = |key: &str| -> (&'static str, &'static str, &'static str, &'static str) {
        if active_tab == key {
            ("true", "0", " focusgroupstart", "")
        } else {
            ("false", "-1", "", " hidden=\"until-found\"")
        }
    };
    let (p_aria, p_ti, p_fg, p_hid) = tab_attrs("properties");
    let (pa_aria, pa_ti, pa_fg, pa_hid) = tab_attrs("pass");
    let (pr_aria, pr_ti, pr_fg, pr_hid) = tab_attrs("present");
    let (tx_aria, tx_ti, tx_fg, tx_hid) = tab_attrs("transactions");
    let (m_aria, m_ti, m_fg, m_hid) = tab_attrs("moderation");
    let (d_aria, d_ti, d_fg, d_hid) = tab_attrs("devices");
    let create_open_attr = if create_open { " open" } else { "" };

    let main_html = format!(
        r#"  <div class="page-head">
    <div class="page-head-text">
      <h1>Accounts</h1>
      <p class="lead">Select an account to edit profile and currencies, manage All Stars Pass, send presents, or moderate access.</p>
    </div>
  </div>
  {notice_html}

  <section class="panel" aria-labelledby="accounts-heading">
    <div class="panel-head">
      <h2 id="accounts-heading">Stored Accounts ({count})</h2>
      <span class="muted">Select an account to load its workspace below</span>
    </div>
    {users_section}
    <details class="disclosure disclosure-nested"{create_open_attr}>
      <summary id="create-heading">
        <span class="summary-title">Create New Account</span>
        <span class="summary-meta">Requires transfer password</span>
      </summary>
      <div class="disclosure-body">
        <form method="post" action="/webui/user/create" aria-labelledby="create-heading">
          <div class="form-grid">
            <div class="field field-wide">
              <label for="create_transfer_password">Transfer password (4-32 characters, no spaces)</label>
              <div style="display:flex;gap:0.5rem;flex-wrap:wrap">
                <input id="create_transfer_password" name="password" type="text" minlength="4" maxlength="32" autocomplete="off" placeholder="Enter a transfer password or click Generate Code" style="flex:1;min-width:220px" required>
                <button type="button" class="btn" onclick="(function(){{const a='ABCDEFGHJKLMNPQRSTUVWXYZ23456789';let s='';const b=new Uint8Array(12);(window.crypto&&window.crypto.getRandomValues)?window.crypto.getRandomValues(b):b.forEach((_,i)=>b[i]=Math.floor(Math.random()*256));for(let i=0;i<12;i++)s+=a[b[i]%a.length];document.getElementById('create_transfer_password').value=s;}})()">Generate Code</button>
              </div>
              <span class="field-help">Save this password with the 9-digit Transfer ID shown after creation to sign in via Title Screen -&gt; Menu -&gt; Data Link -&gt; Transfer ID.</span>
            </div>
          </div>
          <div class="btn-row">
            <button type="submit" class="btn btn-primary">Create Account</button>
          </div>
        </form>
      </div>
    </details>
  </section>

  {banner_html}

  <div class="tabs-wrap" data-tabs>
    <div class="tablist" role="tablist" aria-label="Selected account workspace" focusgroup="tablist nomemory">
      <button type="button" class="tab-btn" role="tab" id="tab-properties" data-tab-key="properties" aria-controls="panel-properties" aria-selected="{p_aria}" tabindex="{p_ti}"{p_fg}>Profile</button>
      <button type="button" class="tab-btn" role="tab" id="tab-pass" data-tab-key="pass" aria-controls="panel-pass" aria-selected="{pa_aria}" tabindex="{pa_ti}"{pa_fg}>All Stars Pass{pass_tab_badge}</button>
      <button type="button" class="tab-btn" role="tab" id="tab-present" data-tab-key="present" aria-controls="panel-present" aria-selected="{pr_aria}" tabindex="{pr_ti}"{pr_fg}>Present Box <span class="tab-count">{pending_presents_count}</span></button>
      <button type="button" class="tab-btn" role="tab" id="tab-transactions" data-tab-key="transactions" aria-controls="panel-transactions" aria-selected="{tx_aria}" tabindex="{tx_ti}"{tx_fg}>Transactions <span class="tab-count">{tx_tab_count}</span></button>
      <button type="button" class="tab-btn" role="tab" id="tab-moderation" data-tab-key="moderation" aria-controls="panel-moderation" aria-selected="{m_aria}" tabindex="{m_ti}"{m_fg}>Moderation</button>
      <button type="button" class="tab-btn" role="tab" id="tab-devices" data-tab-key="devices" aria-controls="panel-devices" aria-selected="{d_aria}" tabindex="{d_ti}"{d_fg}>Devices &amp; IPs <span class="tab-count">{devices_count}</span></button>
    </div>

    <div role="tabpanel" id="panel-properties" aria-labelledby="tab-properties"{p_hid}>
      <div class="tabpanel-inner">
        {properties_panel_html}
      </div>
    </div>

    <div role="tabpanel" id="panel-pass" aria-labelledby="tab-pass"{pa_hid}>
      <div class="tabpanel-inner">
        {pass_panel_html}
      </div>
    </div>

    <div role="tabpanel" id="panel-present" aria-labelledby="tab-present"{pr_hid}>
      <div class="tabpanel-inner">
        <section class="panel" aria-labelledby="present-heading">
          <div class="panel-head">
            <h2 id="present-heading">Send Present Box Item</h2>
            <a class="btn btn-sm" href="/webui/help/?tab=presets">Browse Presets &amp; 910 Cards</a>
          </div>
          {prefill_notice}
          <form method="post" action="/webui/user/add_present">
            <div class="form-grid">
              <div class="field field-wide">
                <label for="present_preset_filter">Search verified item presets ({preset_total} items)</label>
                <input id="present_preset_filter" type="search" autocomplete="off" placeholder="Search by item name, member, macaron color, category, or ID (e.g. Eli, 8002, Red Macaron)...">
                <span id="present_preset_count" class="field-help">{preset_total} presets available</span>
              </div>
              <div class="field field-wide">
                <label for="present_preset">Verified item preset (auto-fills fields below)</label>
                <select id="present_preset">
                  {preset_options}
                </select>
              </div>
              <div class="field">
                <label for="present_user_id">Target account</label>
                {present_user_field}
              </div>
              <div class="field">
                <label for="content_type">Item category (27 active types)</label>
                <select id="content_type" name="content_type" required>
                  {content_type_options}
                </select>
              </div>
              <div class="field">
                <label for="content_id">Item / Card ID</label>
                <div id="content-id-input-row" class="{id_row_class}" style="display:flex;gap:0.45rem;align-items:center">
                  <input id="content_id" name="content_id" type="number" min="0" value="{active_prefill_id}" required style="flex:1 1 auto">
                  <a class="btn btn-sm" href="/webui/help/?tab=presets">Browse IDs</a>
                </div>
                <div id="content-id-scalar-note" class="status-bar {scalar_note_class}" style="margin-top:0">Not required for currencies (sent automatically as 0).</div>
              </div>
              <div class="field">
                <label for="content_amount">Quantity</label>
                <input id="content_amount" name="content_amount" type="number" min="1" value="{active_prefill_amount}" required>
              </div>
              <div class="field field-wide">
                <label for="title">Present box message</label>
                <input id="title" name="title" value="{active_prefill_title}" required>
              </div>
            </div>
            <div id="content-type-hint" class="status-bar" aria-live="polite">{initial_rule_hint}</div>
            <div class="btn-row">
              <button type="submit" class="btn btn-primary">Deliver to Present Box</button>
            </div>
          </form>
        </section>
        {bundle_section_html}
        {presents_list_html}
      </div>
    </div>

    <div role="tabpanel" id="panel-transactions" aria-labelledby="tab-transactions"{tx_hid}>
      <div class="tabpanel-inner">
        {transactions_panel_html}
      </div>
    </div>

    <div role="tabpanel" id="panel-moderation" aria-labelledby="tab-moderation"{m_hid}>
      <div class="tabpanel-inner">
        {moderation_panel_html}
      </div>
    </div>

    <div role="tabpanel" id="panel-devices" aria-labelledby="tab-devices"{d_hid}>
      <div class="tabpanel-inner">
        {devices_panel_html}
      </div>
    </div>
  </div>"#,
        notice_html = notice_html,
        count = format_commas(users.len() as i32),
        users_section = users_section,
        create_open_attr = create_open_attr,
        banner_html = banner_html,
        p_aria = p_aria,
        p_ti = p_ti,
        p_fg = p_fg,
        p_hid = p_hid,
        pa_aria = pa_aria,
        pa_ti = pa_ti,
        pa_fg = pa_fg,
        pa_hid = pa_hid,
        pass_tab_badge = pass_tab_badge,
        pr_aria = pr_aria,
        pr_ti = pr_ti,
        pr_fg = pr_fg,
        pr_hid = pr_hid,
        tx_aria = tx_aria,
        tx_ti = tx_ti,
        tx_fg = tx_fg,
        tx_hid = tx_hid,
        tx_tab_count = format_commas(tx_tab_count as i32),
        transactions_panel_html = transactions_panel_html,
        m_aria = m_aria,
        m_ti = m_ti,
        m_fg = m_fg,
        m_hid = m_hid,
        d_aria = d_aria,
        d_ti = d_ti,
        d_fg = d_fg,
        d_hid = d_hid,
        pending_presents_count = format_commas(pending_presents_count as i32),
        devices_count = format_commas(devices_count as i32),
        properties_panel_html = properties_panel_html,
        pass_panel_html = pass_panel_html,
        bundle_section_html = bundle_section_html,
        preset_total = DELIVERABLE_ITEM_PRESETS.len(),
        prefill_notice = prefill_notice,
        preset_options = preset_options,
        present_user_field = present_user_field,
        content_type_options = content_type_options,
        id_row_class = if initial_is_scalar { "hidden" } else { "" },
        scalar_note_class = if initial_is_scalar { "" } else { "hidden" },
        active_prefill_id = active_prefill_id,
        active_prefill_amount = active_prefill_amount,
        active_prefill_title = escape_html(active_prefill_title),
        initial_rule_hint = escape_html(&initial_rule_hint),
        presents_list_html = presents_list_html,
        moderation_panel_html = moderation_panel_html,
        devices_panel_html = devices_panel_html,
    );
    let footer = format!(
        "Database file: <code>{}</code>",
        escape_html(&state.paths.userdata_db.display().to_string())
    );
    let tx_copy_script = r#"<script>
(function () {
  document.addEventListener('click', function (ev) {
    var btn = ev.target && ev.target.closest ? ev.target.closest('.tx-copy-btn') : null;
    if (!btn) return;
    var val = btn.getAttribute('data-copy-tx') || '';
    if (!val) return;
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(val).then(function () {
        var old = btn.textContent;
        btn.textContent = 'Copied';
        setTimeout(function () { btn.textContent = old; }, 1400);
      }).catch(function () {});
    }
  });
})();
</script>"#;
    let scripts = format!("{}\n{}\n{}", USER_PRESENT_SCRIPT, CONFIRM_FORM_SCRIPT, tx_copy_script);
    let html = render_auth_page(
        NavPage::User,
        &auth.username,
        "Accounts",
        &main_html,
        &footer,
        &scripts,
    );
    html_response_no_store(StatusCode::OK, html)
}

#[derive(Debug, Deserialize)]
struct CreateUserForm {
    #[serde(default)]
    password: String,
}

async fn create_user_account(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<CreateUserForm>,
) -> Response {
    let valid_password = match idolfestive_userdata::validate_transfer_password(&form.password) {
        Ok(pw) => pw,
        Err(e) => {
            return render_error_page(
                NavPage::User,
                &auth.username,
                StatusCode::BAD_REQUEST,
                "Transfer password code required",
                &e.to_string(),
                "/webui/user/?tab=create",
                "Back to Create Account",
            );
        }
    };
    let locale = state.locales.get(None);
    let cfg = state.config.read().clone();
    match state
        .userdata
        .create_new_account(&locale, &cfg, None, &valid_password)
    {
        Ok((uid, _)) => {
            let notice = format!(
                "Created account! Transfer ID: {} | Transfer Password: {} (Enter both in SIFAS via Title Screen -> Menu -> Data Link -> Transfer ID).",
                uid, valid_password
            );
            Redirect::to(&format!(
                "/webui/user/?uid={}&tab=properties&notice={}",
                uid,
                url_encode_query(&notice)
            ))
            .into_response()
        }
        Err(e) => render_error_page(
            NavPage::User,
            &auth.username,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Account creation failed",
            &format!("Failed to create account: {}", e),
            "/webui/user/",
            "Return to User Accounts",
        ),
    }
}

#[derive(Debug, Deserialize)]
struct SetTransferCodeForm {
    user_id: i32,
    #[serde(default)]
    transfer_password: String,
    #[serde(default)]
    quick_action: String,
}

async fn set_user_transfer_code(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<SetTransferCodeForm>,
) -> Response {
    if !state.userdata.user_exists(form.user_id).unwrap_or(false) {
        return render_error_page(
            NavPage::User,
            &auth.username,
            StatusCode::NOT_FOUND,
            "Account not found",
            &format!("User #{} does not exist.", form.user_id),
            "/webui/user/",
            "Return to User Accounts",
        );
    }

    let code = if form.quick_action.trim() == "generate" {
        idolfestive_userdata::generate_transfer_code()
    } else {
        match idolfestive_userdata::validate_transfer_password(&form.transfer_password) {
            Ok(pw) => pw,
            Err(e) => {
                return render_error_page(
                    NavPage::User,
                    &auth.username,
                    StatusCode::BAD_REQUEST,
                    "Invalid transfer password code",
                    &e.to_string(),
                    &format!("/webui/user/?uid={}&tab=properties", form.user_id),
                    "Back to Account Properties",
                );
            }
        }
    };

    match state.userdata.set_password(form.user_id, &code) {
        Ok(()) => {
            let notice = format!(
                "Saved transfer code for account #{}! Transfer ID: {} | Transfer Password: {} (Use in SIFAS via Title Screen -> Menu -> Data Link -> Transfer ID).",
                form.user_id, form.user_id, code
            );
            Redirect::to(&format!(
                "/webui/user/?uid={}&tab=properties&notice={}",
                form.user_id,
                url_encode_query(&notice)
            ))
            .into_response()
        }
        Err(e) => render_error_page(
            NavPage::User,
            &auth.username,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Failed to save transfer code",
            &format!("Could not update transfer password: {}", e),
            &format!("/webui/user/?uid={}&tab=properties", form.user_id),
            "Back to Account Properties",
        ),
    }
}

#[derive(Debug, Deserialize)]
struct DeleteUserForm {
    user_id: i32,
}

async fn delete_user_account(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<DeleteUserForm>,
) -> Response {
    match state.userdata.delete_account(form.user_id) {
        Ok(true) => {
            let notice = format!("Deleted account #{} atomically.", form.user_id);
            Redirect::to(&format!(
                "/webui/user/?notice={}",
                url_encode_query(&notice)
            ))
            .into_response()
        }
        Ok(false) => render_error_page(
            NavPage::User,
            &auth.username,
            StatusCode::NOT_FOUND,
            "Account not found",
            &format!("User #{} does not exist.", form.user_id),
            "/webui/user/",
            "Return to User Accounts",
        ),
        Err(e) => render_error_page(
            NavPage::User,
            &auth.username,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Delete failed",
            &format!("Failed to delete account: {}", e),
            "/webui/user/",
            "Return to User Accounts",
        ),
    }
}

#[derive(Debug, Deserialize)]
struct EditUserPropertiesForm {
    user_id: i32,
    #[serde(default)]
    name: String,
    #[serde(default)]
    nickname: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    rank: String,
    #[serde(default)]
    free_sns_coin: String,
    #[serde(default)]
    game_money: String,
    #[serde(default)]
    card_exp: String,
    #[serde(default)]
    subscription_coin: String,
    #[serde(default)]
    live_point_broken: String,
    #[serde(default)]
    activity_point_count: String,
    #[serde(default)]
    tutorial_phase: String,
    #[serde(default)]
    quick_action: String,
}

#[derive(Debug, Deserialize)]
struct UserSubscriptionForm {
    user_id: i32,
    #[serde(default)]
    months: Option<i32>,
}

async fn user_subscription_extend(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<UserSubscriptionForm>,
) -> Response {
    let uid = form.user_id;
    let months = form.months.unwrap_or(1).clamp(1, 36);
    let locale = state.locales.get(None);
    let is_auto = state.config.read().subscription_mode == SubscriptionMode::FreeAuto;
    match state
        .userdata
        .grant_or_extend_subscription(&locale, uid, months, is_auto, true)
    {
        Ok(summary) => {
            let notice = format!(
                "Extended All Stars Pass by {} month(s) for #{} (Tier: {}, {} month(s), {} Veteran Bonus item(s) sent to Present Box).",
                months, uid, summary.tier_name, summary.continue_count, summary.veteran_bonuses_sent
            );
            Redirect::to(&format!(
                "/webui/user/?uid={}&tab=pass&notice={}",
                uid,
                url_encode_query(&notice)
            ))
            .into_response()
        }
        Err(e) => render_error_page(
            NavPage::User,
            &auth.username,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Failed to extend All Stars Pass",
            &format!("Error: {}", e),
            &format!("/webui/user/?uid={}&tab=pass", uid),
            "Return to Account",
        ),
    }
}

async fn user_subscription_set_tier(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<UserSubscriptionForm>,
) -> Response {
    let uid = form.user_id;
    let months = form.months.unwrap_or(1).clamp(0, 120);
    let is_auto = state.config.read().subscription_mode == SubscriptionMode::FreeAuto;
    match state
        .userdata
        .set_user_subscription_months(uid, months, is_auto)
    {
        Ok(summary) => {
            let notice = if months == 0 {
                format!(
                    "Revoked All Stars Pass for account #{} and cleared tier, months, and dates.",
                    uid
                )
            } else {
                format!(
                    "Updated All Stars Pass for #{} to {} ({} month(s)).",
                    uid, summary.tier_name, summary.continue_count
                )
            };
            Redirect::to(&format!(
                "/webui/user/?uid={}&tab=pass&notice={}",
                uid,
                url_encode_query(&notice)
            ))
            .into_response()
        }
        Err(e) => render_error_page(
            NavPage::User,
            &auth.username,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Failed to update Membership tier",
            &format!("Error: {}", e),
            &format!("/webui/user/?uid={}&tab=pass", uid),
            "Return to Account",
        ),
    }
}

async fn user_subscription_revoke(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<UserSubscriptionForm>,
) -> Response {
    let uid = form.user_id;
    match state.userdata.revoke_user_subscription(uid) {
        Ok(_) => {
            let notice = format!(
                "Revoked All Stars Pass for account #{} and cleared tier, months, and dates.",
                uid
            );
            Redirect::to(&format!(
                "/webui/user/?uid={}&tab=pass&notice={}",
                uid,
                url_encode_query(&notice)
            ))
            .into_response()
        }
        Err(e) => render_error_page(
            NavPage::User,
            &auth.username,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Failed to revoke All Stars Pass",
            &format!("Error: {}", e),
            &format!("/webui/user/?uid={}&tab=pass", uid),
            "Return to Account",
        ),
    }
}

async fn edit_user_properties(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<EditUserPropertiesForm>,
) -> Response {
    let uid = form.user_id;
    let back_url = format!("/webui/user/?uid={}", uid);
    let (mut model, panels) = match state.userdata.load_user_model(uid) {
        Ok(Some(pair)) => pair,
        Ok(None) => {
            return render_error_page(
                NavPage::User,
                &auth.username,
                StatusCode::NOT_FOUND,
                "Account not found",
                &format!("User #{} does not exist in userdata.db.", uid),
                "/webui/user/",
                "Return to User Accounts",
            );
        }
        Err(e) => {
            return render_error_page(
                NavPage::User,
                &auth.username,
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to load account",
                &format!("Database error: {}", e),
                &back_url,
                "Return to User Accounts",
            );
        }
    };

    let locale = state.locales.get(None);
    let notice: String;

    match form.quick_action.trim() {
        "complete_tutorial" => {
            model.user_status.tutorial_phase = TUTORIAL_PHASE_TUTORIAL_END;
            if model.user_status.tutorial_end_at == 0 {
                model.user_status.tutorial_end_at = Utc::now().timestamp();
            }
            notice = format!("Marked tutorial complete (phase 99) for account #{}.", uid);
        }
        "refill_stamina" => {
            let max_ap = locale
                .masterdata
                .user_ranks
                .get(&model.user_status.rank)
                .map(|r| r.max_ap)
                .unwrap_or(3)
                .max(3);
            model.user_status.live_point_full_at = Utc::now().timestamp();
            model.user_status.activity_point_count =
                model.user_status.activity_point_count.max(max_ap);
            notice = format!("Restored natural LP and AP to max for account #{}.", uid);
        }
        _ => {
            let name = form.name.trim();
            let nickname = form.nickname.trim();
            let message = form.message.trim();
            if name.is_empty() || name.chars().count() > 10 {
                return render_error_page(
                    NavPage::User,
                    &auth.username,
                    StatusCode::BAD_REQUEST,
                    "Validation failed",
                    "Player name must be between 1 and 10 characters.",
                    &back_url,
                    "Return to Account",
                );
            }
            if nickname.is_empty() || nickname.chars().count() > 10 {
                return render_error_page(
                    NavPage::User,
                    &auth.username,
                    StatusCode::BAD_REQUEST,
                    "Validation failed",
                    "Nickname must be between 1 and 10 characters.",
                    &back_url,
                    "Return to Account",
                );
            }
            if message.chars().count() > 60 {
                return render_error_page(
                    NavPage::User,
                    &auth.username,
                    StatusCode::BAD_REQUEST,
                    "Validation failed",
                    "Profile bio must be 60 characters or fewer.",
                    &back_url,
                    "Return to Account",
                );
            }

            let max_rank = locale.masterdata.user_rank_max.max(320);
            let rank: i32 = match form.rank.trim().parse() {
                Ok(v) if (1..=max_rank).contains(&v) => v,
                _ => {
                    return render_error_page(
                        NavPage::User,
                        &auth.username,
                        StatusCode::BAD_REQUEST,
                        "Validation failed",
                        &format!("Rank must be an integer between 1 and {}.", max_rank),
                        &back_url,
                        "Return to Account",
                    );
                }
            };

            let parse_non_neg = |raw: &str, label: &str| -> Result<i32, String> {
                match raw.trim().parse::<i32>() {
                    Ok(v) if v >= 0 => Ok(v),
                    _ => Err(format!("{} must be a non-negative integer.", label)),
                }
            };

            let free_sns_coin = match parse_non_neg(&form.free_sns_coin, "Free Star Gems") {
                Ok(v) => v,
                Err(msg) => {
                    return render_error_page(
                        NavPage::User,
                        &auth.username,
                        StatusCode::BAD_REQUEST,
                        "Validation failed",
                        &msg,
                        &back_url,
                        "Return to Account",
                    );
                }
            };
            let game_money = match parse_non_neg(&form.game_money, "Gold") {
                Ok(v) => v,
                Err(msg) => {
                    return render_error_page(
                        NavPage::User,
                        &auth.username,
                        StatusCode::BAD_REQUEST,
                        "Validation failed",
                        &msg,
                        &back_url,
                        "Return to Account",
                    );
                }
            };
            let card_exp = match parse_non_neg(&form.card_exp, "Card EXP") {
                Ok(v) => v,
                Err(msg) => {
                    return render_error_page(
                        NavPage::User,
                        &auth.username,
                        StatusCode::BAD_REQUEST,
                        "Validation failed",
                        &msg,
                        &back_url,
                        "Return to Account",
                    );
                }
            };
            let subscription_coin = match parse_non_neg(&form.subscription_coin, "Member Coins") {
                Ok(v) => v,
                Err(msg) => {
                    return render_error_page(
                        NavPage::User,
                        &auth.username,
                        StatusCode::BAD_REQUEST,
                        "Validation failed",
                        &msg,
                        &back_url,
                        "Return to Account",
                    );
                }
            };
            let live_point_broken = match parse_non_neg(&form.live_point_broken, "Bonus LP") {
                Ok(v) => v,
                Err(msg) => {
                    return render_error_page(
                        NavPage::User,
                        &auth.username,
                        StatusCode::BAD_REQUEST,
                        "Validation failed",
                        &msg,
                        &back_url,
                        "Return to Account",
                    );
                }
            };
            let activity_point_count =
                match parse_non_neg(&form.activity_point_count, "Training AP") {
                    Ok(v) => v,
                    Err(msg) => {
                        return render_error_page(
                            NavPage::User,
                            &auth.username,
                            StatusCode::BAD_REQUEST,
                            "Validation failed",
                            &msg,
                            &back_url,
                            "Return to Account",
                        );
                    }
                };
            let tutorial_phase: i32 = match form.tutorial_phase.trim().parse() {
                Ok(v) if (1..=TUTORIAL_PHASE_TUTORIAL_END).contains(&v) => v,
                _ => {
                    return render_error_page(
                        NavPage::User,
                        &auth.username,
                        StatusCode::BAD_REQUEST,
                        "Validation failed",
                        "Tutorial phase must be an integer between 1 and 99 (99 = completed).",
                        &back_url,
                        "Return to Account",
                    );
                }
            };

            model.user_status.name = LocalizedText::new(name);
            model.user_status.nickname = LocalizedText::new(nickname);
            model.user_status.message = LocalizedText::new(message);
            if model.user_status.rank != rank {
                model.user_status.rank = rank;
                if let Some(rank_row) = locale.masterdata.user_ranks.get(&rank) {
                    model.user_status.exp = rank_row.exp;
                    model.user_status.max_friend_num = rank_row.friend_limit;
                }
            }
            model.user_status.free_sns_coin = free_sns_coin;
            model.user_status.game_money = game_money;
            model.user_status.card_exp = card_exp;
            model.user_status.subscription_coin = subscription_coin;
            model.user_status.live_point_broken = live_point_broken;
            model.user_status.activity_point_count = activity_point_count;
            model.user_status.tutorial_phase = tutorial_phase;
            if tutorial_phase == TUTORIAL_PHASE_TUTORIAL_END
                && model.user_status.tutorial_end_at == 0
            {
                model.user_status.tutorial_end_at = Utc::now().timestamp();
            }
            notice = format!("Saved updated properties for account #{}.", uid);
        }
    }

    if let Err(e) = state.userdata.save_user_model(uid, &model, &panels) {
        return render_error_page(
            NavPage::User,
            &auth.username,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Save failed",
            &format!("Failed to persist account #{}: {}", uid, e),
            &back_url,
            "Return to Account",
        );
    }

    Redirect::to(&format!(
        "/webui/user/?uid={}&notice={}",
        uid,
        url_encode_query(&notice)
    ))
    .into_response()
}

#[derive(Debug, Deserialize)]
struct AddPresentForm {
    user_id: String,
    content_type: String,
    content_id: String,
    content_amount: String,
    #[serde(default)]
    title: String,
}

async fn add_user_present(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<AddPresentForm>,
) -> Response {
    let user_id: i32 = match form.user_id.trim().parse() {
        Ok(v) => v,
        Err(_) => {
            return render_error_page(
                NavPage::User,
                &auth.username,
                StatusCode::BAD_REQUEST,
                "Invalid user ID",
                "Target user ID must be a valid integer.",
                "/webui/user/",
                "Return to User Accounts",
            );
        }
    };
    let back_url = format!("/webui/user/?uid={}", user_id);

    let content_type: i32 = match form.content_type.trim().parse() {
        Ok(v) if content_type_doc(v).is_some() => v,
        Ok(v) => {
            return render_error_page(
                NavPage::User,
                &auth.username,
                StatusCode::BAD_REQUEST,
                "Unsupported content type",
                &format!(
                    "Content type {} is not an active SIFAS content type. IDs 2, 11, 18, and 22 are unassigned gaps. Check Help & Resources -> Content Types.",
                    v
                ),
                &back_url,
                "Return to User Accounts",
            );
        }
        Err(_) => {
            return render_error_page(
                NavPage::User,
                &auth.username,
                StatusCode::BAD_REQUEST,
                "Invalid content type",
                "Content type must be an active SIFAS content_type integer.",
                &back_url,
                "Return to User Accounts",
            );
        }
    };
    let content_id: i32 = match form.content_id.trim().parse() {
        Ok(v) if v >= 0 => v,
        _ => {
            return render_error_page(
                NavPage::User,
                &auth.username,
                StatusCode::BAD_REQUEST,
                "Invalid content ID",
                "Content ID must be 0 or a positive masterdata ID.",
                &back_url,
                "Return to User Accounts",
            );
        }
    };
    let content_amount: i32 = match form.content_amount.trim().parse() {
        Ok(v) if v > 0 => v,
        _ => {
            return render_error_page(
                NavPage::User,
                &auth.username,
                StatusCode::BAD_REQUEST,
                "Invalid amount",
                "Amount must be a positive integer.",
                &back_url,
                "Return to User Accounts",
            );
        }
    };

    match state.userdata.user_exists(user_id) {
        Ok(true) => {}
        Ok(false) => {
            return render_error_page(
                NavPage::User,
                &auth.username,
                StatusCode::NOT_FOUND,
                "Account not found",
                &format!("User #{} does not exist.", user_id),
                "/webui/user/",
                "Return to User Accounts",
            );
        }
        Err(e) => {
            return render_error_page(
                NavPage::User,
                &auth.username,
                StatusCode::INTERNAL_SERVER_ERROR,
                "Database error",
                &format!("Failed to check user existence: {}", e),
                &back_url,
                "Return to User Accounts",
            );
        }
    }

    let title_trimmed = form.title.trim();
    let title = if title_trimmed.is_empty() {
        "Server Present"
    } else {
        title_trimmed
    };

    match state.userdata.add_present(
        user_id,
        Content {
            content_type,
            content_id,
            content_amount,
        },
        title,
        30,
    ) {
        Ok(present_id) => {
            let notice = format!(
                "Queued present #{} for account #{} ({}, id {}, x{}).",
                present_id,
                user_id,
                content_type_label(content_type),
                content_id,
                format_commas(content_amount),
            );
            Redirect::to(&format!(
                "/webui/user/?uid={}&tab=present&notice={}",
                user_id,
                url_encode_query(&notice)
            ))
            .into_response()
        }
        Err(e) => render_error_page(
            NavPage::User,
            &auth.username,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Present delivery failed",
            &format!("Failed to add present: {}", e),
            &back_url,
            "Return to User Accounts",
        ),
    }
}

#[derive(Debug, Deserialize)]
struct AddPresentBundleForm {
    user_id: String,
    bundle_id: String,
}

async fn add_user_present_bundle(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<AddPresentBundleForm>,
) -> Response {
    let user_id: i32 = match form.user_id.trim().parse() {
        Ok(id) => id,
        Err(_) => {
            return render_error_page(
                NavPage::User,
                &auth.username,
                StatusCode::BAD_REQUEST,
                "Invalid user ID",
                "Target user ID must be a valid integer.",
                "/webui/user/",
                "Return to User Accounts",
            );
        }
    };
    let back_url = format!("/webui/user/?uid={}&tab=present", user_id);
    let Some(bundle) = deliverable_bundle_by_id(form.bundle_id.trim()) else {
        return render_error_page(
            NavPage::User,
            &auth.username,
            StatusCode::BAD_REQUEST,
            "Unknown bundle",
            "Requested bulk present bundle does not exist.",
            &back_url,
            "Return to User Accounts",
        );
    };

    match state.userdata.user_exists(user_id) {
        Ok(true) => {}
        Ok(false) => {
            return render_error_page(
                NavPage::User,
                &auth.username,
                StatusCode::NOT_FOUND,
                "Account not found",
                &format!("User #{} does not exist.", user_id),
                "/webui/user/",
                "Return to User Accounts",
            );
        }
        Err(e) => {
            return render_error_page(
                NavPage::User,
                &auth.username,
                StatusCode::INTERNAL_SERVER_ERROR,
                "Database error",
                &format!("Failed to check user existence: {}", e),
                &back_url,
                "Return to User Accounts",
            );
        }
    }

    let items: Vec<Content> = bundle
        .items
        .iter()
        .map(|entry| Content {
            content_type: entry.content_type,
            content_id: entry.content_id,
            content_amount: entry.amount,
        })
        .collect();
    match state
        .userdata
        .add_presents_bulk(user_id, &items, bundle.name, 30)
    {
        Ok(count) => {
            let notice = format!(
                "Queued {} presents ({}) for account #{}. Open Present Box in-game and tap Collect All.",
                count, bundle.name, user_id
            );
            Redirect::to(&format!(
                "/webui/user/?uid={}&tab=present&notice={}",
                user_id,
                url_encode_query(&notice)
            ))
            .into_response()
        }
        Err(e) => render_error_page(
            NavPage::User,
            &auth.username,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Bulk delivery failed",
            &format!("Failed to queue bundle presents: {}", e),
            &back_url,
            "Return to User Accounts",
        ),
    }
}

async fn export_user_json(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    AxumPath(user_id): AxumPath<i32>,
) -> Response {
    match state.userdata.export_account_json(user_id) {
        Ok(Some(v)) => Json(v).into_response(),
        Ok(None) => render_error_page(
            NavPage::User,
            &auth.username,
            StatusCode::NOT_FOUND,
            "Account not found",
            &format!("User #{} does not exist.", user_id),
            "/webui/user/",
            "Return to User Accounts",
        ),
        Err(e) => render_error_page(
            NavPage::User,
            &auth.username,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Export failed",
            &format!("Export failed: {}", e),
            "/webui/user/",
            "Return to User Accounts",
        ),
    }
}

#[derive(Debug, Deserialize)]
struct BanUserForm {
    user_id: String,
    #[serde(default)]
    ban_kind: String,
    #[serde(default)]
    duration: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    reason: String,
}

async fn ban_user_account(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<BanUserForm>,
) -> Response {
    let user_id: i32 = match form.user_id.trim().parse() {
        Ok(v) => v,
        Err(_) => {
            return render_error_page(
                NavPage::User,
                &auth.username,
                StatusCode::BAD_REQUEST,
                "Invalid user ID",
                "Target user ID must be a valid integer.",
                "/webui/user/",
                "Return to User Accounts",
            );
        }
    };
    let back_url = format!("/webui/user/?uid={}#moderation-heading", user_id);

    let clean_kind = match form.ban_kind.trim() {
        "" | BAN_KIND_FULL => BAN_KIND_FULL,
        BAN_KIND_WARNING => BAN_KIND_WARNING,
        other => {
            return render_error_page(
                NavPage::User,
                &auth.username,
                StatusCode::BAD_REQUEST,
                "Invalid action type",
                &format!(
                    "Unsupported moderation action '{}'. Choose full suspension or warning notice.",
                    other
                ),
                &back_url,
                "Return to Account",
            );
        }
    };

    let duration_secs = match parse_duration_spec(&form.duration) {
        Ok(secs) => secs,
        Err(e) => {
            return render_error_page(
                NavPage::User,
                &auth.username,
                StatusCode::BAD_REQUEST,
                "Invalid ban duration",
                &e.to_string(),
                &back_url,
                "Return to Account",
            );
        }
    };

    let reason = form.reason.trim();
    if reason.is_empty() {
        return render_error_page(
            NavPage::User,
            &auth.username,
            StatusCode::BAD_REQUEST,
            "Reason required",
            "Provide a reason to show the player in-game and record in the moderation audit log.",
            &back_url,
            "Return to Account",
        );
    }

    match state.userdata.user_exists(user_id) {
        Ok(true) => {}
        Ok(false) => {
            return render_error_page(
                NavPage::User,
                &auth.username,
                StatusCode::NOT_FOUND,
                "Account not found",
                &format!("User #{} does not exist.", user_id),
                "/webui/user/",
                "Return to User Accounts",
            );
        }
        Err(e) => {
            return render_error_page(
                NavPage::User,
                &auth.username,
                StatusCode::INTERNAL_SERVER_ERROR,
                "Database error",
                &format!("Failed to check account existence: {}", e),
                &back_url,
                "Return to Account",
            );
        }
    }

    let caution_type = if clean_kind == BAN_KIND_WARNING {
        CAUTION_TYPE_WARNING
    } else {
        CAUTION_TYPE_RESTRICTION
    };
    let actor = format!("webadmin:{}", auth.username);

    match state.userdata.ban_account(
        user_id,
        clean_kind,
        caution_type,
        CAUTION_SCENE_HOME,
        &form.title,
        reason,
        duration_secs,
        &actor,
    ) {
        Ok(record) => {
            let notice = if record.ban_kind == BAN_KIND_WARNING {
                format!(
                    "Issued warning #{} to account #{} (expires: {}).",
                    record.ban_id,
                    user_id,
                    record.format_expiry_utc()
                )
            } else {
                format!(
                    "Suspended account #{} (ban #{}, expires: {}). Active session key rotated.",
                    user_id,
                    record.ban_id,
                    record.format_expiry_utc()
                )
            };
            Redirect::to(&format!(
                "/webui/user/?uid={}&tab=moderation&notice={}",
                user_id,
                url_encode_query(&notice)
            ))
            .into_response()
        }
        Err(e) => render_error_page(
            NavPage::User,
            &auth.username,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Moderation action failed",
            &format!("Failed to apply account ban or warning: {}", e),
            &back_url,
            "Return to Account",
        ),
    }
}

#[derive(Debug, Deserialize)]
struct UnbanUserForm {
    user_id: String,
    #[serde(default)]
    revoke_reason: String,
}

fn handle_unban_user(
    auth: &AuthenticatedWebAdmin,
    state: &AppState,
    form: UnbanUserForm,
    origin: NavPage,
) -> Response {
    let (default_back, back_label) = if origin == NavPage::Moderation {
        ("/webui/moderation/", "Return to Moderation")
    } else {
        ("/webui/user/", "Return to User Accounts")
    };
    let user_id: i32 = match form.user_id.trim().parse() {
        Ok(v) => v,
        Err(_) => {
            return render_error_page(
                origin,
                &auth.username,
                StatusCode::BAD_REQUEST,
                "Invalid user ID",
                "Target user ID must be a valid integer.",
                default_back,
                back_label,
            );
        }
    };
    let back_url = if origin == NavPage::Moderation {
        "/webui/moderation/".to_string()
    } else {
        format!("/webui/user/?uid={}&tab=moderation", user_id)
    };
    let actor = format!("webadmin:{}", auth.username);

    match state
        .userdata
        .unban_account(user_id, &actor, &form.revoke_reason)
    {
        Ok(revoked) => {
            let notice = if revoked > 0 {
                format!(
                    "Unbanned account #{} ({} active moderation record(s) revoked).",
                    user_id, revoked
                )
            } else {
                format!("Account #{} had no active bans to revoke.", user_id)
            };
            let dest = if origin == NavPage::Moderation {
                format!("/webui/moderation/?notice={}", url_encode_query(&notice))
            } else {
                format!(
                    "/webui/user/?uid={}&tab=moderation&notice={}",
                    user_id,
                    url_encode_query(&notice)
                )
            };
            Redirect::to(&dest).into_response()
        }
        Err(e) => render_error_page(
            origin,
            &auth.username,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Unban failed",
            &format!("Failed to unban account #{}: {}", user_id, e),
            &back_url,
            back_label,
        ),
    }
}

async fn unban_user_account(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<UnbanUserForm>,
) -> Response {
    handle_unban_user(&auth, &state, form, NavPage::User)
}

async fn moderation_unban_user(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<UnbanUserForm>,
) -> Response {
    handle_unban_user(&auth, &state, form, NavPage::Moderation)
}

#[derive(Debug, Deserialize)]
struct KickUserForm {
    user_id: String,
    #[serde(default)]
    reason: String,
}

async fn kick_user_session(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<KickUserForm>,
) -> Response {
    let user_id: i32 = match form.user_id.trim().parse() {
        Ok(v) => v,
        Err(_) => {
            return render_error_page(
                NavPage::User,
                &auth.username,
                StatusCode::BAD_REQUEST,
                "Invalid user ID",
                "Target user ID must be a valid integer.",
                "/webui/user/",
                "Return to User Accounts",
            );
        }
    };
    let back_url = format!("/webui/user/?uid={}#moderation-heading", user_id);
    let actor = format!("webadmin:{}", auth.username);

    match state
        .userdata
        .kick_account_session(user_id, &actor, &form.reason)
    {
        Ok(true) => {
            let notice = format!(
                "Kicked active session for account #{}. The client must re-authenticate on its next RPC.",
                user_id
            );
            Redirect::to(&format!(
                "/webui/user/?uid={}&tab=moderation&notice={}",
                user_id,
                url_encode_query(&notice)
            ))
            .into_response()
        }
        Ok(false) => render_error_page(
            NavPage::User,
            &auth.username,
            StatusCode::NOT_FOUND,
            "Session record not found",
            &format!(
                "Account #{} has no active authentication row in u_authentication.",
                user_id
            ),
            &back_url,
            "Return to Account",
        ),
        Err(e) => render_error_page(
            NavPage::User,
            &auth.username,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Kick failed",
            &format!(
                "Failed to rotate session key for account #{}: {}",
                user_id, e
            ),
            &back_url,
            "Return to Account",
        ),
    }
}

#[derive(Debug, Deserialize)]
struct BanIdentifierForm {
    target_type: String,
    target_value: String,
    #[serde(default)]
    duration: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    return_uid: String,
}

async fn moderation_ban_identifier(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<BanIdentifierForm>,
) -> Response {
    let return_uid = form.return_uid.trim().parse::<i32>().ok();
    let (nav_page, back_url, back_label) = match return_uid {
        Some(uid) => (
            NavPage::User,
            format!("/webui/user/?uid={}#moderation-heading", uid),
            "Return to Account",
        ),
        None => (
            NavPage::Moderation,
            "/webui/moderation/".to_string(),
            "Return to Moderation",
        ),
    };

    let target_type = form.target_type.trim();
    if !matches!(
        target_type,
        IDENTIFIER_TYPE_IP | IDENTIFIER_TYPE_RESEMARA_ID | IDENTIFIER_TYPE_DEVICE_TOKEN
    ) {
        return render_error_page(
            nav_page,
            &auth.username,
            StatusCode::BAD_REQUEST,
            "Unsupported identifier type",
            "Identifier type must be ip, resemara_id, or device_token.",
            &back_url,
            back_label,
        );
    }

    let target_value = form.target_value.trim();
    if target_value.is_empty() {
        return render_error_page(
            nav_page,
            &auth.username,
            StatusCode::BAD_REQUEST,
            "Missing target value",
            "Provide an IP address, resemara_id, or device_token to ban.",
            &back_url,
            back_label,
        );
    }

    let duration_secs = match parse_duration_spec(&form.duration) {
        Ok(secs) => secs,
        Err(e) => {
            return render_error_page(
                nav_page,
                &auth.username,
                StatusCode::BAD_REQUEST,
                "Invalid ban duration",
                &e.to_string(),
                &back_url,
                back_label,
            );
        }
    };

    let reason = form.reason.trim();
    if reason.is_empty() {
        return render_error_page(
            nav_page,
            &auth.username,
            StatusCode::BAD_REQUEST,
            "Reason required",
            "Provide a reason for this identifier ban so it is logged and shown to blocked clients.",
            &back_url,
            back_label,
        );
    }

    let actor = format!("webadmin:{}", auth.username);
    match state.userdata.ban_identifier(
        target_type,
        target_value,
        &form.title,
        reason,
        duration_secs,
        &actor,
        false,
    ) {
        Ok(record) => {
            let notice = format!(
                "Created identifier ban #{} for {} '{}' (expires: {}).",
                record.id,
                record.target_type,
                record.target_value,
                record.format_expiry_utc()
            );
            let dest = match return_uid {
                Some(uid) => format!(
                    "/webui/user/?uid={}&tab=devices&notice={}",
                    uid,
                    url_encode_query(&notice)
                ),
                None => format!(
                    "/webui/moderation/?tab=identifiers&notice={}",
                    url_encode_query(&notice)
                ),
            };
            Redirect::to(&dest).into_response()
        }
        Err(e) => {
            let err_text = e.to_string();
            let is_loopback_err = target_type == IDENTIFIER_TYPE_IP
                && (is_loopback_target(target_value) || err_text.contains("loopback"));
            let (status, heading) = if is_loopback_err {
                (StatusCode::BAD_REQUEST, "Loopback IP Ban Rejected")
            } else {
                (StatusCode::BAD_REQUEST, "Identifier Ban Failed")
            };
            render_error_page(
                nav_page,
                &auth.username,
                status,
                heading,
                &err_text,
                &back_url,
                back_label,
            )
        }
    }
}

#[derive(Debug, Deserialize)]
struct UnbanIdentifierForm {
    #[serde(alias = "ban_id")]
    id: String,
}

async fn moderation_unban_identifier(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<UnbanIdentifierForm>,
) -> Response {
    let id: i64 = match form.id.trim().parse() {
        Ok(v) if v > 0 => v,
        _ => {
            return render_error_page(
                NavPage::Moderation,
                &auth.username,
                StatusCode::BAD_REQUEST,
                "Invalid identifier ban ID",
                "Identifier ban ID must be a positive integer.",
                "/webui/moderation/",
                "Return to Moderation",
            );
        }
    };
    let actor = format!("webadmin:{}", auth.username);

    match state.userdata.unban_identifier(id, &actor) {
        Ok(true) => {
            let notice = format!("Revoked identifier ban #{}.", id);
            Redirect::to(&format!(
                "/webui/moderation/?tab=identifiers&notice={}",
                url_encode_query(&notice)
            ))
            .into_response()
        }
        Ok(false) => render_error_page(
            NavPage::Moderation,
            &auth.username,
            StatusCode::NOT_FOUND,
            "Identifier ban not found",
            &format!(
                "Identifier ban #{} does not exist or is already revoked.",
                id
            ),
            "/webui/moderation/?tab=identifiers",
            "Return to Moderation",
        ),
        Err(e) => render_error_page(
            NavPage::Moderation,
            &auth.username,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Revoke failed",
            &format!("Failed to revoke identifier ban #{}: {}", id, e),
            "/webui/moderation/?tab=identifiers",
            "Return to Moderation",
        ),
    }
}

async fn moderation_purge_crash_reports(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
) -> Response {
    match state.userdata.purge_all_crash_reports() {
        Ok((deleted_rows, paths)) => {
            let removed_files = purge_crash_files_on_disk(&state.paths.workspace_root, &paths);
            let notice = format!(
                "Purged {} crash report record(s) and removed {} local payload file(s).",
                deleted_rows, removed_files
            );
            Redirect::to(&format!(
                "/webui/moderation/?tab=crashes&notice={}",
                url_encode_query(&notice)
            ))
            .into_response()
        }
        Err(e) => render_error_page(
            NavPage::Moderation,
            &auth.username,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Crash log purge failed",
            &format!("Failed to purge local crash reports: {}", e),
            "/webui/moderation/?tab=crashes",
            "Return to Moderation",
        ),
    }
}

async fn moderation_download_crash_report(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    AxumPath(crash_id): AxumPath<i64>,
) -> Response {
    let report = match state.userdata.get_crash_report(crash_id) {
        Ok(Some(r)) => r,
        Ok(None) => {
            return render_error_page(
                NavPage::Moderation,
                &auth.username,
                StatusCode::NOT_FOUND,
                "Crash report not found",
                &format!("Crash report #{} does not exist.", crash_id),
                "/webui/moderation/?tab=crashes",
                "Return to Crash Reports",
            );
        }
        Err(e) => {
            return render_error_page(
                NavPage::Moderation,
                &auth.username,
                StatusCode::INTERNAL_SERVER_ERROR,
                "Crash report lookup failed",
                &format!("Failed to look up crash report #{}: {}", crash_id, e),
                "/webui/moderation/?tab=crashes",
                "Return to Crash Reports",
            );
        }
    };

    let Some(full_path) =
        resolve_safe_crash_payload_path(&state.paths.workspace_root, &report.file_path)
    else {
        return render_error_page(
            NavPage::Moderation,
            &auth.username,
            StatusCode::NOT_FOUND,
            "Crash payload file missing",
            &format!(
                "No raw payload file is currently stored on disk for crash report #{}.",
                crash_id
            ),
            &format!("/webui/moderation/?tab=crashes&crash_id={}", crash_id),
            "Return to Crash Inspector",
        );
    };

    match fs::read(&full_path) {
        Ok(bytes) => {
            let filename = full_path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| {
                    n.chars()
                        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-' || *c == '.')
                        .collect::<String>()
                })
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| format!("crash_{}.bin", crash_id));
            let mut resp = Response::new(axum::body::Body::from(bytes));
            resp.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/octet-stream"),
            );
            resp.headers_mut().insert(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            );
            if let Ok(disp) = HeaderValue::from_str(&format!("attachment; filename=\"{}\"", filename))
            {
                resp.headers_mut().insert(header::CONTENT_DISPOSITION, disp);
            }
            resp
        }
        Err(e) => render_error_page(
            NavPage::Moderation,
            &auth.username,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Crash payload read failed",
            &format!("Failed to read crash payload #{}: {}", crash_id, e),
            &format!("/webui/moderation/?tab=crashes&crash_id={}", crash_id),
            "Return to Crash Inspector",
        ),
    }
}

async fn moderation_delete_crash_report(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    AxumPath(crash_id): AxumPath<i64>,
) -> Response {
    match state.userdata.delete_crash_report(crash_id) {
        Ok(Some(rel_path)) => {
            let removed_file = resolve_safe_crash_payload_path(&state.paths.workspace_root, &rel_path)
                .is_some_and(|p| fs::remove_file(p).is_ok());
            let notice = if removed_file {
                format!("Deleted crash report #{} and removed its local payload file.", crash_id)
            } else {
                format!("Deleted crash report #{}.", crash_id)
            };
            Redirect::to(&format!(
                "/webui/moderation/?tab=crashes&notice={}",
                url_encode_query(&notice)
            ))
            .into_response()
        }
        Ok(None) => Redirect::to(&format!(
            "/webui/moderation/?tab=crashes&error={}",
            url_encode_query(&format!("Crash report #{} was already removed.", crash_id))
        ))
        .into_response(),
        Err(e) => render_error_page(
            NavPage::Moderation,
            &auth.username,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Crash delete failed",
            &format!("Failed to delete crash report #{}: {}", crash_id, e),
            "/webui/moderation/?tab=crashes",
            "Return to Crash Reports",
        ),
    }
}

#[derive(Debug, Default, Deserialize)]
struct ModerationQuery {
    #[serde(default)]
    tab: Option<String>,
    #[serde(default)]
    crash_id: Option<i64>,
    #[serde(default)]
    notice: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

async fn moderation_console(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Query(query): Query<ModerationQuery>,
) -> Response {
    let cfg = state.config.read().clone();
    let active_account_bans = state
        .userdata
        .list_account_bans(None, true, 100)
        .unwrap_or_default();
    let active_identifier_bans = state
        .userdata
        .list_identifier_bans(true, 100)
        .unwrap_or_default();
    let audit_entries = state
        .userdata
        .list_moderation_audit_log(100)
        .unwrap_or_default();
    let total_active_bans = state.userdata.active_ban_count().unwrap_or(0);
    let crash_reports = state.userdata.list_crash_reports(50).unwrap_or_default();
    let crash_report_count = state.userdata.crash_report_count().unwrap_or(0);

    let active_tab = if query.crash_id.is_some() {
        "crashes"
    } else {
        match query.tab.as_deref() {
            Some("identifiers") => "identifiers",
            Some("audit") => "audit",
            Some("crashes") => "crashes",
            _ => "accounts",
        }
    };

    let telemetry_mode_badge = if cfg.is_crash_collection_enabled() {
        "<span class=\"tag-ok\">Collect Locally</span>"
    } else {
        "<span class=\"tag-neutral\">Sink Only</span>"
    };

    let notice_html = match (&query.notice, &query.error) {
        (_, Some(err)) if !err.trim().is_empty() => format!(
            "<div class=\"notice notice-err\" role=\"alert\">{}</div>",
            escape_html(err)
        ),
        (Some(msg), _) if !msg.trim().is_empty() => format!(
            "<div class=\"notice notice-ok\" role=\"status\">{}</div>",
            escape_html(msg)
        ),
        _ => String::new(),
    };

    let account_bans_html = if active_account_bans.is_empty() {
        "<div class=\"empty-state\">No active account bans or warnings in <code>u_account_bans</code>.</div>".to_string()
    } else {
        let mut rows = String::new();
        for b in &active_account_bans {
            rows.push_str(&format!(
                "<tr><td class=\"num\">#{ban_id}</td><td><a class=\"inline-link\" href=\"/webui/user/?uid={uid}\"><code>#{uid}</code></a></td><td>{kind_badge}</td><td><strong>{title}</strong><div class=\"muted\">{reason}</div></td><td class=\"num\">{expiry}</td><td><code>{actor}</code><div class=\"muted\" style=\"font-size:0.8rem\">{created_at}</div></td><td><form method=\"post\" action=\"/webui/moderation/unban_user\" class=\"inline-form\"><input type=\"hidden\" name=\"user_id\" value=\"{uid}\"><input type=\"hidden\" name=\"revoke_reason\" value=\"Revoked from Web Admin Moderation console\"><button type=\"submit\" class=\"btn btn-sm\">Unban</button></form></td></tr>",
                ban_id = b.ban_id,
                uid = b.user_id,
                kind_badge = ban_kind_badge(&b.ban_kind),
                title = escape_html(&b.title),
                reason = escape_html(&b.reason),
                expiry = escape_html(&b.format_expiry_utc()),
                actor = escape_html(&b.created_by),
                created_at = escape_html(&format_unix_utc(b.created_at)),
            ));
        }
        format!(
            "<div class=\"table-wrap\" tabindex=\"0\" role=\"region\" aria-labelledby=\"account-bans-heading\"><table><thead><tr><th>Ban ID</th><th>Account</th><th>Type</th><th>Title &amp; Reason</th><th>Expires</th><th>Issued By</th><th>Action</th></tr></thead><tbody>{}</tbody></table></div>",
            rows
        )
    };

    let identifier_bans_html = if active_identifier_bans.is_empty() {
        "<div class=\"empty-state\">No active IP or device identifier bans in <code>u_identifier_bans</code>.</div>".to_string()
    } else {
        let mut rows = String::new();
        for b in &active_identifier_bans {
            rows.push_str(&format!(
                "<tr><td class=\"num\">#{id}</td><td><span class=\"tag-err\">{target_type}</span></td><td><code>{target_value}</code></td><td><strong>{title}</strong><div class=\"muted\">{reason}</div></td><td class=\"num\">{expiry}</td><td><code>{actor}</code><div class=\"muted\" style=\"font-size:0.8rem\">{created_at}</div></td><td><form method=\"post\" action=\"/webui/moderation/unban_identifier\" class=\"inline-form\"><input type=\"hidden\" name=\"id\" value=\"{id}\"><button type=\"submit\" class=\"btn btn-sm\">Revoke</button></form></td></tr>",
                id = b.id,
                target_type = escape_html(&b.target_type),
                target_value = escape_html(&b.target_value),
                title = escape_html(&b.title),
                reason = escape_html(&b.reason),
                expiry = escape_html(&b.format_expiry_utc()),
                actor = escape_html(&b.created_by),
                created_at = escape_html(&format_unix_utc(b.created_at)),
            ));
        }
        format!(
            "<div class=\"table-wrap\" tabindex=\"0\" role=\"region\" aria-labelledby=\"active-ident-heading\"><table><thead><tr><th>ID</th><th>Type</th><th>Target Value</th><th>Title &amp; Reason</th><th>Expires</th><th>Issued By</th><th>Action</th></tr></thead><tbody>{}</tbody></table></div>",
            rows
        )
    };

    let audit_log_html = if audit_entries.is_empty() {
        "<div class=\"empty-state\">No moderation actions have been recorded in <code>u_moderation_audit_log</code> yet.</div>".to_string()
    } else {
        let mut rows = String::new();
        for entry in &audit_entries {
            let target_id_html = if entry.target_type == "account"
                && let Ok(uid) = entry.target_id.trim().parse::<i32>()
            {
                format!(
                    "<a class=\"inline-link\" href=\"/webui/user/?uid={uid}\"><code>#{uid}</code></a>",
                    uid = uid
                )
            } else {
                format!("<code>{}</code>", escape_html(&entry.target_id))
            };
            rows.push_str(&format!(
                "<tr><td class=\"num\">{ts}</td><td><code>{actor}</code></td><td>{action}</td><td><span class=\"tag-neutral\">{target_type}</span> {target_id}</td><td><code class=\"audit-json\">{details}</code></td></tr>",
                ts = escape_html(&format_unix_utc(entry.ts)),
                actor = escape_html(&entry.actor),
                action = audit_action_badge(&entry.action),
                target_type = escape_html(&entry.target_type),
                target_id = target_id_html,
                details = escape_html(&entry.details_json),
            ));
        }
        format!(
            "<div class=\"table-wrap\" tabindex=\"0\" role=\"region\" aria-labelledby=\"audit-log-heading\"><table><thead><tr><th>Timestamp</th><th>Actor</th><th>Action</th><th>Target</th><th>Details JSON</th></tr></thead><tbody>{}</tbody></table></div>",
            rows
        )
    };

    let selected_crash_id = query.crash_id;
    let crash_inspector_html = match selected_crash_id {
        Some(cid) => match state.userdata.get_crash_report(cid) {
            Ok(Some(report)) => {
                let insp = inspect_crash_payload(
                    &state.paths.workspace_root,
                    &report,
                    DEFAULT_CRASH_PREVIEW_MAX_BYTES,
                );
                let disk_badge = if insp.file_exists {
                    "<span class=\"tag-ok\">On disk</span>"
                } else {
                    "<span class=\"tag-neutral\">Metadata only</span>"
                };
                let download_btn = if insp.file_exists {
                    format!(
                        "<a class=\"btn btn-sm btn-primary\" href=\"/webui/telemetry/crash/{id}/download\">Download .bin</a>",
                        id = report.id
                    )
                } else {
                    String::new()
                };
                let payload_label = if insp.file_exists {
                    if insp.is_mostly_text {
                        if insp.truncated {
                            format!(
                                "Payload text (first {} of {} bytes)",
                                format_commas(insp.preview_bytes_read as i32),
                                format_commas(insp.file_size.min(i32::MAX as u64) as i32),
                            )
                        } else {
                            format!(
                                "Payload text ({} bytes)",
                                format_commas(insp.preview_bytes_read as i32)
                            )
                        }
                    } else if insp.truncated {
                        format!(
                            "Extracted readable strings (from first {} of {} binary bytes)",
                            format_commas(insp.preview_bytes_read as i32),
                            format_commas(insp.file_size.min(i32::MAX as u64) as i32),
                        )
                    } else {
                        format!(
                            "Extracted readable strings ({} binary bytes)",
                            format_commas(insp.preview_bytes_read as i32)
                        )
                    }
                } else {
                    "Stored database preview (raw .bin payload file is not on disk)".to_string()
                };
                let text_body = if insp.text_preview.trim().is_empty() {
                    "(No printable UTF-8 or ASCII strings detected in payload. Inspect the hex dump or download the raw .bin file.)".to_string()
                } else {
                    escape_html(&insp.text_preview)
                };
                let hex_open = if !insp.is_mostly_text { " open" } else { "" };
                let hex_section = if insp.hex_preview.is_empty() {
                    String::new()
                } else {
                    format!(
                        "<details style=\"margin-top:0.75rem\"{open}><summary style=\"cursor:pointer;font-weight:600;font-size:0.86rem\">Hex dump (first 2,048 bytes)</summary><pre class=\"crash-dump crash-dump-hex\">{hex}</pre></details>",
                        open = hex_open,
                        hex = escape_html(&insp.hex_preview)
                    )
                };
                let file_path_disp = if report.file_path.trim().is_empty() {
                    "<span class=\"muted\">-</span>".to_string()
                } else {
                    format!("<code>{}</code>", escape_html(report.file_path.trim()))
                };
                let client_ip_disp = if report.client_ip.trim().is_empty() {
                    "<span class=\"muted\">-</span>".to_string()
                } else {
                    format!("<code>{}</code>", escape_html(report.client_ip.trim()))
                };
                let app_id_disp = if report.app_id.trim().is_empty() {
                    "<span class=\"muted\">-</span>".to_string()
                } else {
                    format!("<code>{}</code>", escape_html(report.app_id.trim()))
                };
                let content_type_disp = if report.content_type.trim().is_empty() {
                    "<span class=\"muted\">-</span>".to_string()
                } else {
                    format!("<code>{}</code>", escape_html(report.content_type.trim()))
                };
                format!(
                    r##"<div class="crash-inspector" id="crash-inspector" role="region" aria-labelledby="crash-inspector-heading">
  <div class="panel-head" style="margin-bottom:0.5rem">
    <div>
      <h3 id="crash-inspector-heading" style="margin:0">Crash Report #{id} {source_badge} {disk_badge}</h3>
      <p class="muted" style="margin:0.2rem 0 0">{summary}</p>
    </div>
    <div class="actions-cell">
      {download_btn}
      <form method="post" action="/webui/telemetry/crash/{id}/delete" class="inline-form" data-confirm="Delete crash report #{id} and remove its local .bin payload file?">
        <button type="submit" class="btn btn-sm btn-danger">Delete</button>
      </form>
      <a class="btn btn-sm" href="/webui/moderation/?tab=crashes">Close</a>
    </div>
  </div>
  <dl class="ban-meta">
    <div><dt>Received UTC</dt><dd>{received_utc}</dd></div>
    <div><dt>Client IP</dt><dd>{client_ip}</dd></div>
    <div><dt>App ID</dt><dd>{app_id}</dd></div>
    <div><dt>Content-Type</dt><dd>{content_type}</dd></div>
    <div><dt>Payload Size</dt><dd>{size_bytes} bytes</dd></div>
    <div><dt>Local File</dt><dd>{file_path}</dd></div>
  </dl>
  <div style="margin-top:0.8rem">
    <div class="muted" style="font-size:0.82rem;font-weight:600">{payload_label}</div>
    <pre class="crash-dump">{text_body}</pre>
  </div>
  {hex_section}
</div>"##,
                    id = report.id,
                    source_badge = crash_source_badge(&report.source),
                    disk_badge = disk_badge,
                    summary = escape_html(report.summary.trim()),
                    download_btn = download_btn,
                    received_utc = escape_html(&format_unix_utc(report.received_at)),
                    client_ip = client_ip_disp,
                    app_id = app_id_disp,
                    content_type = content_type_disp,
                    size_bytes = format_commas(report.payload_size.clamp(0, i32::MAX as i64) as i32),
                    file_path = file_path_disp,
                    payload_label = escape_html(&payload_label),
                    text_body = text_body,
                    hex_section = hex_section,
                )
            }
            Ok(None) => format!(
                "<div class=\"notice notice-err\" id=\"crash-inspector\">Crash report #{} was not found (it may have been deleted or pruned).</div>",
                cid
            ),
            Err(e) => format!(
                "<div class=\"notice notice-err\" id=\"crash-inspector\">Failed to load crash report #{}: {}</div>",
                cid,
                escape_html(&e.to_string())
            ),
        },
        None => String::new(),
    };

    let crash_reports_html = if crash_reports.is_empty() {
        "<div class=\"empty-state\">No local crash reports are currently stored in <code>u_crash_reports</code>.</div>".to_string()
    } else {
        let mut rows = String::new();
        for report in &crash_reports {
            let ip_cell = if report.client_ip.trim().is_empty() {
                "<span class=\"muted\">-</span>".to_string()
            } else {
                format!("<code>{}</code>", escape_html(report.client_ip.trim()))
            };
            let app_sub = if report.app_id.trim().is_empty() {
                String::new()
            } else {
                format!(
                    "<div class=\"muted\" style=\"font-size:0.8rem\"><code>{}</code></div>",
                    escape_html(report.app_id.trim())
                )
            };
            let summary_text = if report.summary.trim().is_empty() {
                "-".to_string()
            } else {
                escape_html(report.summary.trim())
            };
            let preview_trimmed = report.body_preview.trim();
            let preview_html = if preview_trimmed.is_empty()
                || preview_trimmed == report.summary.trim()
            {
                String::new()
            } else {
                format!(
                    "<div class=\"muted\" style=\"margin-top:0.2rem\"><code class=\"audit-json\">{}</code></div>",
                    escape_html(&truncate_identifier(preview_trimmed, 240))
                )
            };
            let has_disk_file =
                resolve_safe_crash_payload_path(&state.paths.workspace_root, &report.file_path)
                    .is_some();
            let dl_action = if has_disk_file {
                format!(
                    "<a class=\"btn btn-sm\" href=\"/webui/telemetry/crash/{id}/download\">.bin</a>",
                    id = report.id
                )
            } else {
                String::new()
            };
            let row_class = if selected_crash_id == Some(report.id) {
                " class=\"row-selected\""
            } else {
                ""
            };
            rows.push_str(&format!(
                "<tr{row_class}><td class=\"num\"><a class=\"inline-link\" href=\"/webui/moderation/?tab=crashes&amp;crash_id={id}#crash-inspector\">#{id}</a></td><td class=\"num\">{received_utc}</td><td>{source_badge}{app_sub}</td><td>{ip_cell}</td><td class=\"num\">{size_bytes}</td><td><strong>{summary}</strong>{preview_html}</td><td class=\"actions-cell\"><a class=\"btn btn-sm\" href=\"/webui/moderation/?tab=crashes&amp;crash_id={id}#crash-inspector\">Inspect</a>{dl_action}<form method=\"post\" action=\"/webui/telemetry/crash/{id}/delete\" class=\"inline-form\" data-confirm=\"Delete crash report #{id} and remove its local .bin payload file?\"><button type=\"submit\" class=\"btn btn-sm btn-danger\">Delete</button></form></td></tr>",
                row_class = row_class,
                id = report.id,
                received_utc = escape_html(&format_unix_utc(report.received_at)),
                source_badge = crash_source_badge(&report.source),
                app_sub = app_sub,
                ip_cell = ip_cell,
                size_bytes = format_commas(report.payload_size.clamp(0, i32::MAX as i64) as i32),
                summary = summary_text,
                preview_html = preview_html,
                dl_action = dl_action,
            ));
        }
        format!(
            "<div class=\"table-wrap\" tabindex=\"0\" role=\"region\" aria-labelledby=\"crash-reports-heading\"><table><thead><tr><th>ID</th><th>Received UTC</th><th>Source</th><th>Client IP</th><th>Size (bytes)</th><th>Summary / Preview</th><th>Actions</th></tr></thead><tbody>{}</tbody></table></div>",
            rows
        )
    };

    let tab_attrs = |key: &str| -> (&'static str, &'static str, &'static str, &'static str) {
        if active_tab == key {
            ("true", "0", " focusgroupstart", "")
        } else {
            ("false", "-1", "", " hidden=\"until-found\"")
        }
    };
    let (ac_aria, ac_ti, ac_fg, ac_hid) = tab_attrs("accounts");
    let (id_aria, id_ti, id_fg, id_hid) = tab_attrs("identifiers");
    let (au_aria, au_ti, au_fg, au_hid) = tab_attrs("audit");
    let (cr_aria, cr_ti, cr_fg, cr_hid) = tab_attrs("crashes");

    let main_html = format!(
        r##"  <div class="page-head">
    <div class="page-head-text">
      <h1>Moderation &amp; Audit</h1>
      <p class="lead">Manage active account bans, IP and device identifier restrictions, immutable audit logs, and local client crash reports.</p>
    </div>
  </div>
  {notice_html}

  <section class="panel" aria-labelledby="mod-summary-heading">
    <h2 id="mod-summary-heading">Live Enforcement Summary</h2>
    <div class="stat-grid">
      <div class="stat"><div class="stat-label">Total Active Bans</div><div class="stat-value">{total_active_bans}</div></div>
      <div class="stat"><div class="stat-label">Identifier Bans</div><div class="stat-value">{ident_ban_count}</div></div>
      <div class="stat"><div class="stat-label">Audit Log Entries</div><div class="stat-value">{audit_count}</div></div>
      <div class="stat"><div class="stat-label">Local Crash Reports</div><div class="stat-value">{crash_report_count}</div></div>
    </div>
  </section>

  <div class="tabs-wrap" data-tabs>
    <div class="tablist" role="tablist" aria-label="Moderation sections" focusgroup="tablist nomemory">
      <button type="button" class="tab-btn" role="tab" id="tab-mod-accounts" data-tab-key="accounts" aria-controls="panel-mod-accounts" aria-selected="{ac_aria}" tabindex="{ac_ti}"{ac_fg}>Account Bans <span class="tab-count">{acct_ban_count}</span></button>
      <button type="button" class="tab-btn" role="tab" id="tab-mod-identifiers" data-tab-key="identifiers" aria-controls="panel-mod-identifiers" aria-selected="{id_aria}" tabindex="{id_ti}"{id_fg}>Identifier Bans <span class="tab-count">{ident_ban_count}</span></button>
      <button type="button" class="tab-btn" role="tab" id="tab-mod-audit" data-tab-key="audit" aria-controls="panel-mod-audit" aria-selected="{au_aria}" tabindex="{au_ti}"{au_fg}>Audit Log <span class="tab-count">{audit_count}</span></button>
      <button type="button" class="tab-btn" role="tab" id="tab-mod-crashes" data-tab-key="crashes" aria-controls="panel-mod-crashes" aria-selected="{cr_aria}" tabindex="{cr_ti}"{cr_fg}>Crash Reports <span class="tab-count">{crash_report_count}</span></button>
    </div>

    <div role="tabpanel" id="panel-mod-accounts" aria-labelledby="tab-mod-accounts"{ac_hid}>
      <div class="tabpanel-inner">
        <section class="panel" aria-labelledby="account-bans-heading">
          <div class="panel-head">
            <h2 id="account-bans-heading">Active Account Bans ({acct_ban_count})</h2>
            <a class="btn btn-sm" href="/webui/user/">Manage Accounts</a>
          </div>
          {account_bans_html}
        </section>
      </div>
    </div>

    <div role="tabpanel" id="panel-mod-identifiers" aria-labelledby="tab-mod-identifiers"{id_hid}>
      <div class="tabpanel-inner">
        <section class="panel" aria-labelledby="identifier-bans-heading">
          <h2 id="identifier-bans-heading">Identifier Bans (IP / Device)</h2>
          <div class="notice notice-warn" role="note">
            <strong>Loopback protection active:</strong> Localhost IP targets (<code>127.0.0.1</code>, <code>::1</code>, <code>localhost</code>) are rejected to protect local USB ADB reverse play.
          </div>

          <details class="disclosure disclosure-nested">
            <summary id="create-ident-heading">
              <span class="summary-title">Add Identifier Ban</span>
              <span class="summary-meta">IP, Resemara ID, or Device Token</span>
            </summary>
            <div class="disclosure-body">
              <form method="post" action="/webui/moderation/ban_identifier" aria-labelledby="create-ident-heading">
                <div class="form-grid">
                  <div class="field">
                    <label for="ident_target_type">Identifier type</label>
                    <select id="ident_target_type" name="target_type" required>
                      <option value="ip">IP address (ip)</option>
                      <option value="resemara_id">Resemara ID (resemara_id)</option>
                      <option value="device_token">Device token (device_token)</option>
                    </select>
                  </div>
                  <div class="field">
                    <label for="ident_target_value">Target value (required)</label>
                    <input id="ident_target_value" name="target_value" maxlength="256" autocorrect="off" autocapitalize="none" spellcheck="false" placeholder="e.g. 203.0.113.42 or device ID" required>
                  </div>
                  <div class="field">
                    <label for="ident_duration">Duration</label>
                    <select id="ident_duration" name="duration" required>
                      {duration_options}
                    </select>
                  </div>
                  <div class="field">
                    <label for="ident_title">Notice title</label>
                    <input id="ident_title" name="title" maxlength="120" value="Access Restricted">
                  </div>
                  <div class="field field-wide">
                    <label for="ident_reason">Reason (required)</label>
                    <input id="ident_reason" name="reason" maxlength="500" placeholder="Reason shown to blocked clients and recorded in audit log" required>
                  </div>
                </div>
                <div class="btn-row">
                  <button type="submit" class="btn btn-danger">Add Identifier Ban</button>
                </div>
              </form>
            </div>
          </details>

          <h3 id="active-ident-heading">Active Identifier Bans ({ident_ban_count})</h3>
          {identifier_bans_html}
        </section>
      </div>
    </div>

    <div role="tabpanel" id="panel-mod-audit" aria-labelledby="tab-mod-audit"{au_hid}>
      <div class="tabpanel-inner">
        <section class="panel" aria-labelledby="audit-log-heading">
          <div class="panel-head">
            <h2 id="audit-log-heading">Moderation Audit Log</h2>
            <span class="tag-neutral">Latest {audit_count}</span>
          </div>
          {audit_log_html}
        </section>
      </div>
    </div>

    <div role="tabpanel" id="panel-mod-crashes" aria-labelledby="tab-mod-crashes"{cr_hid}>
      <div class="tabpanel-inner">
        <section class="panel" id="crash-reports" aria-labelledby="crash-reports-heading">
          <div class="panel-head">
            <div>
              <h2 id="crash-reports-heading">Local Client Crash Reports ({crash_shown_count} of {crash_report_count})</h2>
              <p class="muted" style="margin:0.25rem 0 0">Telemetry policy: {telemetry_mode_badge} | Retention: <strong>{crash_retention_days} days</strong></p>
            </div>
            <div class="actions-cell">
              <a class="btn btn-sm" href="/webui/settings/#telemetry-settings">Telemetry Settings</a>
              <form method="post" action="/webui/telemetry/purge" class="inline-form" data-confirm="Purge all stored local crash reports and delete crashes/*.bin payload files permanently?">
                <button type="submit" class="btn btn-sm btn-danger">Purge Crash Logs</button>
              </form>
            </div>
          </div>
          {crash_inspector_html}
          {crash_reports_html}
        </section>
      </div>
    </div>
  </div>"##,
        notice_html = notice_html,
        total_active_bans = format_commas(total_active_bans as i32),
        acct_ban_count = format_commas(active_account_bans.len() as i32),
        ident_ban_count = format_commas(active_identifier_bans.len() as i32),
        audit_count = format_commas(audit_entries.len() as i32),
        crash_report_count = format_commas(crash_report_count.clamp(0, i32::MAX as i64) as i32),
        crash_shown_count = format_commas(crash_reports.len() as i32),
        ac_aria = ac_aria,
        ac_ti = ac_ti,
        ac_fg = ac_fg,
        ac_hid = ac_hid,
        id_aria = id_aria,
        id_ti = id_ti,
        id_fg = id_fg,
        id_hid = id_hid,
        au_aria = au_aria,
        au_ti = au_ti,
        au_fg = au_fg,
        au_hid = au_hid,
        cr_aria = cr_aria,
        cr_ti = cr_ti,
        cr_fg = cr_fg,
        cr_hid = cr_hid,
        telemetry_mode_badge = telemetry_mode_badge,
        crash_retention_days = cfg.crash_retention_days.clamp(1, 365),
        account_bans_html = account_bans_html,
        duration_options = DURATION_SELECT_OPTIONS,
        identifier_bans_html = identifier_bans_html,
        audit_log_html = audit_log_html,
        crash_inspector_html = crash_inspector_html,
        crash_reports_html = crash_reports_html,
    );
    let footer = format!(
        "Database file: <code>{}</code>",
        escape_html(&state.paths.userdata_db.display().to_string())
    );
    let html = render_auth_page(
        NavPage::Moderation,
        &auth.username,
        "Moderation &amp; Audit",
        &main_html,
        &footer,
        CONFIRM_FORM_SCRIPT,
    );
    html_response_no_store(StatusCode::OK, html)
}

#[derive(Debug, Default, Deserialize)]
struct NoticesQuery {
    #[serde(default)]
    tab: Option<String>,
    #[serde(default)]
    edit: Option<i32>,
    #[serde(default)]
    edit_skit: Option<i32>,
    #[serde(default)]
    msg: Option<String>,
    #[serde(default)]
    err: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TheaterSettingsForm {
    #[serde(default)]
    mode: String,
    #[serde(default)]
    pinned_id: String,
    #[serde(default)]
    include_official: String,
}

#[derive(Debug, Deserialize)]
struct TheaterSkitForm {
    #[serde(default)]
    daily_theater_id: Option<i32>,
    #[serde(default)]
    title: String,
    #[serde(default)]
    date: String,
    #[serde(default)]
    lang: String,
    #[serde(default)]
    enabled: Option<String>,
    #[serde(default)]
    detail_text: String,
}

#[derive(Debug, Deserialize)]
struct TheaterIdForm {
    daily_theater_id: i32,
}

fn theater_redirect(msg: Option<&str>, err: Option<&str>, edit_skit: Option<i32>) -> Response {
    let mut params = vec!["tab=theater".to_string()];
    if let Some(id) = edit_skit {
        params.push(format!("edit_skit={id}"));
    }
    if let Some(m) = msg {
        params.push(format!("msg={}", url_encode_query(m)));
    }
    if let Some(e) = err {
        params.push(format!("err={}", url_encode_query(e)));
    }
    Redirect::to(&format!("/webui/notices/?{}", params.join("&"))).into_response()
}

fn parse_theater_ymd(raw: &str) -> Option<(i32, i32, i32)> {
    let parts: Vec<&str> = raw.trim().split('-').collect();
    if parts.len() != 3 {
        return None;
    }
    let y = parts[0].parse::<i32>().ok()?;
    let m = parts[1].parse::<i32>().ok()?;
    let d = parts[2].parse::<i32>().ok()?;
    if !(2019..=2100).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some((y, m, d))
}

const DAILY_THEATER_SCRIPT: &str = r#"<script>
(function () {
  var modeSelect = document.getElementById('dt_mode');
  var pinWrap = document.getElementById('dt_pin_wrap');
  function syncMode() {
    if (!modeSelect || !pinWrap) return;
    pinWrap.classList.toggle('hidden', modeSelect.value !== 'pinned');
  }
  if (modeSelect) {
    modeSelect.addEventListener('change', syncMode);
    syncMode();
  }

  var pinFilter = document.getElementById('dt_pin_filter');
  var pinSelect = document.getElementById('dt_pinned_id');
  var pinCount = document.getElementById('dt_pin_count');
  if (pinFilter && pinSelect) {
    var allPinOptions = Array.prototype.map.call(pinSelect.options, function (opt) {
      return { value: opt.value, label: opt.textContent || '' };
    });
    function filterPinOptions() {
      var q = pinFilter.value.trim().toLowerCase();
      var currentVal = pinSelect.value;
      var shown = 0;
      pinSelect.innerHTML = '';
      for (var i = 0; i < allPinOptions.length; i++) {
        var item = allPinOptions[i];
        var keep = !q || item.label.toLowerCase().indexOf(q) !== -1 || item.value === currentVal;
        if (!keep) continue;
        var opt = document.createElement('option');
        opt.value = item.value;
        opt.textContent = item.label;
        if (item.value === currentVal) opt.selected = true;
        pinSelect.appendChild(opt);
        shown++;
      }
      if (pinCount) {
        pinCount.textContent = shown + ' of ' + allPinOptions.length + ' skits';
      }
    }
    pinFilter.addEventListener('input', filterPinOptions);
    filterPinOptions();
  }

  var formEl = document.getElementById('dt_composer_form');
  var titleInput = document.getElementById('dt_title');
  var addBtn = document.getElementById('dt_add_line_btn');
  var sampleBtn = document.getElementById('dt_sample_btn');
  var speakerSel = document.getElementById('dt_speaker');
  var lineInput = document.getElementById('dt_line_input');
  var scriptList = document.getElementById('dt_script_list');
  var scriptStatus = document.getElementById('dt_script_status');
  var bodyArea = document.getElementById('dt_detail_text');
  if (!speakerSel || !lineInput || !scriptList || !bodyArea) return;

  var speakerLabels = {};
  for (var si = 0; si < speakerSel.options.length; si++) {
    var sOpt = speakerSel.options[si];
    speakerLabels[sOpt.value] = sOpt.getAttribute('data-name') || sOpt.textContent || 'Narration';
  }

  var lines = [];
  var editingIdx = null;
  var activeEditInput = null;
  var activeEditSpeaker = null;

  function parseMarkup(raw) {
    var result = [];
    if (!raw || !raw.trim()) return result;
    var chunks = raw.split('<:dt_line_end/>');
    for (var i = 0; i < chunks.length; i++) {
      var seg = chunks[i].trim();
      if (!seg) continue;
      var m = seg.match(/^<:(th_ch\d{4})\/>([\s\S]*)$/);
      if (m) {
        var tag = '<:' + m[1] + '/>';
        var txt = m[2].trim();
        if (txt) result.push({ tag: tag, text: txt });
      } else {
        var sub = seg.split(/\r?\n/);
        for (var j = 0; j < sub.length; j++) {
          var plain = sub[j].trim();
          if (plain) result.push({ tag: '', text: plain });
        }
      }
    }
    return result;
  }

  function serializeLines() {
    return lines.map(function (item) {
      return (item.tag || '') + item.text + '<:dt_line_end/>';
    }).join('\n');
  }

  function syncTextareaFromLines() {
    bodyArea.value = serializeLines();
  }

  function commitActiveEdit() {
    if (editingIdx === null || !activeEditInput || !activeEditSpeaker) return true;
    var nextText = activeEditInput.value.trim();
    if (!nextText) return false;
    lines[editingIdx] = {
      tag: activeEditSpeaker.value || '',
      text: nextText
    };
    editingIdx = null;
    activeEditInput = null;
    activeEditSpeaker = null;
    syncTextareaFromLines();
    renderScript();
    return true;
  }

  function renderScript() {
    scriptList.innerHTML = '';
    activeEditInput = null;
    activeEditSpeaker = null;
    if (scriptStatus) {
      scriptStatus.textContent = lines.length === 1 ? '1 line' : lines.length + ' lines';
    }
    if (lines.length === 0) {
      var empty = document.createElement('div');
      empty.className = 'empty-state';
      empty.style.padding = '0.9rem';
      empty.textContent = 'No dialogue lines yet. Choose a speaker above and add a line, or click Load sample to see how a skit works.';
      scriptList.appendChild(empty);
      return;
    }
    for (var i = 0; i < lines.length; i++) {
      (function (idx) {
        var item = lines[idx];
        var row = document.createElement('div');
        row.style.cssText = 'display:flex;align-items:center;justify-content:space-between;gap:0.6rem;padding:0.55rem 0.7rem;border:1px solid var(--border);border-radius:var(--radius-sm);background:var(--surface-2);flex-wrap:wrap';

        if (editingIdx === idx) {
          var editWrap = document.createElement('div');
          editWrap.style.cssText = 'display:flex;align-items:center;gap:0.5rem;flex-wrap:wrap;width:100%';

          var editSpeaker = document.createElement('select');
          editSpeaker.style.cssText = 'flex:0 1 200px';
          for (var oi = 0; oi < speakerSel.options.length; oi++) {
            var srcOpt = speakerSel.options[oi];
            var cloneOpt = document.createElement('option');
            cloneOpt.value = srcOpt.value;
            cloneOpt.textContent = srcOpt.textContent;
            if (srcOpt.value === (item.tag || '')) cloneOpt.selected = true;
            editSpeaker.appendChild(cloneOpt);
          }

          var editInput = document.createElement('input');
          editInput.type = 'text';
          editInput.value = item.text;
          editInput.style.cssText = 'flex:1 1 240px';
          editInput.setAttribute('aria-label', 'Edit line ' + (idx + 1) + ' dialogue');

          activeEditSpeaker = editSpeaker;
          activeEditInput = editInput;

          var editActions = document.createElement('div');
          editActions.style.cssText = 'display:flex;gap:0.35rem;flex-shrink:0';

          var saveBtn = document.createElement('button');
          saveBtn.type = 'button';
          saveBtn.className = 'btn btn-sm btn-primary';
          saveBtn.textContent = 'Save';
          saveBtn.addEventListener('click', function () {
            if (!commitActiveEdit()) {
              editInput.focus();
            }
          });

          var cancelBtn = document.createElement('button');
          cancelBtn.type = 'button';
          cancelBtn.className = 'btn btn-sm';
          cancelBtn.textContent = 'Cancel';
          cancelBtn.addEventListener('click', function () {
            editingIdx = null;
            renderScript();
          });

          editInput.addEventListener('keydown', function (ev) {
            if (ev.key === 'Enter') {
              ev.preventDefault();
              commitActiveEdit();
            } else if (ev.key === 'Escape') {
              ev.preventDefault();
              editingIdx = null;
              renderScript();
            }
          });

          editActions.appendChild(saveBtn);
          editActions.appendChild(cancelBtn);
          editWrap.appendChild(editSpeaker);
          editWrap.appendChild(editInput);
          editWrap.appendChild(editActions);
          row.appendChild(editWrap);
          scriptList.appendChild(row);
          setTimeout(function () { editInput.focus(); }, 0);
          return;
        }

        var left = document.createElement('div');
        left.style.cssText = 'display:flex;align-items:baseline;gap:0.55rem;min-width:0;flex:1 1 240px';

        var num = document.createElement('span');
        num.className = 'muted';
        num.style.cssText = 'font-family:var(--font-mono);font-size:0.8rem;flex-shrink:0';
        num.textContent = (idx + 1) + '.';

        var badge = document.createElement('span');
        badge.className = item.tag ? 'tag-ok' : 'tag-neutral';
        badge.style.flexShrink = '0';
        badge.textContent = speakerLabels[item.tag] || (item.tag ? item.tag : 'Narration');

        var textEl = document.createElement('span');
        textEl.style.cssText = 'word-break:break-word;font-size:0.9rem';
        textEl.textContent = item.text;

        left.appendChild(num);
        left.appendChild(badge);
        left.appendChild(textEl);

        var actions = document.createElement('div');
        actions.style.cssText = 'display:flex;gap:0.35rem;flex-shrink:0';

        var editBtn = document.createElement('button');
        editBtn.type = 'button';
        editBtn.className = 'btn btn-sm';
        editBtn.textContent = 'Edit';
        editBtn.addEventListener('click', function () {
          editingIdx = idx;
          renderScript();
        });

        var upBtn = document.createElement('button');
        upBtn.type = 'button';
        upBtn.className = 'btn btn-sm';
        upBtn.textContent = 'Up';
        upBtn.disabled = idx === 0;
        upBtn.addEventListener('click', function () {
          if (idx <= 0) return;
          var tmp = lines[idx - 1];
          lines[idx - 1] = lines[idx];
          lines[idx] = tmp;
          if (editingIdx === idx) editingIdx = idx - 1;
          else if (editingIdx === idx - 1) editingIdx = idx;
          syncTextareaFromLines();
          renderScript();
        });

        var downBtn = document.createElement('button');
        downBtn.type = 'button';
        downBtn.className = 'btn btn-sm';
        downBtn.textContent = 'Down';
        downBtn.disabled = idx === lines.length - 1;
        downBtn.addEventListener('click', function () {
          if (idx >= lines.length - 1) return;
          var tmp = lines[idx + 1];
          lines[idx + 1] = lines[idx];
          lines[idx] = tmp;
          if (editingIdx === idx) editingIdx = idx + 1;
          else if (editingIdx === idx + 1) editingIdx = idx;
          syncTextareaFromLines();
          renderScript();
        });

        var delBtn = document.createElement('button');
        delBtn.type = 'button';
        delBtn.className = 'btn btn-sm btn-danger';
        delBtn.textContent = 'Remove';
        delBtn.addEventListener('click', function () {
          lines.splice(idx, 1);
          if (editingIdx === idx) editingIdx = null;
          else if (editingIdx !== null && editingIdx > idx) editingIdx--;
          syncTextareaFromLines();
          renderScript();
        });

        actions.appendChild(editBtn);
        actions.appendChild(upBtn);
        actions.appendChild(downBtn);
        actions.appendChild(delBtn);

        row.appendChild(left);
        row.appendChild(actions);
        scriptList.appendChild(row);
      })(i);
    }
  }

  function addCurrentLine() {
    var text = lineInput.value.trim();
    if (!text) return false;
    lines.push({ tag: speakerSel.value || '', text: text });
    syncTextareaFromLines();
    renderScript();
    lineInput.value = '';
    lineInput.focus();
    return true;
  }

  if (addBtn) {
    addBtn.addEventListener('click', addCurrentLine);
  }
  lineInput.addEventListener('keydown', function (ev) {
    if (ev.key === 'Enter') {
      ev.preventDefault();
      addCurrentLine();
    }
  });
  if (sampleBtn) {
    sampleBtn.addEventListener('click', function () {
      if (titleInput && !titleInput.value.trim()) {
        titleInput.value = 'Clubroom Welcome!';
      }
      editingIdx = null;
      lines = [
        { tag: '<:th_ch0001/>', text: 'Welcome back to our private server! Ready for today\'s live show?' },
        { tag: '<:th_ch0202/>', text: 'Hehe, Kasumin already polished the stage lights for everyone!' },
        { tag: '<:th_ch0209/>', text: 'Rina-chan Board says: "Have fun!"' }
      ];
      syncTextareaFromLines();
      renderScript();
    });
  }
  bodyArea.addEventListener('input', function () {
    editingIdx = null;
    lines = parseMarkup(bodyArea.value);
    renderScript();
  });
  if (formEl) {
    formEl.addEventListener('submit', function (ev) {
      if (editingIdx !== null && !commitActiveEdit()) {
        ev.preventDefault();
        if (activeEditInput) activeEditInput.focus();
        return;
      }
      if (!bodyArea.value.trim() && lineInput.value.trim()) {
        addCurrentLine();
      }
      if (!bodyArea.value.trim()) {
        ev.preventDefault();
        lineInput.focus();
        if (scriptStatus) {
          scriptStatus.textContent = 'Add at least one dialogue line before saving.';
        }
      }
    });
  }

  lines = parseMarkup(bodyArea.value);
  renderScript();
})();
</script>"#;

#[derive(Debug, Deserialize)]
struct NoticeProfileForm {
    #[serde(default)]
    group_name: String,
    #[serde(default)]
    rules_text: String,
    #[serde(default)]
    community_text: String,
    #[serde(default)]
    show_rules_notice: String,
}

#[derive(Debug, Deserialize)]
struct NoticeEntryForm {
    #[serde(default)]
    notice_id: Option<i32>,
    #[serde(default = "default_notice_category_one")]
    category: i32,
    #[serde(default)]
    show_in_new: Option<String>,
    #[serde(default)]
    is_new: Option<String>,
    #[serde(default)]
    is_pinned: Option<String>,
    #[serde(default)]
    title: String,
    #[serde(default)]
    detail_text: String,
}

#[derive(Debug, Deserialize)]
struct NoticeDeleteForm {
    notice_id: i32,
}

fn default_notice_category_one() -> i32 {
    NOTICE_CATEGORY_TEAM
}

fn notice_category_badge(category: i32) -> String {
    let cls = match category {
        NOTICE_CATEGORY_TEAM => "tag-ok",
        NOTICE_CATEGORY_SCOUT => "tag-skip",
        NOTICE_CATEGORY_EVENT => "tag-err",
        NOTICE_CATEGORY_SHOP => "tag-neutral",
        _ => "tag-neutral",
    };
    format!(
        "<span class=\"{cls}\">{}</span>",
        escape_html(notice_category_label(category))
    )
}

fn notices_redirect(msg: Option<&str>, err: Option<&str>, edit_id: Option<i32>) -> Response {
    let mut params = Vec::new();
    if let Some(id) = edit_id {
        params.push(format!("edit={id}"));
    }
    if let Some(m) = msg {
        params.push(format!("msg={}", url_encode_query(m)));
    }
    if let Some(e) = err {
        params.push(format!("err={}", url_encode_query(e)));
    }
    let target = if params.is_empty() {
        "/webui/notices/".to_string()
    } else {
        format!("/webui/notices/?{}", params.join("&"))
    };
    Redirect::to(&target).into_response()
}

fn checkbox_truthy(val: Option<&str>) -> bool {
    matches!(val.map(str::trim), Some("1" | "true" | "on" | "yes"))
}

async fn notices_console(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Query(query): Query<NoticesQuery>,
) -> Response {
    let profile = state.userdata.get_notice_profile().unwrap_or_default();
    let entries = state.userdata.list_in_game_notices().unwrap_or_default();
    let editing = query
        .edit
        .and_then(|id| entries.iter().find(|n| n.notice_id == id).cloned());

    let mut banner = String::new();
    if let Some(msg) = query.msg.as_deref().filter(|s| !s.trim().is_empty()) {
        banner.push_str(&format!(
            "<div class=\"notice notice-ok\" role=\"status\">{}</div>",
            escape_html(msg)
        ));
    }
    if let Some(err) = query.err.as_deref().filter(|s| !s.trim().is_empty()) {
        banner.push_str(&format!(
            "<div class=\"notice notice-err\" role=\"alert\">{}</div>",
            escape_html(err)
        ));
    }

    let group_display = escape_html(profile.effective_group_name());
    let badge_html = escape_html(POWERED_BY_BADGE);
    let show_rules_on = if profile.show_rules_notice {
        "selected"
    } else {
        ""
    };
    let show_rules_off = if !profile.show_rules_notice {
        "selected"
    } else {
        ""
    };

    let (form_heading, form_action, submit_label, edit_hidden_input, cancel_edit_link) =
        if let Some(ref e) = editing {
            (
                format!("Edit Notice #{}", e.notice_id),
                "/webui/notices/update",
                "Save notice changes",
                format!(
                    "<input type=\"hidden\" name=\"notice_id\" value=\"{}\">",
                    e.notice_id
                ),
                "<a class=\"btn\" href=\"/webui/notices/\">Cancel edit</a>".to_string(),
            )
        } else {
            (
                "Add In-Game Notice".to_string(),
                "/webui/notices/create",
                "Add notice",
                String::new(),
                String::new(),
            )
        };

    let edit_cat = editing
        .as_ref()
        .map(|n| n.category)
        .unwrap_or(NOTICE_CATEGORY_TEAM);
    let edit_title = editing.as_ref().map(|n| n.title.as_str()).unwrap_or("");
    let edit_body = editing
        .as_ref()
        .map(|n| n.detail_text.as_str())
        .unwrap_or("");
    let edit_show_new = editing.as_ref().map(|n| n.show_in_new).unwrap_or(true);
    let edit_is_pinned = editing.as_ref().map(|n| n.is_pinned).unwrap_or(false);
    let edit_is_new = editing.as_ref().map(|n| n.is_new).unwrap_or(false);

    let mut rows_html = String::new();
    // Dedicated pinned Rules & Community entry (#1000)
    let rules_preview_status = if profile.show_rules_notice {
        "<span class=\"tag-ok\">Live in-game</span>"
    } else {
        "<span class=\"tag-neutral\">Hidden</span>"
    };
    let rules_notice_preview = profile.to_in_game_notice();
    let rules_snippet: String = rules_notice_preview
        .detail_text
        .lines()
        .take(3)
        .collect::<Vec<_>>()
        .join(" | ");
    rows_html.push_str(&format!(
        "<tr>\
           <td><code>#{id}</code></td>\
           <td>{cat}</td>\
           <td><strong>{title}</strong><div class=\"muted\" style=\"font-size:0.84rem;margin-top:0.2rem\">{snippet}</div></td>\
           <td>{status} <span class=\"tag-ok\">{badge}</span> <span class=\"tag-neutral\">Pinned</span></td>\
           <td class=\"num\">{updated}</td>\
           <td class=\"actions-cell\"><a class=\"btn btn-sm\" href=\"#group-rules-panel\">Edit branding</a></td>\
         </tr>",
        id = RULES_COMMUNITY_NOTICE_ID,
        cat = notice_category_badge(NOTICE_CATEGORY_TEAM),
        title = escape_html(&rules_notice_preview.title),
        snippet = escape_html(&truncate_identifier(&rules_snippet, 120)),
        status = rules_preview_status,
        badge = badge_html,
        updated = escape_html(&format_unix_utc(profile.updated_at)),
    ));

    for entry in &entries {
        let mut flags = Vec::new();
        if entry.show_in_new {
            flags.push("<span class=\"tag-neutral\">New tab</span>");
        }
        if entry.is_pinned {
            flags.push("<span class=\"tag-ok\">Pinned</span>");
        }
        if entry.is_new {
            flags.push("<span class=\"tag-skip\">NEW</span>");
        }
        let flags_html = if flags.is_empty() {
            "<span class=\"muted\">Category only</span>".to_string()
        } else {
            flags.join(" ")
        };
        let snippet_raw: String = entry
            .detail_text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .take(2)
            .collect::<Vec<_>>()
            .join(" ");
        let active_row = if editing
            .as_ref()
            .is_some_and(|e| e.notice_id == entry.notice_id)
        {
            " class=\"row-selected\""
        } else {
            ""
        };
        rows_html.push_str(&format!(
            "<tr{active_row}>\
               <td><code>#{id}</code></td>\
               <td>{cat}</td>\
               <td><strong>{title}</strong><div class=\"muted\" style=\"font-size:0.84rem;margin-top:0.2rem\">{snippet}</div></td>\
               <td>{flags}</td>\
               <td class=\"num\">{pub_at}</td>\
               <td class=\"actions-cell\">\
                 <a class=\"btn btn-sm\" href=\"/webui/notices/?edit={id}#notice-editor\">Edit</a>\
                 <form method=\"post\" action=\"/webui/notices/delete\" class=\"inline-form\" data-confirm=\"Delete notice #{id} ({title_attr})?\">\
                   <input type=\"hidden\" name=\"notice_id\" value=\"{id}\">\
                   <button type=\"submit\" class=\"btn btn-sm btn-danger\">Delete</button>\
                 </form>\
               </td>\
             </tr>",
            active_row = active_row,
            id = entry.notice_id,
            cat = notice_category_badge(entry.category),
            title = escape_html(&entry.title),
            title_attr = escape_html(&truncate_identifier(&entry.title, 48)),
            snippet = escape_html(&truncate_identifier(&snippet_raw, 120)),
            flags = flags_html,
            pub_at = escape_html(&format_unix_utc(entry.published_at)),
        ));
    }

    let total_live = entries.len() + usize::from(profile.show_rules_notice);
    let theater_tab_active = query.tab.as_deref() == Some("theater") || query.edit_skit.is_some();
    let dt_store = &state.locales.custom_daily_theater;
    let dt_settings = dt_store.get_settings().unwrap_or_default();
    let dt_skits = dt_store.list_skits().unwrap_or_default();
    let dt_official_count = state
        .locales
        .serverdata
        .daily_theaters
        .get("en")
        .map(HashMap::len)
        .unwrap_or(0);
    let dt_today = dt_store.resolve_today_skit(
        &state.locales.serverdata,
        "en",
        Utc::now().timestamp(),
    );
    let dt_today_html = match dt_today {
        Some(t) => {
            let src_badge = if t.daily_theater_id >= CUSTOM_DAILY_THEATER_ID_START {
                "<span class=\"tag-ok\">Custom</span>"
            } else {
                "<span class=\"tag-neutral\">Official</span>"
            };
            format!(
                "<div class=\"status-bar\" style=\"margin:0 0 0.9rem;display:flex;flex-wrap:wrap;justify-content:space-between;align-items:center;gap:0.5rem\"><span><strong>Today's Home skit:</strong> <code>#{}</code> {} ({:04}-{:02}-{:02})</span>{}</div>",
                t.daily_theater_id,
                escape_html(&t.title),
                t.year,
                t.month,
                t.day,
                src_badge
            )
        }
        None => "<div class=\"notice notice-warn\" role=\"status\">No skit available for current settings. Enable official archive or create an enabled custom skit.</div>".to_string(),
    };
    let dt_editing = query
        .edit_skit
        .and_then(|id| dt_skits.iter().find(|s| s.daily_theater_id == id).cloned());
    let (dt_form_heading, dt_form_action, dt_submit_label, dt_edit_hidden, dt_cancel_link) =
        if let Some(ref s) = dt_editing {
            (
                format!("Edit Custom Skit #{}", s.daily_theater_id),
                "/webui/notices/theater/update",
                "Update skit",
                format!(
                    "<input type=\"hidden\" name=\"daily_theater_id\" value=\"{}\">",
                    s.daily_theater_id
                ),
                "<a class=\"btn\" href=\"/webui/notices/?tab=theater\">Cancel edit</a>".to_string(),
            )
        } else {
            (
                "Create Custom Skit".to_string(),
                "/webui/notices/theater/create",
                "Create custom skit",
                String::new(),
                String::new(),
            )
        };
    let now_utc = Utc::now();
    let default_ymd = format!(
        "{:04}-{:02}-{:02}",
        now_utc.year(),
        now_utc.month(),
        now_utc.day()
    );
    let dt_edit_title = dt_editing.as_ref().map(|s| s.title.as_str()).unwrap_or("");
    let dt_edit_date = dt_editing
        .as_ref()
        .map(|s| format!("{:04}-{:02}-{:02}", s.year, s.month, s.day))
        .unwrap_or(default_ymd);
    let dt_edit_lang = dt_editing.as_ref().map(|s| s.lang.as_str()).unwrap_or("all");
    let dt_edit_enabled = dt_editing.as_ref().map(|s| s.enabled).unwrap_or(true);
    let dt_edit_body = dt_editing
        .as_ref()
        .map(|s| s.detail_text.as_str())
        .unwrap_or("");
    let mut dt_speaker_options = String::from(
        "<option value=\"\" data-name=\"Narration\">Narration (no speaker icon)</option>",
    );
    for &(mid, name, tag) in DAILY_THEATER_SPEAKERS {
        dt_speaker_options.push_str(&format!(
            "<option value=\"{tag}\" data-name=\"{name}\">{name} (#{mid:03})</option>",
            tag = escape_html(tag),
            name = escape_html(name),
            mid = mid
        ));
    }

    let mut dt_pin_options = String::new();
    let selected_pin_id = dt_settings.pinned_id;
    let mut pin_entries: Vec<(i32, bool, String, i32, i32, i32)> = Vec::new();
    for s in &dt_skits {
        pin_entries.push((
            s.daily_theater_id,
            true,
            s.title.clone(),
            s.year,
            s.month,
            s.day,
        ));
    }
    if let Some(official_map) = state.locales.serverdata.daily_theaters.get("en") {
        let mut official_vec: Vec<_> = official_map.values().collect();
        official_vec.sort_by_key(|o| std::cmp::Reverse(o.daily_theater_id));
        for o in official_vec {
            pin_entries.push((
                o.daily_theater_id,
                false,
                o.title.clone(),
                o.year,
                o.month,
                o.day,
            ));
        }
    }
    for (id, is_custom, title, y, m, d) in &pin_entries {
        let sel = if selected_pin_id == Some(*id) {
            " selected"
        } else {
            ""
        };
        let kind = if *is_custom { "Custom" } else { "Official" };
        dt_pin_options.push_str(&format!(
            "<option value=\"{id}\"{sel}>[{kind}] #{id} - {title} ({y:04}-{m:02}-{d:02})</option>",
            id = id,
            sel = sel,
            kind = kind,
            title = escape_html(title),
            y = y,
            m = m,
            d = d,
        ));
    }
    let dt_rows_html = if dt_skits.is_empty() {
        "<tr><td colspan=\"6\" class=\"muted\">No custom skits stored in <code>daily_theater_custom.db</code> yet. Create one above; all 1,244 official skits remain untouched.</td></tr>".to_string()
    } else {
        let mut out = String::new();
        for s in &dt_skits {
            let is_pinned = dt_settings.mode == DailyTheaterDisplayMode::Pinned
                && dt_settings.pinned_id == Some(s.daily_theater_id);
            let status_badges = format!(
                "{}{}",
                if s.enabled {
                    "<span class=\"tag-ok\">Live</span>"
                } else {
                    "<span class=\"tag-neutral\">Hidden</span>"
                },
                if is_pinned {
                    " <span class=\"tag-skip\">Pinned</span>"
                } else {
                    ""
                }
            );
            let pin_disabled = if !s.enabled || is_pinned { " disabled" } else { "" };
            out.push_str(&format!(
                "<tr><td><code>#{id}</code></td><td><strong>{title}</strong></td><td class=\"num\">{y:04}-{m:02}-{d:02}</td><td><code>{lang}</code> ({members}m)</td><td>{status}</td><td class=\"actions-cell\">\
                <form method=\"post\" action=\"/webui/notices/theater/pin\" class=\"inline-form\"><input type=\"hidden\" name=\"daily_theater_id\" value=\"{id}\"><button type=\"submit\" class=\"btn btn-sm\"{pin_disabled}>Pin as Today</button></form>\
                <a class=\"btn btn-sm\" href=\"/webui/notices/?tab=theater&amp;edit_skit={id}#dt-composer\">Edit</a>\
                <form method=\"post\" action=\"/webui/notices/theater/delete\" class=\"inline-form\" data-confirm=\"Delete custom skit #{id} ({title_attr})?\"><input type=\"hidden\" name=\"daily_theater_id\" value=\"{id}\"><button type=\"submit\" class=\"btn btn-sm btn-danger\">Delete</button></form>\
                </td></tr>",
                id = s.daily_theater_id,
                title = escape_html(&s.title),
                title_attr = escape_html(&s.title),
                y = s.year,
                m = s.month,
                d = s.day,
                lang = escape_html(&s.lang),
                members = s.members.len(),
                status = status_badges,
                pin_disabled = pin_disabled,
            ));
        }
        out
    };
    let (nt_aria, nt_ti, nt_fg, nt_hid, dt_aria, dt_ti, dt_fg, dt_hid) = if theater_tab_active {
        ("false", "-1", "", " hidden=\"until-found\"", "true", "0", " focusgroupstart", "")
    } else {
        ("true", "0", " focusgroupstart", "", "false", "-1", "", " hidden=\"until-found\"")
    };

    let main_html = format!(
        r#"  <div class="page-head">
    <div class="page-head-text">
      <div style="display:flex;align-items:center;gap:0.65rem;flex-wrap:wrap">
        <h1 style="margin:0">In-Game Notices &amp; Daily Theater</h1>
        <span class="tag-neutral">{group_display}</span>
        <span class="tag-ok">{badge_html}</span>
      </div>
      <p class="lead">Manage announcements on the in-game <strong>(i) Notices</strong> board and custom <strong>Daily Theater</strong> skits stored in a separate database without modifying official archives.</p>
    </div>
  </div>
  {banner}

  <div class="tabs-wrap" data-tabs>
    <div class="tablist" role="tablist" aria-label="Notices and Daily Theater sections" focusgroup="tablist nomemory">
      <button type="button" class="tab-btn" role="tab" id="tab-notices" data-tab-key="notices" aria-controls="panel-notices" aria-selected="{nt_aria}" tabindex="{nt_ti}"{nt_fg}>Notices <span class="tab-count">{total_live}</span></button>
      <button type="button" class="tab-btn" role="tab" id="tab-theater" data-tab-key="theater" aria-controls="panel-theater" aria-selected="{dt_aria}" tabindex="{dt_ti}"{dt_fg}>Daily Theater <span class="tab-count">{dt_custom_count}</span></button>
    </div>

    <div role="tabpanel" id="panel-notices" aria-labelledby="tab-notices"{nt_hid}>
      <div class="tabpanel-inner">
  <section class="panel" id="group-rules-panel" aria-labelledby="group-rules-heading">
    <div class="panel-head">
      <div style="display:flex;align-items:center;gap:0.6rem;flex-wrap:wrap">
        <h2 id="group-rules-heading" style="margin:0">Group Branding, Rules &amp; Community</h2>
        <span class="tag-ok">{badge_html}</span>
      </div>
      <span class="tag-neutral">Reserved Notice #{rules_id}</span>
    </div>
    <p class="muted" style="margin-top:0">Dedicated placeholder for your server group identity, rules, and community links. Automatically displays your Group Name alongside the <strong>{badge_html}</strong> badge in-game and across admin tools.</p>
    <form method="post" action="/webui/notices/profile" aria-labelledby="group-rules-heading">
      <div class="form-grid">
        <div class="field">
          <label for="group_name">Group / Server Name</label>
          <input id="group_name" name="group_name" maxlength="80" value="{group_val}" placeholder="{group_ph}">
          <span class="field-help">Shown with the "{badge_html}" badge on the dedicated Rules &amp; Community notice.</span>
        </div>
        <div class="field">
          <label for="show_rules_notice">Publish Rules &amp; Community Notice</label>
          <select id="show_rules_notice" name="show_rules_notice">
            <option value="true" {show_rules_on}>Published (pinned in New and From the Team)</option>
            <option value="false" {show_rules_off}>Hidden from in-game list</option>
          </select>
          <span class="field-help">Controls whether notice #{rules_id} is shown to players in-game.</span>
        </div>
        <div class="field field-wide">
          <label for="rules_text">Server Rules</label>
          <textarea id="rules_text" name="rules_text" rows="5" maxlength="4000" placeholder="{rules_ph}">{rules_val}</textarea>
          <span class="field-help">Dedicated placeholder for server guidelines, conduct expectations, and moderation policies.</span>
        </div>
        <div class="field field-wide">
          <label for="community_text">Community &amp; Links</label>
          <textarea id="community_text" name="community_text" rows="4" maxlength="4000" placeholder="{comm_ph}">{comm_val}</textarea>
          <span class="field-help">Dedicated placeholder for Discord/Matrix invites, website links, event calendars, or staff contacts.</span>
        </div>
      </div>
      <div class="btn-row">
        <button type="submit" class="btn btn-primary">Save group, rules &amp; community</button>
      </div>
    </form>
  </section>

  <section class="panel" id="notice-editor" aria-labelledby="notice-editor-heading">
    <div class="panel-head">
      <h2 id="notice-editor-heading">{form_heading}</h2>
      <span class="tag-neutral">XML-safe for SIFAS Jigbox</span>
    </div>
    <form method="post" action="{form_action}" aria-labelledby="notice-editor-heading">
      {edit_hidden_input}
      <div class="form-grid">
        <div class="field field-wide">
          <label for="notice_title">Notice Title (max 120 chars)</label>
          <input id="notice_title" name="title" maxlength="120" value="{edit_title}" placeholder="e.g. Weekend All-Stars Festival Scouting!" required>
        </div>
        <div class="field">
          <label for="notice_category">Category Tab</label>
          <select id="notice_category" name="category">
            <option value="1" {cat1}>From the Team</option>
            <option value="2" {cat2}>Scout</option>
            <option value="3" {cat3}>Event</option>
            <option value="4" {cat4}>Shop</option>
          </select>
        </div>
        <div class="field">
          <label>Display Options</label>
          <div style="display:flex;gap:1rem;flex-wrap:wrap;padding-top:0.35rem">
            <label style="display:inline-flex;align-items:center;gap:0.4rem;font-weight:500">
              <input type="checkbox" name="show_in_new" value="1"{chk_new_tab}> Show in New tab
            </label>
            <label style="display:inline-flex;align-items:center;gap:0.4rem;font-weight:500">
              <input type="checkbox" name="is_pinned" value="1"{chk_pinned}> Pin to top
            </label>
            <label style="display:inline-flex;align-items:center;gap:0.4rem;font-weight:500">
              <input type="checkbox" name="is_new" value="1"{chk_is_new}> Mark as NEW
            </label>
          </div>
        </div>
        <div class="field field-wide">
          <label for="notice_detail">Notice Body (max 8000 chars)</label>
          <textarea id="notice_detail" name="detail_text" rows="6" maxlength="8000" placeholder="Write the full announcement shown when players tap this notice..." required>{edit_body}</textarea>
          <span class="field-help">Special characters like &amp;, &lt;, and &gt; are escaped automatically for Unity's Jigbox text renderer.</span>
        </div>
      </div>
      <div class="btn-row">
        <button type="submit" class="btn btn-primary">{submit_label}</button>
        {cancel_edit_link}
      </div>
    </form>
  </section>

  <section class="panel" aria-labelledby="notice-list-heading">
    <div class="panel-head">
      <h2 id="notice-list-heading">Published Notices ({total_live} live)</h2>
      <span class="tag-neutral">{custom_count} custom entries</span>
    </div>
    <div class="table-wrap" tabindex="0" role="region" aria-labelledby="notice-list-heading">
      <table>
        <thead>
          <tr><th>ID</th><th>Category</th><th>Title &amp; Preview</th><th>Flags</th><th>Published (UTC)</th><th>Actions</th></tr>
        </thead>
        <tbody>{rows_html}</tbody>
      </table>
    </div>
  </section>
      </div>
    </div>

    <div role="tabpanel" id="panel-theater" aria-labelledby="tab-theater"{dt_hid}>
      <div class="tabpanel-inner">
        <section class="panel" aria-labelledby="dt-schedule-heading">
          <div class="panel-head">
            <h2 id="dt-schedule-heading">Home Skit Schedule</h2>
            <span class="tag-ok" title="{dt_db_path}">Separate DB (daily_theater_custom.db)</span>
          </div>
          <p class="muted" style="margin-top:0">Custom skits live in a separate database so all <strong>{dt_official_count}</strong> official skits stay untouched.</p>
          {dt_today_html}
          <form method="post" action="/webui/notices/theater/settings" aria-labelledby="dt-schedule-heading">
            <div class="form-grid">
              <div class="field">
                <label for="dt_mode">Home button behavior</label>
                <select id="dt_mode" name="mode">
                  <option value="latest"{dt_mode_latest}>Latest (newest custom skit, or official #1001244)</option>
                  <option value="rotate_daily"{dt_mode_rotate}>Rotate daily (cycles a different skit each JST day)</option>
                  <option value="pinned"{dt_mode_pinned}>Pinned skit (pick any official or custom skit)</option>
                </select>
              </div>
              <div class="field">
                <label for="dt_include_official">Archive visibility</label>
                <select id="dt_include_official" name="include_official">
                  <option value="true"{dt_off_on}>Official ({dt_official_count}) + custom skits</option>
                  <option value="false"{dt_off_off}>Custom skits only</option>
                </select>
              </div>
              <div class="field field-wide" id="dt_pin_wrap">
                <label for="dt_pin_filter">Pinned skit picker <span id="dt_pin_count" class="muted" style="font-weight:400"></span></label>
                <input id="dt_pin_filter" type="search" placeholder="Search by skit title, date (YYYY-MM-DD), or ID..." style="margin-bottom:0.45rem">
                <select id="dt_pinned_id" name="pinned_id" aria-label="Pinned skit selection">
                  {dt_pin_options}
                </select>
              </div>
            </div>
            <div class="btn-row">
              <button type="submit" class="btn">Save schedule</button>
            </div>
          </form>
        </section>

        <section class="panel" id="dt-composer" aria-labelledby="dt-composer-heading">
          <div class="panel-head">
            <h2 id="dt-composer-heading">{dt_form_heading}</h2>
            <div style="display:flex;align-items:center;gap:0.5rem;flex-wrap:wrap">
              <span id="dt_script_status" class="tag-neutral" aria-live="polite">0 lines</span>
              <button type="button" id="dt_sample_btn" class="btn btn-sm">Load sample</button>
            </div>
          </div>
          <form method="post" id="dt_composer_form" action="{dt_form_action}" aria-labelledby="dt-composer-heading">
            {dt_edit_hidden}
            <div class="form-grid">
              <div class="field">
                <label for="dt_title">Skit title</label>
                <input id="dt_title" name="title" maxlength="120" value="{dt_edit_title}" placeholder="e.g. Clubroom Welcome!" required>
              </div>
              <div class="field">
                <label for="dt_date">Display date</label>
                <input id="dt_date" name="date" type="date" value="{dt_edit_date}" required>
              </div>
              <div class="field">
                <label for="dt_lang">Target language</label>
                <select id="dt_lang" name="lang">
                  <option value="all"{dt_lang_all}>All languages</option>
                  <option value="en"{dt_lang_en}>English (en)</option>
                  <option value="ja"{dt_lang_ja}>Japanese (ja)</option>
                </select>
              </div>
              <div class="field">
                <label>Visibility</label>
                <label style="display:inline-flex;align-items:center;gap:0.45rem;min-height:44px;font-weight:500">
                  <input type="checkbox" name="enabled" value="1"{dt_chk_enabled} style="width:auto;min-height:auto"> Enabled in-game
                </label>
              </div>
              <div class="field field-wide">
                <label for="dt_line_input">Add dialogue line</label>
                <div style="display:flex;flex-wrap:wrap;gap:0.5rem;align-items:center">
                  <select id="dt_speaker" style="flex:0 1 220px" aria-label="Speaker">{dt_speaker_options}</select>
                  <input id="dt_line_input" type="text" placeholder="Type what this idol says and press Enter or click Add line..." style="flex:1 1 260px">
                  <button type="button" id="dt_add_line_btn" class="btn">Add line</button>
                </div>
                <span class="field-help">Lines appear in order below. Reorder or remove any line without editing raw markup.</span>
              </div>
              <div class="field field-wide">
                <label>Dialogue script</label>
                <div id="dt_script_list" style="display:flex;flex-direction:column;gap:0.45rem"></div>
              </div>
              <div class="field field-wide">
                <details class="disclosure disclosure-nested" id="dt_raw_details">
                  <summary>
                    <span class="summary-title">Advanced: Raw SIFAS markup</span>
                    <span class="summary-meta">Synced automatically with script above</span>
                  </summary>
                  <div class="disclosure-body">
                    <textarea id="dt_detail_text" name="detail_text" rows="5" placeholder="SIFAS Daily Theater markup (synced with the visual builder above)...">{dt_edit_body}</textarea>
                  </div>
                </details>
              </div>
            </div>
            <div class="btn-row">
              <button type="submit" class="btn btn-primary">{dt_submit_label}</button>
              {dt_cancel_link}
            </div>
          </form>
        </section>

        <section class="panel" aria-labelledby="dt-list-heading">
          <div class="panel-head">
            <h2 id="dt-list-heading">Custom Skits ({dt_custom_count})</h2>
            <span class="tag-neutral">Stored in daily_theater_custom.db</span>
          </div>
          <div class="table-wrap" tabindex="0" role="region" aria-labelledby="dt-list-heading">
            <table>
              <thead>
                <tr><th>ID</th><th>Title</th><th>Date</th><th>Lang</th><th>Status</th><th>Actions</th></tr>
              </thead>
              <tbody>{dt_rows_html}</tbody>
            </table>
          </div>
        </section>
      </div>
    </div>
  </div>"#,
        group_display = group_display,
        badge_html = badge_html,
        banner = banner,
        nt_aria = nt_aria,
        nt_ti = nt_ti,
        nt_fg = nt_fg,
        nt_hid = nt_hid,
        dt_aria = dt_aria,
        dt_ti = dt_ti,
        dt_fg = dt_fg,
        dt_hid = dt_hid,
        dt_custom_count = dt_skits.len(),
        dt_db_path = escape_html(&state.paths.daily_theater_custom_db.display().to_string()),
        dt_official_count = format_commas(dt_official_count as i32),
        dt_today_html = dt_today_html,
        dt_mode_latest = if dt_settings.mode == DailyTheaterDisplayMode::Latest {
            " selected"
        } else {
            ""
        },
        dt_mode_rotate = if dt_settings.mode == DailyTheaterDisplayMode::RotateDaily {
            " selected"
        } else {
            ""
        },
        dt_mode_pinned = if dt_settings.mode == DailyTheaterDisplayMode::Pinned {
            " selected"
        } else {
            ""
        },
        dt_pin_options = dt_pin_options,
        dt_off_on = if dt_settings.include_official {
            " selected"
        } else {
            ""
        },
        dt_off_off = if !dt_settings.include_official {
            " selected"
        } else {
            ""
        },
        dt_form_heading = escape_html(&dt_form_heading),
        dt_form_action = dt_form_action,
        dt_edit_hidden = dt_edit_hidden,
        dt_edit_title = escape_html(dt_edit_title),
        dt_edit_date = escape_html(&dt_edit_date),
        dt_lang_all = if dt_edit_lang == "all" { " selected" } else { "" },
        dt_lang_en = if dt_edit_lang == "en" { " selected" } else { "" },
        dt_lang_ja = if dt_edit_lang == "ja" { " selected" } else { "" },
        dt_chk_enabled = if dt_edit_enabled { " checked" } else { "" },
        dt_speaker_options = dt_speaker_options,
        dt_edit_body = escape_html(dt_edit_body),
        dt_submit_label = dt_submit_label,
        dt_cancel_link = dt_cancel_link,
        dt_rows_html = dt_rows_html,
        rules_id = RULES_COMMUNITY_NOTICE_ID,
        group_val = escape_html(&profile.group_name),
        group_ph = escape_html(DEFAULT_GROUP_NAME),
        show_rules_on = show_rules_on,
        show_rules_off = show_rules_off,
        rules_ph = escape_html(DEFAULT_RULES_PLACEHOLDER),
        rules_val = escape_html(&profile.rules_text),
        comm_ph = escape_html(DEFAULT_COMMUNITY_PLACEHOLDER),
        comm_val = escape_html(&profile.community_text),
        form_heading = escape_html(&form_heading),
        form_action = form_action,
        edit_hidden_input = edit_hidden_input,
        edit_title = escape_html(edit_title),
        cat1 = if edit_cat == NOTICE_CATEGORY_TEAM {
            "selected"
        } else {
            ""
        },
        cat2 = if edit_cat == NOTICE_CATEGORY_SCOUT {
            "selected"
        } else {
            ""
        },
        cat3 = if edit_cat == NOTICE_CATEGORY_EVENT {
            "selected"
        } else {
            ""
        },
        cat4 = if edit_cat == NOTICE_CATEGORY_SHOP {
            "selected"
        } else {
            ""
        },
        chk_new_tab = if edit_show_new { " checked" } else { "" },
        chk_pinned = if edit_is_pinned { " checked" } else { "" },
        chk_is_new = if edit_is_new { " checked" } else { "" },
        edit_body = escape_html(edit_body),
        submit_label = submit_label,
        cancel_edit_link = cancel_edit_link,
        total_live = total_live,
        custom_count = entries.len(),
        rows_html = rows_html,
    );

    let scripts = format!("{}\n{}", CONFIRM_FORM_SCRIPT, DAILY_THEATER_SCRIPT);
    let html = render_auth_page(
        NavPage::Notices,
        &auth.username,
        "In-Game Notices & Daily Theater",
        &main_html,
        &format!(
            "IdolFestive Notices &amp; Daily Theater | {} | {}",
            escape_html(profile.effective_group_name()),
            escape_html(POWERED_BY_BADGE),
        ),
        &scripts,
    );
    html_response_no_store(StatusCode::OK, html)
}

async fn notices_save_profile(
    _auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<NoticeProfileForm>,
) -> Response {
    let show_rules = form.show_rules_notice.trim() != "false";
    match state.userdata.save_notice_profile(
        &form.group_name,
        &form.rules_text,
        &form.community_text,
        show_rules,
    ) {
        Ok(saved) => notices_redirect(
            Some(&format!(
                "Saved Group Name ({}), Rules, and Community notice.",
                saved.effective_group_name()
            )),
            None,
            None,
        ),
        Err(err) => notices_redirect(None, Some(&err.to_string()), None),
    }
}

async fn notices_create(
    _auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<NoticeEntryForm>,
) -> Response {
    let input = InGameNoticeInput {
        category: form.category,
        show_in_new: checkbox_truthy(form.show_in_new.as_deref()),
        is_new: checkbox_truthy(form.is_new.as_deref()),
        is_pinned: checkbox_truthy(form.is_pinned.as_deref()),
        title: form.title,
        detail_text: form.detail_text,
        published_at: None,
    };
    match state.userdata.create_in_game_notice(&input) {
        Ok(created) => notices_redirect(
            Some(&format!(
                "Added notice #{} ({}).",
                created.notice_id, created.title
            )),
            None,
            None,
        ),
        Err(err) => notices_redirect(None, Some(&err.to_string()), None),
    }
}

async fn notices_update(
    _auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<NoticeEntryForm>,
) -> Response {
    let Some(notice_id) = form.notice_id else {
        return notices_redirect(None, Some("Missing notice_id for update."), None);
    };
    let input = InGameNoticeInput {
        category: form.category,
        show_in_new: checkbox_truthy(form.show_in_new.as_deref()),
        is_new: checkbox_truthy(form.is_new.as_deref()),
        is_pinned: checkbox_truthy(form.is_pinned.as_deref()),
        title: form.title,
        detail_text: form.detail_text,
        published_at: None,
    };
    match state.userdata.update_in_game_notice(notice_id, &input) {
        Ok(updated) => notices_redirect(
            Some(&format!(
                "Updated notice #{} ({}).",
                updated.notice_id, updated.title
            )),
            None,
            None,
        ),
        Err(err) => notices_redirect(None, Some(&err.to_string()), Some(notice_id)),
    }
}

async fn notices_delete(
    _auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<NoticeDeleteForm>,
) -> Response {
    match state.userdata.delete_in_game_notice(form.notice_id) {
        Ok(true) => notices_redirect(
            Some(&format!("Deleted notice #{}.", form.notice_id)),
            None,
            None,
        ),
        Ok(false) => notices_redirect(
            None,
            Some(&format!("Notice #{} was not found.", form.notice_id)),
            None,
        ),
        Err(err) => notices_redirect(None, Some(&err.to_string()), None),
    }
}

async fn theater_save_settings(
    _auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<TheaterSettingsForm>,
) -> Response {
    let mode = DailyTheaterDisplayMode::parse_lossy(&form.mode);
    let pinned_id = if form.pinned_id.trim().is_empty() {
        None
    } else {
        match form.pinned_id.trim().parse::<i32>() {
            Ok(v) if v > 0 => Some(v),
            _ => {
                return theater_redirect(
                    None,
                    Some("Pinned skit ID must be a positive integer."),
                    None,
                );
            }
        }
    };
    let include_official = form.include_official.trim() != "false";
    match state
        .locales
        .custom_daily_theater
        .save_settings(mode, pinned_id, true, include_official)
    {
        Ok(_) => theater_redirect(
            Some(&format!(
                "Saved Daily Theater schedule ({}) to daily_theater_custom.db.",
                mode.label()
            )),
            None,
            None,
        ),
        Err(err) => theater_redirect(None, Some(&err.to_string()), None),
    }
}

async fn theater_create_skit(
    _auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<TheaterSkitForm>,
) -> Response {
    let Some((year, month, day)) = parse_theater_ymd(&form.date) else {
        return theater_redirect(None, Some("Date must use YYYY-MM-DD format."), None);
    };
    let input = CustomDailyTheaterInput {
        lang: form.lang,
        year,
        month,
        day,
        title: form.title,
        detail_text: form.detail_text,
        enabled: checkbox_truthy(form.enabled.as_deref()),
    };
    match state.locales.custom_daily_theater.create_skit(&input) {
        Ok(saved) => theater_redirect(
            Some(&format!(
                "Created custom skit #{} ({}) in daily_theater_custom.db.",
                saved.daily_theater_id, saved.title
            )),
            None,
            None,
        ),
        Err(err) => theater_redirect(None, Some(&err.to_string()), None),
    }
}

async fn theater_update_skit(
    _auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<TheaterSkitForm>,
) -> Response {
    let Some(id) = form.daily_theater_id else {
        return theater_redirect(None, Some("Missing custom skit ID to update."), None);
    };
    let Some((year, month, day)) = parse_theater_ymd(&form.date) else {
        return theater_redirect(None, Some("Date must use YYYY-MM-DD format."), Some(id));
    };
    let input = CustomDailyTheaterInput {
        lang: form.lang,
        year,
        month,
        day,
        title: form.title,
        detail_text: form.detail_text,
        enabled: checkbox_truthy(form.enabled.as_deref()),
    };
    match state.locales.custom_daily_theater.update_skit(id, &input) {
        Ok(saved) => theater_redirect(
            Some(&format!(
                "Updated custom skit #{} ({}).",
                saved.daily_theater_id, saved.title
            )),
            None,
            None,
        ),
        Err(err) => theater_redirect(None, Some(&err.to_string()), Some(id)),
    }
}

async fn theater_delete_skit(
    _auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<TheaterIdForm>,
) -> Response {
    match state
        .locales
        .custom_daily_theater
        .delete_skit(form.daily_theater_id)
    {
        Ok(true) => theater_redirect(
            Some(&format!(
                "Deleted custom skit #{} from daily_theater_custom.db.",
                form.daily_theater_id
            )),
            None,
            None,
        ),
        Ok(false) => theater_redirect(
            None,
            Some(&format!(
                "Custom skit #{} was not found.",
                form.daily_theater_id
            )),
            None,
        ),
        Err(err) => theater_redirect(None, Some(&err.to_string()), None),
    }
}

async fn theater_pin_skit(
    _auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<TheaterIdForm>,
) -> Response {
    let cur = state
        .locales
        .custom_daily_theater
        .get_settings()
        .unwrap_or_default();
    match state.locales.custom_daily_theater.save_settings(
        DailyTheaterDisplayMode::Pinned,
        Some(form.daily_theater_id),
        true,
        cur.include_official,
    ) {
        Ok(_) => theater_redirect(
            Some(&format!(
                "Pinned skit #{} as Today's Home Daily Theater skit.",
                form.daily_theater_id
            )),
            None,
            None,
        ),
        Err(err) => theater_redirect(None, Some(&err.to_string()), None),
    }
}

#[derive(Debug, Default, Deserialize)]
struct EventsQuery {
    #[serde(default)]
    msg: Option<String>,
    #[serde(default)]
    err: Option<String>,
    #[serde(default)]
    lb_event: Option<i32>,
    #[serde(default)]
    lb_sort: Option<String>,
}

#[derive(Debug, Deserialize)]
struct EventStartForm {
    event_id: i32,
    #[serde(default)]
    duration: Option<String>,
}

#[derive(Debug, Deserialize)]
struct EventResetForm {
    event_id: i32,
}

fn events_redirect(msg: Option<&str>, err: Option<&str>) -> Response {
    let mut params = Vec::new();
    if let Some(m) = msg {
        params.push(format!("msg={}", url_encode_query(m)));
    }
    if let Some(e) = err {
        params.push(format!("err={}", url_encode_query(e)));
    }
    let url = if params.is_empty() {
        "/webui/events/".to_string()
    } else {
        format!("/webui/events/?{}", params.join("&"))
    };
    Redirect::to(&url).into_response()
}

fn event_duration_preset_secs(key: &str) -> (i64, i64, &'static str) {
    match key {
        "1h" => (3_600, 3_600, "1 hour"),
        "24h" => (22 * 3_600, 2 * 3_600, "24 hours"),
        "3d" => (3 * 86_400, 12 * 3_600, "3 days"),
        "30d" => (29 * 86_400, 86_400, "30 days"),
        _ => (6 * 86_400, 20 * 3_600, "7 days"),
    }
}

async fn events_console(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Query(query): Query<EventsQuery>,
) -> Response {
    let locale = state.locales.get(Some("en"));
    let summaries = locale.serverdata.events.ordered_summaries(
        &locale.language,
        &locale.dictionary,
        &locale.masterdata,
    );
    let active = state.userdata.get_active_event().ok().flatten();
    let now = Utc::now().timestamp();

    let mut banner = String::new();
    if let Some(msg) = query.msg.as_deref().filter(|s| !s.trim().is_empty()) {
        banner.push_str(&format!(
            "<div class=\"notice notice-ok\" role=\"status\">{}</div>",
            escape_html(msg)
        ));
    }
    if let Some(err) = query.err.as_deref().filter(|s| !s.trim().is_empty()) {
        banner.push_str(&format!(
            "<div class=\"notice notice-err\" role=\"alert\">{}</div>",
            escape_html(err)
        ));
    }

    let active_html = if let Some(ref ev) = active {
        let summary_opt = summaries.iter().find(|s| s.event_id == ev.event_id);
        let name = summary_opt
            .map(|s| s.name.clone())
            .unwrap_or_else(|| {
                locale
                    .serverdata
                    .events
                    .event_name(ev.event_id, &locale.language, &locale.dictionary)
            });
        let featured_line = summary_opt
            .filter(|s| !s.featured_members.is_empty())
            .map(|s| format!("Featured: {} | ", escape_html(&s.featured_members.join(", "))))
            .unwrap_or_default();
        let type_badge = if ev.event_type == EVENT_TYPE1_MARATHON {
            "<span class=\"tag-neutral\">Story Event</span>"
        } else {
            "<span class=\"tag-neutral\">Exchange Event</span>"
        };
        let phase = ev.phase_at(now);
        let phase_badge = match phase {
            EventPhase::Live => format!("<span class=\"tag-ok\">{}</span>", phase.label()),
            EventPhase::Result => format!("<span class=\"tag-neutral\">{}</span>", phase.label()),
            _ => format!("<span class=\"tag-skip\">{}</span>", phase.label()),
        };
        let remaining = ev.remaining_label_at(now);
        let participants = state
            .userdata
            .count_event_participants(ev.event_id)
            .unwrap_or(0);
        let top_ranks = state
            .userdata
            .list_event_leaderboard(ev.event_id, false, 10)
            .unwrap_or_default();
        let scored_count = top_ranks
            .iter()
            .filter(|r| r.event_point > 0 || r.voltage_point > 0)
            .count();
        let mut lb_rows = String::new();
        let mut prev_pts = -1i32;
        let mut cur_rank = 0i32;
        for (idx, r) in top_ranks.iter().enumerate() {
            if r.event_point != prev_pts {
                cur_rank = (idx + 1) as i32;
                prev_pts = r.event_point;
            }
            let voltage_cell = if r.voltage_point > 0 {
                format_commas(r.voltage_point)
            } else {
                "-".to_string()
            };
            lb_rows.push_str(&format!(
                "<tr><td class=\"num\">#{}</td><td class=\"num\"><a href=\"/webui/user/?uid={}\"><code>#{}</code></a></td><td><strong>{}</strong> <span class=\"muted\" style=\"font-size:0.8rem\">(Rank {})</span></td><td class=\"num\"><strong>{} pts</strong></td><td class=\"num\">{}</td><td class=\"num\">Ch. {}</td><td class=\"num\">{}</td></tr>",
                cur_rank,
                r.user_id,
                r.user_id,
                escape_html(&r.player_name),
                r.player_rank,
                format_commas(r.event_point),
                voltage_cell,
                r.read_story_number,
                escape_html(&format_unix_utc(r.updated_at)),
            ));
        }
        let lb_section = if lb_rows.is_empty() {
            "<p class=\"hint\">No event points recorded yet. Clear any Live Show in SIFAS to start earning points and rewards.</p>".to_string()
        } else {
            format!(
                "<div class=\"table-wrap\" style=\"margin-top:0.75rem\"><table class=\"data-table\"><thead><tr><th>Rank</th><th>User ID</th><th>Player</th><th class=\"num\">Event Points</th><th class=\"num\">Voltage</th><th class=\"num\">Story</th><th class=\"num\">Updated (UTC)</th></tr></thead><tbody>{}</tbody></table></div>",
                lb_rows
            )
        };
        let confirm_msg = escape_html(&format!(
            "Reset all player progress for \"{}\"? Scores and reward claims will be cleared.",
            name
        ));
        let payout_confirm_msg = escape_html(&format!(
            "Deliver ranking rewards (Event UR and rank prizes) to all scored players for \"{}\"? Players will receive them in Present Box.",
            name
        ));
        let gacha_toggle_label = if ev.enable_event_gacha {
            "Event Banner: On"
        } else {
            "Event Banner: Off"
        };
        let payout_btn_html = if ev.rewards_distributed {
            "<span class=\"tag-ok\">Rewards Paid</span>".to_string()
        } else {
            format!(
                "<form method=\"post\" action=\"/webui/events/distribute\" class=\"inline-form\" data-confirm=\"{payout_confirm_msg}\"><button type=\"submit\" class=\"btn\">Pay Out Rewards</button></form>"
            )
        };
        format!(
            r#"<div class="status-bar" style="margin-top:0">
  {phase_badge} <strong>{name}</strong> <code>#{id}</code> {type_badge} &middot; <strong>{remaining}</strong><br>
  {featured_line}Participants: <strong>{participants}</strong> ({scored_count} scored) | Points close: <code>{exp}</code> | Ends: <code>{end}</code>
</div>
<div class="btn-row" style="margin-top:0.65rem">
  <form method="post" action="/webui/events/stop" class="inline-form">
    <button type="submit" class="btn btn-danger">Stop Event</button>
  </form>
  <form method="post" action="/webui/events/toggle-gacha" class="inline-form">
    <button type="submit" class="btn">{gacha_toggle_label}</button>
  </form>
  <a class="btn" href="/webui/events/?lb_event={id}#event-leaderboard">Full Leaderboard</a>
  {payout_btn_html}
  <form method="post" action="/webui/events/reset" class="inline-form" data-confirm="{confirm_msg}">
    <input type="hidden" name="event_id" value="{id}">
    <button type="submit" class="btn">Reset Progress</button>
  </form>
</div>
{lb_section}"#,
            id = ev.event_id,
            name = escape_html(&name),
            type_badge = type_badge,
            phase_badge = phase_badge,
            remaining = escape_html(&remaining),
            featured_line = featured_line,
            exp = escape_html(&format_unix_utc(ev.expired_at)),
            end = escape_html(&format_unix_utc(ev.end_at)),
            participants = participants,
            scored_count = scored_count,
            confirm_msg = confirm_msg,
            gacha_toggle_label = gacha_toggle_label,
            payout_btn_html = payout_btn_html,
            lb_section = lb_section,
        )
    } else {
        "<div class=\"status-bar\" style=\"margin-top:0\"><span class=\"tag-neutral\">Idle</span> <strong>No event running.</strong> Start any Story or Exchange event below to make it live on next Home reload in SIFAS.</div>".to_string()
    };

    let counts_map = state
        .userdata
        .list_event_participant_counts_map()
        .unwrap_or_default();
    let lb_event_id = query
        .lb_event
        .filter(|id| summaries.iter().any(|s| s.event_id == *id))
        .or_else(|| active.as_ref().map(|e| e.event_id))
        .or_else(|| {
            summaries
                .iter()
                .find(|s| counts_map.contains_key(&s.event_id))
                .map(|s| s.event_id)
        })
        .or_else(|| summaries.first().map(|s| s.event_id))
        .unwrap_or(0);
    let lb_sort_voltage = query.lb_sort.as_deref() == Some("voltage");
    let full_lb_rows = if lb_event_id > 0 {
        state
            .userdata
            .list_event_leaderboard(lb_event_id, lb_sort_voltage, 200)
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let mut lb_event_options = String::new();
    for s in &summaries {
        let sel = if s.event_id == lb_event_id {
            " selected"
        } else {
            ""
        };
        let (p_cnt, s_cnt) = counts_map.get(&s.event_id).copied().unwrap_or((0, 0));
        let score_note = if s_cnt > 0 {
            format!(" ({} scored)", s_cnt)
        } else if p_cnt > 0 {
            format!(" ({} entered)", p_cnt)
        } else {
            String::new()
        };
        lb_event_options.push_str(&format!(
            "<option value=\"{}\"{}>#{} - {}{}</option>",
            s.event_id,
            sel,
            s.event_id,
            escape_html(&s.name),
            score_note
        ));
    }
    let full_lb_table = if full_lb_rows.is_empty() {
        "<div class=\"empty-state\">No players have scored in this event yet. Clear any Live Show while the event is live to record points.</div>".to_string()
    } else {
        let mut r_html = String::new();
        let mut prev_m = -1i32;
        let mut ord = 0i32;
        for (idx, r) in full_lb_rows.iter().enumerate() {
            let metric = if lb_sort_voltage {
                r.voltage_point
            } else {
                r.event_point
            };
            if metric != prev_m {
                ord = (idx + 1) as i32;
                prev_m = metric;
            }
            let rank_badge = match ord {
                1 => "<span class=\"tag-ok\">#1</span>".to_string(),
                2 | 3 => format!("<span class=\"tag-skip\">#{}</span>", ord),
                _ => format!("<span class=\"tag-neutral\">#{}</span>", ord),
            };
            let v_cell = if r.voltage_point > 0 {
                format_commas(r.voltage_point)
            } else {
                "-".to_string()
            };
            r_html.push_str(&format!(
                "<tr><td>{rank}</td><td><a href=\"/webui/user/?uid={uid}\"><code>#{uid}</code></a></td><td><strong>{name}</strong> <span class=\"muted\" style=\"font-size:0.8rem\">(Rank {prank})</span></td><td class=\"num\"><strong>{pts} pts</strong></td><td class=\"num\">{volt}</td><td class=\"num\">Ch. {story}</td><td class=\"num\">{upd}</td></tr>",
                rank = rank_badge,
                uid = r.user_id,
                name = escape_html(&r.player_name),
                prank = r.player_rank,
                pts = format_commas(r.event_point),
                volt = v_cell,
                story = r.read_story_number,
                upd = escape_html(&format_unix_utc(r.updated_at)),
            ));
        }
        format!(
            "<div class=\"table-wrap\"><table class=\"data-table\"><thead><tr><th>Rank</th><th>User ID</th><th>Player</th><th class=\"num\">Event Points</th><th class=\"num\">Voltage</th><th class=\"num\">Story</th><th class=\"num\">Last Scored (UTC)</th></tr></thead><tbody>{}</tbody></table></div>",
            r_html
        )
    };
    let leaderboard_panel_html = format!(
        r#"<section class="panel" id="event-leaderboard" aria-labelledby="event-lb-heading">
    <div class="panel-head">
      <h2 id="event-lb-heading">Event Leaderboard ({row_count} player(s))</h2>
      <span class="tag-neutral">Event #{lb_event_id}</span>
    </div>
    <form method="get" action="/webui/events/#event-leaderboard" class="filter-bar" style="margin-bottom:0.85rem;align-items:center;flex-wrap:wrap">
      <label for="lb_event_select" class="hint" style="margin:0">Event</label>
      <select id="lb_event_select" name="lb_event" style="flex:1 1 260px">{lb_event_options}</select>
      <label for="lb_sort_select" class="hint" style="margin:0">Sort by</label>
      <select id="lb_sort_select" name="lb_sort" style="flex:0 1 170px">
        <option value="points"{sort_pts_sel}>Event Points</option>
        <option value="voltage"{sort_volt_sel}>Voltage Score</option>
      </select>
      <button type="submit" class="btn btn-sm btn-primary">View Scores</button>
    </form>
    {full_lb_table}
  </section>"#,
        row_count = full_lb_rows.len(),
        lb_event_id = lb_event_id,
        lb_event_options = lb_event_options,
        sort_pts_sel = if !lb_sort_voltage { " selected" } else { "" },
        sort_volt_sel = if lb_sort_voltage { " selected" } else { "" },
        full_lb_table = full_lb_table,
    );

    let active_id = active.as_ref().map(|e| e.event_id);
    let action_verb = if active_id.is_some() { "Switch" } else { "Start" };
    let mut table_rows = String::new();
    for item in &summaries {
        let kind_key = if item.event_type == EVENT_TYPE1_MARATHON {
            "story"
        } else {
            "exchange"
        };
        let badge = if item.event_type == EVENT_TYPE1_MARATHON {
            "<span class=\"tag-neutral\">Story</span>"
        } else {
            "<span class=\"tag-neutral\">Exchange</span>"
        };
        let stats = if item.event_type == EVENT_TYPE1_MARATHON {
            format!("{} point rewards", item.reward_count)
        } else {
            format!(
                "{} voltage songs, {} shop items",
                item.competition_songs, item.trade_product_count
            )
        };
        let (part_cnt, scored_cnt) = counts_map.get(&item.event_id).copied().unwrap_or((0, 0));
        let score_pill = if scored_cnt > 0 {
            format!(" <span class=\"tag-ok\">{} scored</span>", scored_cnt)
        } else if part_cnt > 0 {
            format!(" <span class=\"tag-neutral\">{} entered</span>", part_cnt)
        } else {
            String::new()
        };
        let featured = if item.featured_members.is_empty() {
            String::new()
        } else {
            format!(
                "<div class=\"hint\" style=\"margin:0.15rem 0 0\">{}</div>",
                escape_html(&item.featured_members.join(", "))
            )
        };
        let search_index = format!(
            "{} {} {} {}",
            item.event_id,
            item.name,
            kind_key,
            item.featured_members.join(" ")
        )
        .to_ascii_lowercase();
        let action_cell = if active_id == Some(item.event_id) {
            format!(
                "<span class=\"tag-ok\">Active</span> <a class=\"btn btn-sm\" href=\"/webui/events/?lb_event={id}#event-leaderboard\">Scores</a>",
                id = item.event_id
            )
        } else {
            format!(
                "<a class=\"btn btn-sm\" href=\"/webui/events/?lb_event={id}#event-leaderboard\">Scores</a> <form method=\"post\" action=\"/webui/events/start\" class=\"inline-form event-start-form\"><input type=\"hidden\" name=\"event_id\" value=\"{id}\"><input type=\"hidden\" name=\"duration\" value=\"7d\" class=\"event-duration-input\"><button type=\"submit\" class=\"btn btn-sm\">{verb}</button></form>",
                id = item.event_id,
                verb = action_verb,
            )
        };
        table_rows.push_str(&format!(
            "<tr data-event-kind=\"{kind_key}\" data-event-search=\"{search}\"><td class=\"num\"><code>#{id}</code></td><td><strong>{name}</strong>{score_pill}{featured}</td><td>{badge}</td><td>{stats}</td><td class=\"actions-cell\">{action}</td></tr>",
            kind_key = kind_key,
            search = escape_html(&search_index),
            id = item.event_id,
            name = escape_html(&item.name),
            score_pill = score_pill,
            featured = featured,
            badge = badge,
            stats = escape_html(&stats),
            action = action_cell,
        ));
    }

    let marathon_count = summaries
        .iter()
        .filter(|s| s.event_type == EVENT_TYPE1_MARATHON)
        .count();
    let mining_count = summaries
        .iter()
        .filter(|s| s.event_type == EVENT_TYPE1_MINING)
        .count();

    let custom_banners = state
        .userdata
        .list_custom_gacha_banners()
        .unwrap_or_default();
    let mut custom_banner_rows = String::new();
    for b in &custom_banners {
        let status_badge = if b.is_active_at(now) {
            "<span class=\"tag-ok\">Live</span>".to_string()
        } else {
            format!(
                "<span class=\"tag-neutral\">{}</span>",
                escape_html(&b.remaining_label_at(now))
            )
        };
        let card_labels: Vec<String> = b
            .featured_card_ids
            .iter()
            .map(|cid| {
                if let Some(c) = locale.masterdata.cards.get(cid) {
                    let rar = if c.card_rarity_type >= 30 { "UR" } else { "SR" };
                    let mem = locale
                        .masterdata
                        .members
                        .get(&c.member_m_id)
                        .map(|m| locale.dictionary.resolve(&m.name_key))
                        .unwrap_or_default();
                    let cname = locale.dictionary.resolve(c.name_key(true));
                    format!("{} {} ({})", rar, mem, cname)
                } else {
                    format!("Card #{}", cid)
                }
            })
            .collect();
        let next_en = if b.enabled { "0" } else { "1" };
        let toggle_lbl = if b.enabled { "Pause" } else { "Enable" };
        custom_banner_rows.push_str(&format!(
            "<tr><td class=\"num\"><code>#{id}</code></td><td>{status} <strong>{title}</strong> <span class=\"tag-neutral\">{kind}</span><div class=\"hint\" style=\"margin:0.15rem 0 0\">{cards}</div></td><td>{rem}</td><td><form method=\"post\" action=\"/webui/events/banners/toggle\" class=\"inline-form\"><input type=\"hidden\" name=\"gacha_master_id\" value=\"{id}\"><input type=\"hidden\" name=\"enabled\" value=\"{next_en}\"><button type=\"submit\" class=\"btn btn-sm\">{toggle_lbl}</button></form> <form method=\"post\" action=\"/webui/events/banners/delete\" class=\"inline-form\"><input type=\"hidden\" name=\"gacha_master_id\" value=\"{id}\"><button type=\"submit\" class=\"btn btn-sm btn-danger\">Remove</button></form></td></tr>",
            id = b.gacha_master_id,
            status = status_badge,
            title = escape_html(&b.title),
            kind = escape_html(b.kind_label()),
            cards = escape_html(&card_labels.join(" · ")),
            rem = escape_html(&b.remaining_label_at(now)),
            next_en = next_en,
            toggle_lbl = toggle_lbl,
        ));
    }
    let custom_banners_table = if custom_banner_rows.is_empty() {
        "<p class=\"hint\">No standalone Pick-Up or Festival banners active yet. Launch an official preset or create one below.</p>".to_string()
    } else {
        format!(
            "<div class=\"table-wrap\" style=\"margin-bottom:0.85rem\"><table class=\"data-table\"><thead><tr><th>ID</th><th>Banner &amp; Featured Cards</th><th>Status</th><th>Action</th></tr></thead><tbody>{}</tbody></table></div>",
            custom_banner_rows
        )
    };

    let mut preset_buttons = String::new();
    for preset in custom_gacha_presets() {
        preset_buttons.push_str(&format!(
            "<form method=\"post\" action=\"/webui/events/banners/preset\" class=\"inline-form\"><input type=\"hidden\" name=\"preset_key\" value=\"{key}\"><input type=\"hidden\" name=\"duration\" value=\"7d\"><button type=\"submit\" class=\"btn btn-sm\" title=\"{sub}\">+ {title}</button></form>",
            key = escape_html(preset.key),
            sub = escape_html(preset.subtitle),
            title = escape_html(preset.title),
        ));
    }

    let main_html = format!(
        r#"  <div class="page-head">
    <div class="page-head-text">
      <h1>Live Events &amp; Limited Scouting</h1>
      <p class="lead">Run any of the {total} official SIFAS events ({marathons} Story, {minings} Exchange), pay out ranking rewards, and manage time-limited Scouting banners live.</p>
    </div>
  </div>
  {banner}

  <section class="panel" aria-labelledby="active-event-heading">
    <h2 id="active-event-heading">Active Event Status</h2>
    {active_html}
  </section>

  <section class="panel" aria-labelledby="scouting-banners-heading">
    <h2 id="scouting-banners-heading">Limited-Time Scouting Banners</h2>
    <p class="hint" style="margin-top:0">Active events automatically spawn their matching Event Scouting banner when Event Banner is ON. You can also run standalone Pick-Up or Festival banners above the 3 default EOS banners.</p>
    {custom_banners_table}
    <div class="btn-row" style="margin-bottom:0.85rem;flex-wrap:wrap">
      <span class="hint" style="align-self:center;margin-right:0.25rem">One-click presets (7d):</span>
      {preset_buttons}
    </div>
    <form method="post" action="/webui/events/banners/create" class="filter-bar" style="align-items:center;flex-wrap:wrap">
      <input type="text" name="title" placeholder="Custom banner title (e.g. Weekend UR Pick-Up)" required style="min-width:220px;flex:1">
      <input type="text" name="card_ids" placeholder="Card IDs (comma-separated, e.g. 301063001, 300022001)" required style="min-width:240px;flex:1">
      <select name="banner_art" aria-label="Banner art style" style="flex:0 0 auto">
        <option value="@_c">Pick-Up Scouting</option>
        <option value=">!G">All-Stars Festival</option>
        <option value="<1F">UR Rate-Up Party</option>
        <option value="lc?">Classic Scouting</option>
      </select>
      <select name="duration" aria-label="Banner duration" style="flex:0 0 auto">
        <option value="7d" selected>7 days</option>
        <option value="3d">3 days</option>
        <option value="24h">24 hours</option>
        <option value="30d">30 days</option>
      </select>
      <button type="submit" class="btn btn-primary btn-sm">Launch Banner</button>
    </form>
  </section>

  <section class="panel" aria-labelledby="catalog-event-heading">
    <h2 id="catalog-event-heading">Official Event Catalog (<span id="events-visible-count">{total}</span> of {total})</h2>
    <div class="filter-bar" style="margin-bottom:0.85rem;align-items:center">
      <div class="btn-row" role="group" aria-label="Filter by event type" style="margin:0">
        <button type="button" class="btn btn-sm btn-primary" data-event-filter="all" aria-pressed="true">All ({total})</button>
        <button type="button" class="btn btn-sm" data-event-filter="story" aria-pressed="false">Story ({marathons})</button>
        <button type="button" class="btn btn-sm" data-event-filter="exchange" aria-pressed="false">Exchange ({minings})</button>
      </div>
      <label for="events-duration-select" class="hint" style="margin:0 0 0 auto">Run length</label>
      <select id="events-duration-select" aria-label="Run length" style="flex:0 0 auto;min-width:130px">
        <option value="7d" selected>7 days</option>
        <option value="3d">3 days</option>
        <option value="24h">24 hours</option>
        <option value="1h">1 hour (test)</option>
        <option value="30d">30 days</option>
      </select>
      <input id="events-search-input" type="search" placeholder="Search title, idol, or ID..." aria-label="Search events">
    </div>
    <div class="table-wrap">
      <table class="data-table" id="events-catalog-table">
        <thead>
          <tr><th>ID</th><th>Event &amp; Featured Idols</th><th>Type</th><th>Contents</th><th>Action</th></tr>
        </thead>
        <tbody>{table_rows}</tbody>
      </table>
    </div>
  </section>
  {leaderboard_panel_html}"#,
        total = summaries.len(),
        marathons = marathon_count,
        minings = mining_count,
        banner = banner,
        active_html = active_html,
        custom_banners_table = custom_banners_table,
        preset_buttons = preset_buttons,
        table_rows = table_rows,
        leaderboard_panel_html = leaderboard_panel_html,
    );

    let extra_js = r#"(function(){
  var filter = 'all';
  var dur = document.getElementById('events-duration-select');
  var search = document.getElementById('events-search-input');
  var countEl = document.getElementById('events-visible-count');
  var rows = Array.prototype.slice.call(document.querySelectorAll('#events-catalog-table tbody tr'));
  var buttons = Array.prototype.slice.call(document.querySelectorAll('[data-event-filter]'));
  function syncDuration() {
    if (!dur) return;
    document.querySelectorAll('.event-duration-input').forEach(function(inp){ inp.value = dur.value; });
  }
  function applyFilters() {
    var q = (search ? search.value : '').trim().toLowerCase();
    var visible = 0;
    rows.forEach(function(tr){
      var kindOk = filter === 'all' || tr.getAttribute('data-event-kind') === filter;
      var textOk = !q || (tr.getAttribute('data-event-search') || '').indexOf(q) !== -1;
      var show = kindOk && textOk;
      tr.style.display = show ? '' : 'none';
      if (show) visible++;
    });
    if (countEl) countEl.textContent = String(visible);
  }
  buttons.forEach(function(btn){
    btn.addEventListener('click', function(){
      filter = btn.getAttribute('data-event-filter') || 'all';
      buttons.forEach(function(b){
        var active = b === btn;
        b.classList.toggle('btn-primary', active);
        b.setAttribute('aria-pressed', active ? 'true' : 'false');
      });
      applyFilters();
    });
  });
  if (dur) { dur.addEventListener('change', syncDuration); syncDuration(); }
  if (search) search.addEventListener('input', applyFilters);
  document.querySelectorAll('form[data-confirm]').forEach(function(form){
    form.addEventListener('submit', function(ev){
      var msg = form.getAttribute('data-confirm');
      if (msg && !window.confirm(msg)) ev.preventDefault();
    });
  });
})();"#;

    Html(render_auth_page(
        NavPage::Events,
        &auth.username,
        "Live Events - IdolFestive Web Admin",
        &main_html,
        "",
        extra_js,
    ))
    .into_response()
}

async fn events_start(
    _auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<EventStartForm>,
) -> Response {
    let locale = state.locales.get(Some("en"));
    let Some(event_type) = locale.serverdata.events.event_type_of(form.event_id) else {
        return events_redirect(
            None,
            Some(&format!(
                "Event #{} is not present in the loaded event catalog.",
                form.event_id
            )),
        );
    };
    let (live_secs, result_secs, preset_label) =
        event_duration_preset_secs(form.duration.as_deref().unwrap_or("7d"));
    let cfg = ActiveEventConfig::start_now(form.event_id, event_type, live_secs, result_secs);
    let name =
        locale
            .serverdata
            .events
            .event_name(form.event_id, &locale.language, &locale.dictionary);
    match state.userdata.set_active_event(&cfg) {
        Ok(()) => events_redirect(
            Some(&format!(
                "Started event #{} ({}) [{}]. Return to Home in SIFAS to see it live.",
                form.event_id, name, preset_label
            )),
            None,
        ),
        Err(err) => events_redirect(None, Some(&err.to_string())),
    }
}

async fn events_stop(_auth: AuthenticatedWebAdmin, State(state): State<Arc<AppState>>) -> Response {
    match state.userdata.clear_active_event() {
        Ok(()) => events_redirect(Some("Stopped the active event."), None),
        Err(err) => events_redirect(None, Some(&err.to_string())),
    }
}

async fn events_reset(
    _auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<EventResetForm>,
) -> Response {
    match state.userdata.reset_event_progress(form.event_id) {
        Ok(n) => events_redirect(
            Some(&format!(
                "Cleared progress for {} participant(s) on event #{}.",
                n, form.event_id
            )),
            None,
        ),
        Err(err) => events_redirect(None, Some(&err.to_string())),
    }
}

async fn events_toggle_gacha(
    _auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
) -> Response {
    let Ok(Some(mut active)) = state.userdata.get_active_event() else {
        return events_redirect(None, Some("No active event to configure."));
    };
    active.enable_event_gacha = !active.enable_event_gacha;
    let enabled = active.enable_event_gacha;
    match state.userdata.set_active_event(&active) {
        Ok(()) => events_redirect(
            Some(if enabled {
                "Enabled automatic Event Pick-Up Scouting banner."
            } else {
                "Disabled automatic Event Pick-Up Scouting banner."
            }),
            None,
        ),
        Err(err) => events_redirect(None, Some(&err.to_string())),
    }
}

async fn events_distribute_rewards(
    _auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
) -> Response {
    let locale = state.locales.get(Some("en"));
    match state
        .userdata
        .distribute_active_event_ranking_rewards(&locale, true)
    {
        Ok(Some(summary)) => {
            let msg = if summary.already_distributed {
                format!(
                    "Ranking rewards for \"{}\" were already distributed.",
                    summary.event_name
                )
            } else if summary.rewarded_users == 0 {
                format!(
                    "No scored players (> 0 EP) found for \"{}\".",
                    summary.event_name
                )
            } else {
                format!(
                    "Delivered {} present(s) to {} ranked player(s) for \"{}\".",
                    summary.total_presents_sent, summary.rewarded_users, summary.event_name
                )
            };
            events_redirect(Some(&msg), None)
        }
        Ok(None) => events_redirect(None, Some("No active event to pay out.")),
        Err(err) => events_redirect(None, Some(&err.to_string())),
    }
}

#[derive(Debug, Deserialize)]
struct BannerPresetForm {
    preset_key: String,
    #[serde(default)]
    duration: Option<String>,
}

async fn events_banner_preset(
    _auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<BannerPresetForm>,
) -> Response {
    let Some(preset) = custom_gacha_presets()
        .into_iter()
        .find(|p| p.key == form.preset_key)
    else {
        return events_redirect(None, Some("Unknown Scouting banner preset."));
    };
    let (live_secs, _, dur_label) =
        event_duration_preset_secs(form.duration.as_deref().unwrap_or("7d"));
    let now = Utc::now().timestamp();
    let banner = CustomGachaBannerConfig {
        gacha_master_id: 0,
        title: preset.title.to_string(),
        banner_kind: preset.banner_kind.to_string(),
        banner_image_asset: preset.banner_image_asset.to_string(),
        featured_card_ids: preset.featured_card_ids.to_vec(),
        start_at: now - 60,
        end_at: now + live_secs,
        enabled: true,
    };
    match state.userdata.upsert_custom_gacha_banner(banner) {
        Ok(saved) => events_redirect(
            Some(&format!(
                "Launched \"{}\" (#{}) for {}. Re-open Scouting in SIFAS.",
                saved.title, saved.gacha_master_id, dur_label
            )),
            None,
        ),
        Err(err) => events_redirect(None, Some(&err.to_string())),
    }
}

#[derive(Debug, Deserialize)]
struct BannerCreateForm {
    title: String,
    card_ids: String,
    #[serde(default)]
    banner_art: Option<String>,
    #[serde(default)]
    duration: Option<String>,
}

async fn events_banner_create(
    _auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<BannerCreateForm>,
) -> Response {
    let title = form.title.trim();
    if title.is_empty() {
        return events_redirect(None, Some("Enter a title for the custom Scouting banner."));
    }
    let locale = state.locales.get(Some("en"));
    let card_ids: Vec<i32> = form
        .card_ids
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<i32>().ok())
        .filter(|id| locale.masterdata.cards.contains_key(id))
        .collect();
    if card_ids.is_empty() {
        return events_redirect(
            None,
            Some("Provide at least one valid SIFAS card master ID (e.g. 301063001, 300022001)."),
        );
    }
    let art = form.banner_art.as_deref().unwrap_or("@_c");
    let kind = match art {
        ">!G" => "fes",
        "<1F" => "party",
        "@_c" => "pickup",
        _ => "custom",
    };
    let (live_secs, _, dur_label) =
        event_duration_preset_secs(form.duration.as_deref().unwrap_or("7d"));
    let now = Utc::now().timestamp();
    let banner = CustomGachaBannerConfig {
        gacha_master_id: 0,
        title: title.to_string(),
        banner_kind: kind.to_string(),
        banner_image_asset: art.to_string(),
        featured_card_ids: card_ids,
        start_at: now - 60,
        end_at: now + live_secs,
        enabled: true,
    };
    match state.userdata.upsert_custom_gacha_banner(banner) {
        Ok(saved) => events_redirect(
            Some(&format!(
                "Launched custom banner \"{}\" (#{}) for {}.",
                saved.title, saved.gacha_master_id, dur_label
            )),
            None,
        ),
        Err(err) => events_redirect(None, Some(&err.to_string())),
    }
}

#[derive(Debug, Deserialize)]
struct BannerToggleForm {
    gacha_master_id: i32,
    enabled: String,
}

async fn events_banner_toggle(
    _auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<BannerToggleForm>,
) -> Response {
    let en = form.enabled == "1" || form.enabled.eq_ignore_ascii_case("true");
    match state
        .userdata
        .toggle_custom_gacha_banner(form.gacha_master_id, en)
    {
        Ok(true) => events_redirect(
            Some(if en {
                "Enabled limited Scouting banner."
            } else {
                "Paused limited Scouting banner."
            }),
            None,
        ),
        Ok(false) => events_redirect(None, Some("Banner not found.")),
        Err(err) => events_redirect(None, Some(&err.to_string())),
    }
}

#[derive(Debug, Deserialize)]
struct BannerDeleteForm {
    gacha_master_id: i32,
}

async fn events_banner_delete(
    _auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<BannerDeleteForm>,
) -> Response {
    match state
        .userdata
        .delete_custom_gacha_banner(form.gacha_master_id)
    {
        Ok(true) => events_redirect(Some("Removed limited Scouting banner."), None),
        Ok(false) => events_redirect(None, Some("Banner not found.")),
        Err(err) => events_redirect(None, Some(&err.to_string())),
    }
}

#[derive(Debug, Default, Deserialize)]
struct ApkPageQuery {
    #[serde(default)]
    src: Option<String>,
    #[serde(default)]
    patched: Option<String>,
    #[serde(default)]
    msg: Option<String>,
    #[serde(default)]
    err: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ApkPatchForm {
    inspected_src: String,
    #[serde(default)]
    output_filename: String,
    #[serde(default)]
    server_url: String,
    #[serde(default)]
    replace_rsa_key: Option<String>,
    #[serde(default)]
    apply_stock_delta: Option<String>,
    #[serde(default)]
    strip_stock_incompatible_libs: Option<String>,
    #[serde(default)]
    strip_embedded_zip: Option<String>,
    #[serde(default)]
    inject_rust_bridge: Option<String>,
    #[serde(default)]
    inject_billing_overlay: Option<String>,
    #[serde(default)]
    redirect_telemetry_to_server: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ApkDownloadQuery {
    file: String,
}

fn resolve_allowed_apk_path(
    workspace_root: &Path,
    raw: &str,
) -> Result<std::path::PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Select or enter a source APK path first.".to_string());
    }
    let candidate = {
        let p = Path::new(trimmed);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            workspace_root.join(p)
        }
    };
    let canon = fs::canonicalize(&candidate)
        .map_err(|_| format!("Source APK not found: {}", candidate.display()))?;
    if !canon.is_file()
        || !canon
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("apk"))
    {
        return Err("Selected path must be an existing .apk file.".to_string());
    }
    let allowed_roots: Vec<std::path::PathBuf> = [
        workspace_root.to_path_buf(),
        workspace_root.join("backup"),
    ]
    .into_iter()
    .filter_map(|p| fs::canonicalize(p).ok())
    .collect();
    if !allowed_roots.iter().any(|r| canon.starts_with(r)) {
        return Err(
            "For security, Web Admin APK inspection only allows .apk files inside the workspace or backup/ folders."
                .to_string(),
        );
    }
    Ok(canon)
}

fn sanitize_output_apk_filename(raw: &str) -> Result<String, String> {
    let mut name = raw.trim().to_string();
    if name.is_empty() {
        name = "LLAS_patched.apk".to_string();
    }
    if !name.to_ascii_lowercase().ends_with(".apk") {
        name.push_str(".apk");
    }
    let p = Path::new(&name);
    let mut comps = p.components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(_)), None)
            if !name.contains('/') && !name.contains('\\') && !name.contains("..") =>
        {
            Ok(name)
        }
        _ => Err("Output filename must be a simple .apk filename without directories.".to_string()),
    }
}

fn apk_redirect(
    src: Option<&str>,
    patched: Option<&str>,
    msg: Option<&str>,
    err: Option<&str>,
) -> Response {
    let mut params = Vec::new();
    if let Some(s) = src.filter(|v| !v.is_empty()) {
        params.push(format!("src={}", url_encode_query(s)));
    }
    if let Some(p) = patched.filter(|v| !v.is_empty()) {
        params.push(format!("patched={}", url_encode_query(p)));
    }
    if let Some(m) = msg.filter(|v| !v.is_empty()) {
        params.push(format!("msg={}", url_encode_query(m)));
    }
    if let Some(e) = err.filter(|v| !v.is_empty()) {
        params.push(format!("err={}", url_encode_query(e)));
    }
    let target = if params.is_empty() {
        "/webui/apk/".to_string()
    } else {
        format!("/webui/apk/?{}", params.join("&"))
    };
    Redirect::to(&target).into_response()
}

async fn apk_patcher_page(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Query(query): Query<ApkPageQuery>,
) -> Response {
    let ws_root = state.paths.workspace_root.clone();
    let pub_pem = state.paths.public_key_pem.canonical_path.clone();
    let discovered = discover_workspace_apks(&ws_root);
    let (bridge_so, unpack_so) = detect_rust_bridge_artifacts(&ws_root);
    let main_shim_so = detect_rust_main_shim(&ws_root);
    let billing_overlay_dex = detect_billing_overlay_dex(&ws_root);

    let mut banner = String::new();
    if let Some(msg) = query.msg.as_deref().filter(|s| !s.trim().is_empty()) {
        banner.push_str(&format!(
            "<div class=\"notice notice-ok\" role=\"status\">{}</div>",
            escape_html(msg)
        ));
    }
    if let Some(err) = query.err.as_deref().filter(|s| !s.trim().is_empty()) {
        banner.push_str(&format!(
            "<div class=\"notice notice-err\" role=\"alert\">{}</div>",
            escape_html(err)
        ));
    }
    if let Some(patched_file) = query.patched.as_deref().filter(|s| !s.trim().is_empty())
        && sanitize_output_apk_filename(patched_file).is_ok()
    {
        banner.push_str(&format!(
            "<div class=\"notice notice-ok\" role=\"status\">Patched APK ready: <code>backup/{f}</code> | <a class=\"btn btn-sm btn-primary\" href=\"/webui/apk/download?file={q}\" style=\"margin-left:0.5rem\">Download Patched APK</a></div>",
            f = escape_html(patched_file),
            q = url_encode_query(patched_file),
        ));
    }

    let selected_raw = query.src.as_deref().map(str::trim).unwrap_or("");
    let mut inspect_err: Option<String> = None;
    let inspection = if !selected_raw.is_empty() {
        match resolve_allowed_apk_path(&ws_root, selected_raw) {
            Ok(resolved_apk) => {
                let ws_bg = ws_root.clone();
                let pem_bg = pub_pem.clone();
                let apk_bg = resolved_apk.clone();
                match tokio::task::spawn_blocking(move || {
                    inspect_apk_with_workspace(&apk_bg, Some(&pem_bg), Some(&ws_bg))
                })
                .await
                {
                    Ok(Ok(rep)) => Some((resolved_apk, rep)),
                    Ok(Err(e)) => {
                        inspect_err = Some(e.to_string());
                        None
                    }
                    Err(e) => {
                        inspect_err = Some(format!("Inspection task failed: {}", e));
                        None
                    }
                }
            }
            Err(e) => {
                inspect_err = Some(e);
                None
            }
        }
    } else {
        None
    };

    if let Some(ref e) = inspect_err {
        banner.push_str(&format!(
            "<div class=\"notice notice-err\" role=\"alert\">{}</div>",
            escape_html(e)
        ));
    }

    let mut apk_options_html = String::new();
    for p in &discovered {
        let rel = p
            .strip_prefix(&ws_root)
            .map(|r| r.display().to_string())
            .unwrap_or_else(|_| p.display().to_string());
        let label = p.file_name().and_then(|n| n.to_str()).unwrap_or(&rel);
        let sel = if selected_raw == rel || selected_raw == p.display().to_string() {
            " selected"
        } else {
            ""
        };
        apk_options_html.push_str(&format!(
            "<option value=\"{val}\"{sel}>{lbl} ({rel})</option>",
            val = escape_html(&rel),
            sel = sel,
            lbl = escape_html(label),
            rel = escape_html(&rel),
        ));
    }

    let toolchain_tags = format!(
        "<span class=\"{b_cls}\">libIdolFestive.so {b_st}</span> \
         <span class=\"{u_cls}\">libUnpackIdolFestive.so {u_st}</span> \
         <span class=\"{m_cls}\">libmain.so {m_st}</span> \
         <span class=\"{d_cls}\">classes2.dex {d_st}</span>",
        b_cls = if bridge_so.is_some() {
            "tag-ok"
        } else {
            "tag-skip"
        },
        b_st = if bridge_so.is_some() { "OK" } else { "missing" },
        u_cls = if unpack_so.is_some() {
            "tag-ok"
        } else {
            "tag-skip"
        },
        u_st = if unpack_so.is_some() { "OK" } else { "missing" },
        m_cls = if main_shim_so.is_some() {
            "tag-ok"
        } else {
            "tag-skip"
        },
        m_st = if main_shim_so.is_some() {
            "OK"
        } else {
            "missing"
        },
        d_cls = if billing_overlay_dex.is_some() {
            "tag-ok"
        } else {
            "tag-skip"
        },
        d_st = if billing_overlay_dex.is_some() {
            "OK"
        } else {
            "missing"
        },
    );

    let cfg = state.config.read().clone();
    let default_target_url = format!(
        "http://{}",
        cfg.server_address.replace("0.0.0.0:", "127.0.0.1:")
    );

    let inspection_and_patch_html = if let Some((ref resolved_path, ref info)) = inspection {
        let st = &info.structure;
        let base_cls = match st.base_kind {
            ApkBaseKind::StockOfficial => "tag-skip",
            ApkBaseKind::PrePatchedExternal => "tag-ok",
            ApkBaseKind::PrePatchedEmbedded => "tag-neutral",
            ApkBaseKind::UnknownCustom => "tag-err",
        };
        let align_badge = if st.all_arm64_libs_16kb_ready {
            "<span class=\"tag-ok\">Android 15 16 KB ELF: All OK</span>".to_string()
        } else {
            format!(
                "<span class=\"tag-skip\">16 KB ELF: {} lib(s) at 4 KB</span>",
                st.non_16kb_arm64_libs.len()
            )
        };
        let hook_badge = if st.has_unity_bridge_dex_hook {
            "<span class=\"tag-ok\">UnityPlayer DEX hook</span>"
        } else if st.has_libmain_trampoline {
            "<span class=\"tag-ok\">libmain.so trampoline</span>"
        } else {
            "<span class=\"tag-neutral\">Stock DEX -&gt; libmain.so trampoline</span>"
        };

        let mut plan_rows = String::new();
        for item in &st.action_plan {
            let sev_badge = match item.severity.as_str() {
                "required" => "<span class=\"tag-err\">Required</span>",
                "warning" => "<span class=\"tag-skip\">Warning</span>",
                "ok" => "<span class=\"tag-ok\">OK</span>",
                _ => "<span class=\"tag-neutral\">Recommended</span>",
            };
            plan_rows.push_str(&format!(
                "<tr><td>{sev}</td><td><strong>{title}</strong></td><td>{detail}</td></tr>",
                sev = sev_badge,
                title = escape_html(&item.title),
                detail = escape_html(&item.detail),
            ));
        }

        let non16_note = if st.non_16kb_arm64_libs.is_empty() {
            "All arm64-v8a libraries are 16 KB+ aligned.".to_string()
        } else {
            st.non_16kb_arm64_libs
                .iter()
                .map(|l| {
                    format!(
                        "{} ({:#x})",
                        l.entry_name.rsplit('/').next().unwrap_or(&l.entry_name),
                        l.min_pt_load_align
                    )
                })
                .collect::<Vec<_>>()
                .join(", ")
        };

        let def_delta = st.eos_crash_patch_status == "stock_delta_ready";
        let def_strip_stock = st.has_armeabi_v7a || !st.firebase_cpp_libs.is_empty();
        let def_strip_emb = info.has_embedded_server_zip;
        let def_bridge = if st.has_unity_bridge_dex_hook {
            bridge_so.is_some() && unpack_so.is_some()
        } else {
            bridge_so.is_some() && main_shim_so.is_some()
        };
        let def_billing_overlay = def_bridge && billing_overlay_dex.is_some();
        let default_out_name = if st.base_kind == ApkBaseKind::StockOfficial {
            "LLAS_GL_3.12.0_stock_patched.apk"
        } else {
            "LLAS_patched.apk"
        };
        let inspected_rel = resolved_path
            .strip_prefix(&ws_root)
            .map(|r| r.display().to_string())
            .unwrap_or_else(|_| resolved_path.display().to_string());

        format!(
            r#"  <section class="panel" aria-labelledby="apk-struct-heading">
    <div class="panel-head">
      <div style="display:flex;align-items:center;gap:0.5rem;flex-wrap:wrap">
        <h2 id="apk-struct-heading" style="margin:0">Step 1 Complete: APK Structure &amp; Required Patch Plan</h2>
        <span class="{base_cls}">{base_label}</span>
        {hook_badge}
        {align_badge}
      </div>
      <span class="tag-neutral">{region} | IL2CPP v{meta_ver} | {size_mib:.1} MiB</span>
    </div>
    <div class="stat-grid" style="margin-bottom:0.9rem">
      <div class="stat"><div class="stat-label">Current Endpoint</div><div class="stat-value" style="font-size:0.85rem"><code>{curr_url}</code></div></div>
      <div class="stat"><div class="stat-label">ABIs / Native Libs</div><div class="stat-value" style="font-size:0.88rem">{abis} ({arm64_cnt} arm64 / {arm32_cnt} arm32)</div></div>
      <div class="stat"><div class="stat-label">EOS &amp; Crash Status</div><div class="stat-value" style="font-size:0.88rem">{eos_status}</div></div>
      <div class="stat"><div class="stat-label">Telemetry Audit</div><div class="stat-value" style="font-size:0.88rem">{tel_local} local / {tel_third} 3rd-party</div></div>
    </div>
    <p class="muted" style="margin-top:0"><strong>Non-16 KB arm64-v8a libs in source:</strong> {non16_note}</p>
    <div class="table-wrap" tabindex="0" role="region" aria-labelledby="apk-struct-heading">
      <table>
        <thead><tr><th>Priority</th><th>Action / Check</th><th>Details</th></tr></thead>
        <tbody>{plan_rows}</tbody>
      </table>
    </div>
  </section>

  <section class="panel" aria-labelledby="apk-patch-heading">
    <div class="panel-head">
      <h2 id="apk-patch-heading">Step 2: Patch &amp; Sign Acknowledged APK</h2>
      <span class="tag-ok">Structure Acknowledged</span>
    </div>
    <form method="post" action="/webui/apk/patch" aria-labelledby="apk-patch-heading">
      <input type="hidden" name="inspected_src" value="{inspected_rel}">
      <div class="form-grid">
        <div class="field">
          <label for="server_url">Target Server URL(s)</label>
          <input id="server_url" name="server_url" value="{default_target_url}" placeholder="http://192.168.1.50:8080, http://127.0.0.1:8080" required>
          <span class="field-help">Comma-separated list when Rust Bridge is enabled (also supports LAN auto-seeker).</span>
        </div>
        <div class="field">
          <label for="output_filename">Output Filename (saved in backup/)</label>
          <input id="output_filename" name="output_filename" value="{default_out_name}" required>
          <span class="field-help">Saved safely under <code>backup/</code> with a direct download link after signing.</span>
        </div>
        <div class="field field-wide">
          <label>Patch Options (pre-selected from Step 1 structure audit)</label>
          <div style="display:flex;flex-direction:column;gap:0.45rem;padding-top:0.25rem">
            <label style="display:inline-flex;align-items:center;gap:0.45rem;font-weight:500">
              <input type="checkbox" name="apply_stock_delta" value="1"{chk_delta}> Apply verified Stock 3.12.0 EOS &amp; Unity crash delta (preserves 64 KB stock libPenguin.so)
            </label>
            <label style="display:inline-flex;align-items:center;gap:0.45rem;font-weight:500">
              <input type="checkbox" name="strip_stock_incompatible_libs" value="1"{chk_strip_stock}> Strip 32-bit armeabi-v7a &amp; 4 KB Firebase C++ libs (16 KB Android 15 ready)
            </label>
            <label style="display:inline-flex;align-items:center;gap:0.45rem;font-weight:500">
              <input type="checkbox" name="inject_rust_bridge" value="1"{chk_bridge}> Inject 16 KB Rust Bridge libIdolFestive.so + LAN Host Seeker (auto-selects UnityPlayer hook or libmain.so trampoline)
            </label>
            <label style="display:inline-flex;align-items:center;gap:0.45rem;font-weight:500">
              <input type="checkbox" name="inject_billing_overlay" value="1"{chk_billing_overlay}> Inject IdolFestive Private Exchange checkout overlay (classes2.dex) for in-game currency Shop &amp; All Stars Pass
            </label>
            <label style="display:inline-flex;align-items:center;gap:0.45rem;font-weight:500">
              <input type="checkbox" name="strip_embedded_zip" value="1"{chk_strip_emb}> Strip legacy assets/idolfestive.zip (~348 MiB)
            </label>
            <label style="display:inline-flex;align-items:center;gap:0.45rem;font-weight:500">
              <input type="checkbox" name="replace_rsa_key" value="1" checked> Embed active server publickey.pem into global-metadata.dat
            </label>
            <label style="display:inline-flex;align-items:center;gap:0.45rem;font-weight:500">
              <input type="checkbox" name="redirect_telemetry_to_server" value="1" checked> Redirect third-party DEX telemetry URLs locally
            </label>
          </div>
        </div>
      </div>
      <div class="btn-row">
        <button type="submit" class="btn btn-primary">Patch, Align (16 KB) &amp; Sign APK</button>
      </div>
    </form>
  </section>"#,
            base_cls = base_cls,
            base_label = escape_html(&st.base_kind_label),
            hook_badge = hook_badge,
            align_badge = align_badge,
            region = escape_html(&info.detected_region),
            meta_ver = info.metadata_version,
            size_mib = info.apk_size_bytes as f64 / (1024.0 * 1024.0),
            curr_url = escape_html(&info.current_server_url),
            abis = escape_html(&st.abis.join(", ")),
            arm64_cnt = st.arm64_lib_count,
            arm32_cnt = st.armeabi_v7a_lib_count,
            eos_status = escape_html(&st.eos_crash_patch_status),
            tel_local = info.security_audit.redirected_telemetry_count,
            tel_third = info.security_audit.third_party_telemetry_count,
            non16_note = escape_html(&non16_note),
            plan_rows = plan_rows,
            inspected_rel = escape_html(&inspected_rel),
            default_target_url = escape_html(&default_target_url),
            default_out_name = default_out_name,
            chk_delta = if def_delta { " checked" } else { "" },
            chk_strip_stock = if def_strip_stock { " checked" } else { "" },
            chk_bridge = if def_bridge { " checked" } else { "" },
            chk_billing_overlay = if def_billing_overlay { " checked" } else { "" },
            chk_strip_emb = if def_strip_emb { " checked" } else { "" },
        )
    } else {
        "<div class=\"notice notice-warn\" role=\"note\"><strong>Inspect APK Structure First:</strong> Select a source APK above and click <strong>Inspect APK Structure</strong> before patching. IdolFestive will identify whether the APK is a clean Stock 3.12.0 build or a Pre-Patched build, audit 16 KB ELF alignment, and list every required step.</div>".to_string()
    };

    let main_html = format!(
        r#"  <div class="page-head">
    <div class="page-head-text">
      <h1>SIFAS APK Patcher</h1>
      <p class="lead">Inspect APK structure first (Stock 3.12.0 vs. Pre-Patched, 16 KB Android 15 ELF audit, EOS/crash delta match), then patch, align, and sign cleanly.</p>
    </div>
  </div>
  {banner}

  <section class="panel" aria-labelledby="apk-select-heading">
    <div class="panel-head">
      <h2 id="apk-select-heading">Step 1: Select &amp; Inspect Source APK</h2>
      <div style="display:flex;gap:0.4rem;flex-wrap:wrap">{toolchain_tags}</div>
    </div>
    <form method="get" action="/webui/apk/" aria-labelledby="apk-select-heading">
      <div class="form-grid">
        <div class="field field-wide">
          <label for="src">Detected Workspace APKs</label>
          <select id="src" name="src" required>
            <option value="">-- Select an APK to inspect --</option>
            {apk_options_html}
          </select>
          <span class="field-help">Place clean stock APKPure or pre-patched SIFAS APKs in the workspace root or <code>backup/</code>.</span>
        </div>
      </div>
      <div class="btn-row">
        <button type="submit" class="btn btn-primary">Inspect APK Structure</button>
      </div>
    </form>
  </section>

  {inspection_and_patch_html}"#,
        banner = banner,
        toolchain_tags = toolchain_tags,
        apk_options_html = apk_options_html,
        inspection_and_patch_html = inspection_and_patch_html,
    );

    let html = render_auth_page(
        NavPage::Apk,
        &auth.username,
        "APK Patcher",
        &main_html,
        "IdolFestive Dual-Mode APK Inspector &amp; Patcher",
        "",
    );
    html_response_no_store(StatusCode::OK, html)
}

async fn apk_patch_submit(
    _auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Form(form): Form<ApkPatchForm>,
) -> Response {
    let ws_root = state.paths.workspace_root.clone();
    let source_apk = match resolve_allowed_apk_path(&ws_root, &form.inspected_src) {
        Ok(p) => p,
        Err(e) => return apk_redirect(Some(&form.inspected_src), None, None, Some(&e)),
    };
    let out_name = match sanitize_output_apk_filename(&form.output_filename) {
        Ok(n) => n,
        Err(e) => return apk_redirect(Some(&form.inspected_src), None, None, Some(&e)),
    };
    let output_apk = state.paths.backup_dir.join(&out_name);
    if output_apk == source_apk {
        return apk_redirect(
            Some(&form.inspected_src),
            None,
            None,
            Some("Output filename cannot overwrite the source APK."),
        );
    }

    let inject_bridge = checkbox_truthy(form.inject_rust_bridge.as_deref());
    let inject_billing_overlay =
        inject_bridge && checkbox_truthy(form.inject_billing_overlay.as_deref());
    let (bridge_so, unpack_so) = detect_rust_bridge_artifacts(&ws_root);
    let main_shim_so = detect_rust_main_shim(&ws_root);
    let billing_overlay_dex = detect_billing_overlay_dex(&ws_root);
    let target_url = form.server_url.trim().to_string();

    let req = ApkPatchRequest {
        source_apk,
        output_apk,
        workspace_root: ws_root.clone(),
        new_server_url: target_url.clone(),
        server_public_key_pem: Some(state.paths.public_key_pem.canonical_path.clone()),
        replace_rsa_key: checkbox_truthy(form.replace_rsa_key.as_deref()),
        strip_embedded_server_zip: checkbox_truthy(form.strip_embedded_zip.as_deref())
            || inject_bridge,
        strip_stock_incompatible_libs: checkbox_truthy(
            form.strip_stock_incompatible_libs.as_deref(),
        ),
        apply_stock_delta: checkbox_truthy(form.apply_stock_delta.as_deref()),
        redirect_telemetry_to_server: checkbox_truthy(form.redirect_telemetry_to_server.as_deref()),
        inject_rust_bridge: inject_bridge,
        bridge_lib_so: bridge_so,
        unpack_lib_so: unpack_so,
        main_shim_so,
        bridge_config_json: if inject_bridge {
            Some(build_bridge_config_json(&target_url))
        } else {
            None
        },
        inject_billing_overlay,
        billing_overlay_dex,
    };

    let res = tokio::task::spawn_blocking(move || patch_apk(&req)).await;
    match res {
        Ok(Ok(rep)) => {
            let msg = format!(
                "Patched {} ({:.1} MiB in {:.1}s | bridge: {} | billing overlay: {} | delta: {} | stripped {} stock libs | 16 KB ready: {} | signed/verified: {}/{})",
                out_name,
                rep.output_size_bytes as f64 / (1024.0 * 1024.0),
                rep.elapsed_ms / 1000.0,
                rep.bridge_injection_mode,
                rep.injected_billing_overlay,
                rep.applied_stock_delta_id.as_deref().unwrap_or("none"),
                rep.stripped_stock_libs_count,
                rep.output_16kb_ready,
                rep.signed,
                rep.verified,
            );
            apk_redirect(Some(&form.inspected_src), Some(&out_name), Some(&msg), None)
        }
        Ok(Err(e)) => apk_redirect(Some(&form.inspected_src), None, None, Some(&e.to_string())),
        Err(e) => apk_redirect(
            Some(&form.inspected_src),
            None,
            None,
            Some(&format!("Patcher worker error: {}", e)),
        ),
    }
}

async fn apk_download_patched(
    _auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Query(query): Query<ApkDownloadQuery>,
) -> Response {
    let Ok(safe_name) = sanitize_output_apk_filename(&query.file) else {
        return (StatusCode::BAD_REQUEST, "Invalid APK filename").into_response();
    };
    let path = state.paths.backup_dir.join(&safe_name);
    let Ok(bytes) = tokio::fs::read(&path).await else {
        return (StatusCode::NOT_FOUND, "Patched APK not found").into_response();
    };
    let disp = format!("attachment; filename=\"{}\"", safe_name);
    (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                "application/vnd.android.package-archive".to_string(),
            ),
            (header::CONTENT_DISPOSITION, disp),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        bytes,
    )
        .into_response()
}

#[derive(Debug, Default, Deserialize)]
struct HelpQuery {
    #[serde(default)]
    tab: Option<String>,
}

async fn help_resources_page(
    auth: AuthenticatedWebAdmin,
    State(state): State<Arc<AppState>>,
    Query(query): Query<HelpQuery>,
) -> Response {
    let default_locale = state.locales.get(None);
    let master = &default_locale.masterdata;
    let dict = &default_locale.dictionary;

    let active_tab = match query.tab.as_deref() {
        Some("types") => "types",
        Some("presets") => "presets",
        Some("cards") => "cards",
        _ => "guide",
    };

    let mut member_names: HashMap<i32, String> = HashMap::with_capacity(master.members.len());
    for (mid, member) in &master.members {
        let resolved = dict.resolve(&member.name_key);
        let display = if resolved.is_empty() || resolved == member.name_key {
            format!("Member #{}", mid)
        } else {
            resolved
        };
        member_names.insert(*mid, display);
    }

    let mut content_type_rows = String::new();
    for c in CONTENT_TYPE_CATALOG {
        let search_blob = format!(
            "{} 0x{:02x} {} {} {} {} {}",
            c.id, c.id, c.enum_name, c.category, c.id_rule, c.master_table, c.storage_note
        )
        .to_ascii_lowercase();
        content_type_rows.push_str(&format!(
            "<tr data-search=\"{search}\"><td class=\"num\"><strong>{id}</strong> <span class=\"muted\">(0x{id:02x})</span></td><td><code>{enum_name}</code></td><td>{category}</td><td>{id_rule}</td><td><code>{table}</code></td><td>{storage}</td></tr>",
            search = escape_html(&search_blob),
            id = c.id,
            enum_name = escape_html(c.enum_name),
            category = escape_html(c.category),
            id_rule = escape_html(c.id_rule),
            table = escape_html(c.master_table),
            storage = escape_html(c.storage_note),
        ));
    }

    let mut preset_rows = String::new();
    for p in DELIVERABLE_ITEM_PRESETS {
        let type_label = content_type_label(p.content_type);
        let search_blob = format!(
            "{} {} {} {} {} {}",
            p.group, p.name, p.content_type, type_label, p.content_id, p.note
        )
        .to_ascii_lowercase();
        let prefill_href = format!(
            "/webui/user/?tab=present&prefill_type={}&prefill_id={}&prefill_amount={}&prefill_title={}",
            p.content_type,
            p.content_id,
            p.suggested_amount,
            url_encode_query(p.name),
        );
        preset_rows.push_str(&format!(
            "<tr data-search=\"{search}\"><td><span class=\"tag-neutral\">{group}</span></td><td><strong>{name}</strong></td><td><code>{ct}</code> {type_label}</td><td class=\"num\"><code>{cid}</code></td><td class=\"num\">{amt}</td><td class=\"muted\">{note}</td><td><a class=\"btn btn-sm\" href=\"{href}\">Load in Accounts</a></td></tr>",
            search = escape_html(&search_blob),
            group = escape_html(p.group),
            name = escape_html(p.name),
            ct = p.content_type,
            type_label = escape_html(type_label),
            cid = p.content_id,
            amt = format_commas(p.suggested_amount),
            note = escape_html(p.note),
            href = prefill_href,
        ));
    }

    let mut sorted_cards: Vec<_> = master.cards.values().collect();
    sorted_cards.sort_by_key(|c| c.id);

    let mut card_rows = String::with_capacity(sorted_cards.len() * 240);
    for card in &sorted_cards {
        let rarity = card_rarity_label(card.card_rarity_type);
        let member_name = member_names
            .get(&card.member_m_id)
            .map(String::as_str)
            .unwrap_or("Unknown member");
        let title_key = format!("k.card_name_{}", card.id);
        let resolved_title = dict.resolve(&title_key);
        let title_display = if resolved_title.is_empty() || resolved_title == title_key {
            "-"
        } else {
            resolved_title.as_str()
        };
        let prefill_label = if title_display == "-" {
            format!("{} ({})", member_name, rarity)
        } else {
            format!("{} {} ({})", member_name, rarity, title_display)
        };
        let prefill_href = format!(
            "/webui/user/?tab=present&prefill_type={}&prefill_id={}&prefill_amount=1&prefill_title={}",
            CONTENT_TYPE_CARD,
            card.id,
            url_encode_query(&prefill_label),
        );
        let search_blob = format!("{} {} {} {}", card.id, rarity, member_name, title_display)
            .to_ascii_lowercase();
        let rarity_tag_class = match rarity {
            "UR" => "tag-ok",
            "SR" => "tag-skip",
            _ => "tag-neutral",
        };
        card_rows.push_str(&format!(
            "<tr data-rarity=\"{rarity}\" data-search=\"{search}\"><td class=\"num\"><code>{id}</code></td><td><span class=\"{tag_class}\">{rarity}</span></td><td>{member}</td><td>{title}</td><td><a class=\"btn btn-sm\" href=\"{href}\">Load in Accounts</a></td></tr>",
            rarity = rarity,
            search = escape_html(&search_blob),
            id = card.id,
            tag_class = rarity_tag_class,
            member = escape_html(member_name),
            title = escape_html(title_display),
            href = prefill_href,
        ));
    }

    let tab_attrs = |key: &str| -> (&'static str, &'static str, &'static str, &'static str) {
        if active_tab == key {
            ("true", "0", " focusgroupstart", "")
        } else {
            ("false", "-1", "", " hidden=\"until-found\"")
        }
    };
    let (g_aria, g_ti, g_fg, g_hid) = tab_attrs("guide");
    let (t_aria, t_ti, t_fg, t_hid) = tab_attrs("types");
    let (p_aria, p_ti, p_fg, p_hid) = tab_attrs("presets");
    let (c_aria, c_ti, c_fg, c_hid) = tab_attrs("cards");

    let main_html = format!(
        r##"  <div class="page-head">
    <div class="page-head-text">
      <h1>Help &amp; Resources</h1>
      <p class="lead">Server operations handbook, all {ctype_count} verified SIFAS content types, {preset_count} deliverable presets, and all {card_count} School Idol Cards from live <code>masterdata.db</code>.</p>
    </div>
  </div>

  <div class="tabs-wrap" data-tabs>
    <div class="tablist" role="tablist" aria-label="Help &amp; Resources sections" focusgroup="tablist nomemory">
      <button type="button" class="tab-btn" role="tab" id="tab-help-guide" data-tab-key="guide" aria-controls="panel-help-guide" aria-selected="{g_aria}" tabindex="{g_ti}"{g_fg}>Software Guide</button>
      <button type="button" class="tab-btn" role="tab" id="tab-help-types" data-tab-key="types" aria-controls="panel-help-types" aria-selected="{t_aria}" tabindex="{t_ti}"{t_fg}>Content Types <span class="tab-count">{ctype_count}</span></button>
      <button type="button" class="tab-btn" role="tab" id="tab-help-presets" data-tab-key="presets" aria-controls="panel-help-presets" aria-selected="{p_aria}" tabindex="{p_ti}"{p_fg}>Item Presets <span class="tab-count">{preset_count}</span></button>
      <button type="button" class="tab-btn" role="tab" id="tab-help-cards" data-tab-key="cards" aria-controls="panel-help-cards" aria-selected="{c_aria}" tabindex="{c_ti}"{c_fg}>School Idol Cards <span class="tab-count">{card_count}</span></button>
    </div>

    <div role="tabpanel" id="panel-help-guide" aria-labelledby="tab-help-guide"{g_hid}>
      <div class="tabpanel-inner">
        <section class="panel" aria-labelledby="glossary-heading">
          <h2 id="glossary-heading">Common Settings Explained &amp; Troubleshooting</h2>
          <div class="guide-grid">
            <article class="guide-card">
              <h3>Present Box: Category vs. Item ID</h3>
              <p>Every gift has an <strong>Item category</strong> (Star Gems, Card, Ticket, Show Candy) and an <strong>Item / Card ID</strong>. Currencies (Star Gems, Gold, Card EXP, Member Coins) need no ID and always send <code>0</code> automatically. For cards and items, use the <strong>Item Presets</strong> or <strong>School Idol Cards</strong> tabs and click <strong>Load in Accounts</strong> to auto-fill everything.</p>
            </article>
            <article class="guide-card">
              <h3>Asset Slice Delivery Mode (Partial File Capability)</h3>
              <p>SIFAS stores many assets as byte ranges inside larger bundles. Use <code>mapped_file</code> (auto-selected) for <strong>Local Offline CDN</strong> so this server slices directly from your <code>.tar</code> archive or folder. Use <code>nothing</code> (auto-selected) for external HTTP(S) asset mirrors so this server proxies byte ranges safely.</p>
            </article>
            <article class="guide-card">
              <h3>USB Offline vs. Wi-Fi LAN Patching</h3>
              <p>For offline USB play without Wi-Fi, patch your APK to <code>http://localhost:8080</code> and run <code>adb reverse tcp:8080 tcp:8080</code>. For Wi-Fi play on the same router, patch the APK to <code>http://&lt;your-PC-LAN-IP&gt;:8080</code> and allow TCP port <code>8080</code> through your PC firewall.</p>
            </article>
            <article class="guide-card">
              <h3>Assets Returning 404 or Stuck Downloading?</h3>
              <p>Check <strong>Overview -&gt; Offline Independence Status</strong>. If you only have GL packs locally and a JP asset is requested, enable <strong>Missing-Asset CDN Failsafe</strong> in <a href="/webui/settings/">Settings</a>. When using a local <code>.tar</code> archive, keep Primary CDN on <code>idolfestive</code> and Asset slice delivery mode on <code>mapped_file</code>.</p>
            </article>
          </div>
        </section>

        <section class="panel" aria-labelledby="guide-heading">
          <h2 id="guide-heading">Software Guide</h2>
          <div class="guide-grid">
            <article class="guide-card">
              <h3>1. Data Resolution &amp; Regional Layers</h3>
              <p>Launch with <code>--data-mode auto</code> (local workspace preferred with reference fallback), <code>real</code> (strict local non-symlink directories only), or <code>symlink</code> (read-only reference mode). Pick <code>--region-mode en</code> for lowest RAM and fastest GL startup, <code>jp</code> for JP only, or <code>all</code> for all detected regions.</p>
            </article>
            <article class="guide-card">
              <h3>2. USB Offline ADB Workflow</h3>
              <p>Patch your SIFAS APK to <code>http://localhost:8080</code>, keep your zero-extraction <code>sifas-*-cdn-assets-*.tar</code> archive or unpacked <code>meta*/</code> folder locally, set Primary CDN to <code>idolfestive</code>, and run <code>adb reverse tcp:8080 tcp:8080</code> so your phone plays fully offline with Wi-Fi disabled.</p>
            </article>
            <article class="guide-card">
              <h3>3. Missing-Asset CDN Failsafe</h3>
              <p>Configure <strong>Missing-Asset CDN Failsafe</strong> in <a href="/webui/settings/">Settings</a>. Leave it Disabled for strict local 404 behavior with zero outbound requests. Enable it with your own custom HTTP(S) mirror URL to redirect or range-proxy missing local packs (such as absent JP archives).</p>
            </article>
            <article class="guide-card">
              <h3>4. Argon2id Web Admin &amp; Reset Protocol</h3>
              <p>Web Admin credentials use Argon2id v0x13 PHC hashes stored in <code>config.json</code>. Setup and password resets are intentionally unavailable over HTTP. Run <code>idolfestive --set-webadmin-password</code> (or <code>--reset-webadmin-password</code> / <code>--disable-webadmin</code>) locally, or open Desktop GUI <strong>Settings -&gt; Web Admin Security</strong>. Existing browser sessions are invalidated immediately on hash change.</p>
            </article>
          </div>
        </section>
      </div>
    </div>

    <div role="tabpanel" id="panel-help-types" aria-labelledby="tab-help-types"{t_hid}>
      <div class="tabpanel-inner">
        <section class="panel" aria-labelledby="content-types-heading">
          <h2 id="content-types-heading">Content Types Reference ({ctype_count} active types)</h2>
          <div class="notice notice-warn" role="note">
            <strong>Unassigned enum gaps warning:</strong> Content type IDs <code>2</code>, <code>11</code>, <code>18</code>, and <code>22</code> are unassigned in SIFAS, and <code>14</code> (GiftBox) / <code>29</code> (MiningBooster) are unused in <code>masterdata.db</code>. Never use <code>2</code> for Star Gems; always use <code>1</code> (<code>CONTENT_TYPE_SNS_COIN</code>).
          </div>
          <div class="status-bar" style="margin-top:0;margin-bottom:0.85rem">
            <strong>Per-member ID formulas (mu's 1-9, Aqours 101-109, Nijigasaki 201-212):</strong><br>
            <code>Type 12</code>: Memorial Piece = <code>8000 + member_id</code> | Memento Piece = <code>18000 + member_id</code> | Signed Board = <code>28000 + member_id</code><br>
            <code>Type 21</code>: Channel Exchange Ticket = <code>50000 + member_id</code> (e.g. Honoka = <code>50001</code>, Lanzhu = <code>50212</code>)
          </div>
          <div class="filter-bar">
            <label for="ctype-filter" class="muted" style="font-weight:600">Filter content types:</label>
            <input id="ctype-filter" type="search" placeholder="Search by ID, enum name, category, or table...">
            <span id="ctype-count" class="filter-count">Showing {ctype_count} of {ctype_count} active types</span>
          </div>
          <div class="table-wrap" tabindex="0" role="region" aria-labelledby="content-types-heading">
            <table>
              <thead>
                <tr><th>ID</th><th>Enum</th><th>Category</th><th>content_id Rule</th><th>Master Table</th><th>Storage Note</th></tr>
              </thead>
              <tbody id="ctype-tbody">{content_type_rows}</tbody>
            </table>
          </div>
          <div id="ctype-empty" class="empty-state hidden" style="margin-top:0.75rem">No content types match your filter.</div>
        </section>
      </div>
    </div>

    <div role="tabpanel" id="panel-help-presets" aria-labelledby="tab-help-presets"{p_hid}>
      <div class="tabpanel-inner">
        <section class="panel" aria-labelledby="presets-heading">
          <h2 id="presets-heading">Deliverable Item Presets ({preset_count} verified items)</h2>
          <p class="lead" style="margin-bottom:0.85rem">Click <strong>Load in Accounts</strong> on any row to open the Present Box tab prefilled with verified masterdata IDs.</p>
          <div class="filter-bar">
            <label for="preset-filter" class="muted" style="font-weight:600">Filter presets:</label>
            <input id="preset-filter" type="search" placeholder="Search item name, group, type, ID, or note...">
            <span id="preset-count" class="filter-count">Showing {preset_count} of {preset_count} presets</span>
          </div>
          <div class="table-wrap" tabindex="0" role="region" aria-labelledby="presets-heading">
            <table>
              <thead>
                <tr><th>Group</th><th>Item</th><th>Content Type</th><th>Content ID</th><th>Default Qty</th><th>Notes</th><th>Action</th></tr>
              </thead>
              <tbody id="preset-tbody">{preset_rows}</tbody>
            </table>
          </div>
          <div id="preset-empty" class="empty-state hidden" style="margin-top:0.75rem">No presets match your filter.</div>
        </section>
      </div>
    </div>

    <div role="tabpanel" id="panel-help-cards" aria-labelledby="tab-help-cards"{c_hid}>
      <div class="tabpanel-inner">
        <section class="panel" aria-labelledby="cards-heading">
          <h2 id="cards-heading">School Idol Cards ({card_count} live masterdata rows)</h2>
          <p class="lead" style="margin-bottom:0.85rem">All cards from live <code>m_card</code> sorted by card ID (<code>content_type = 3</code>). Search by card ID, member name, title, or filter by rarity.</p>
          <div class="filter-bar">
            <label for="card-filter" class="muted" style="font-weight:600">Search cards:</label>
            <input id="card-filter" type="search" placeholder="Search by card ID, member name, or card title...">
            <label for="card-rarity-filter" class="muted" style="font-weight:600">Rarity:</label>
            <select id="card-rarity-filter">
              <option value="">All rarities</option>
              <option value="UR">UR</option>
              <option value="SR">SR</option>
              <option value="R">R</option>
            </select>
            <span id="card-count" class="filter-count">Showing {card_count} of {card_count} cards</span>
          </div>
          <div class="table-wrap" tabindex="0" role="region" aria-labelledby="cards-heading">
            <table>
              <thead>
                <tr><th>Card ID</th><th>Rarity</th><th>Member</th><th>Title</th><th>Action</th></tr>
              </thead>
              <tbody id="card-tbody">{card_rows}</tbody>
            </table>
          </div>
          <div id="card-empty" class="empty-state hidden" style="margin-top:0.75rem">No School Idol Cards match your filter.</div>
        </section>
      </div>
    </div>
  </div>"##,
        ctype_count = CONTENT_TYPE_CATALOG.len(),
        preset_count = DELIVERABLE_ITEM_PRESETS.len(),
        card_count = format_commas(sorted_cards.len() as i32),
        g_aria = g_aria,
        g_ti = g_ti,
        g_fg = g_fg,
        g_hid = g_hid,
        t_aria = t_aria,
        t_ti = t_ti,
        t_fg = t_fg,
        t_hid = t_hid,
        p_aria = p_aria,
        p_ti = p_ti,
        p_fg = p_fg,
        p_hid = p_hid,
        c_aria = c_aria,
        c_ti = c_ti,
        c_fg = c_fg,
        c_hid = c_hid,
        content_type_rows = content_type_rows,
        preset_rows = preset_rows,
        card_rows = card_rows,
    );
    let footer = format!(
        "Locale dictionary: <code>{}</code> | Workspace: <code>{}</code>",
        escape_html(&default_locale.language),
        escape_html(&state.paths.workspace_root.display().to_string()),
    );
    let html = render_auth_page(
        NavPage::Help,
        &auth.username,
        "Help &amp; Resources",
        &main_html,
        &footer,
        HELP_FILTER_SCRIPT,
    );
    html_response_no_store(StatusCode::OK, html)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{LOGIN_MAX_FAILURES, WebAuthRuntime};

    #[test]
    fn extract_session_cookie_parses_single_and_multiple_cookie_headers() {
        let mut headers = HeaderMap::new();
        assert_eq!(extract_session_cookie(&headers), None);

        headers.insert(
            header::COOKIE,
            HeaderValue::from_static("theme=dark; lang=en"),
        );
        assert_eq!(extract_session_cookie(&headers), None);

        headers.insert(
            header::COOKIE,
            HeaderValue::from_static("foo=1; idolfestive_admin_session=tok_abc_123 ; bar=2"),
        );
        assert_eq!(
            extract_session_cookie(&headers),
            Some("tok_abc_123".to_string())
        );

        let mut split_headers = HeaderMap::new();
        split_headers.append(header::COOKIE, HeaderValue::from_static("pref=1"));
        split_headers.append(
            header::COOKIE,
            HeaderValue::from_static("idolfestive_admin_session=second_hdr_token"),
        );
        assert_eq!(
            extract_session_cookie(&split_headers),
            Some("second_hdr_token".to_string())
        );

        let mut empty_val = HeaderMap::new();
        empty_val.insert(
            header::COOKIE,
            HeaderValue::from_static("idolfestive_admin_session="),
        );
        assert_eq!(extract_session_cookie(&empty_val), None);
    }

    #[test]
    fn url_encode_query_and_html_escape_handle_special_characters() {
        assert_eq!(
            url_encode_query("Honoka Kosaka UR (Battle in the Big Zoo!)"),
            "Honoka%20Kosaka%20UR%20%28Battle%20in%20the%20Big%20Zoo%21%29"
        );
        assert_eq!(url_encode_query("a=b&c=d#frag"), "a%3Db%26c%3Dd%23frag");
        assert_eq!(url_encode_query("safe_id-1.2~3"), "safe_id-1.2~3");
        assert_eq!(
            escape_html("<script>\"a&b'c</script>"),
            "&lt;script&gt;&quot;a&amp;b&#39;c&lt;/script&gt;"
        );
    }

    #[test]
    fn web_auth_runtime_invalidates_sessions_on_password_hash_change_and_enforces_lockout() {
        let auth = WebAuthRuntime::default();
        let hash_v1 = idolfestive_core::hash_password_argon2id("InitialPass!2026").unwrap();
        let hash_v2 = idolfestive_core::hash_password_argon2id("RotatedPass!2026").unwrap();

        let token = auth.create_session("admin".to_string(), hash_v1.clone());
        assert_eq!(
            auth.validate_session(&token, &hash_v1),
            Some("admin".to_string())
        );
        assert_eq!(auth.validate_session(&token, &hash_v2), None);
        assert_eq!(auth.validate_session(&token, &hash_v1), None);

        let token2 = auth.create_session("admin".to_string(), hash_v2.clone());
        assert_eq!(
            auth.validate_session(&token2, &hash_v2),
            Some("admin".to_string())
        );
        auth.revoke_session(&token2);
        assert_eq!(auth.validate_session(&token2, &hash_v2), None);

        let ip = "192.168.1.55";
        assert_eq!(auth.check_rate_limit(ip), None);
        for _ in 0..(LOGIN_MAX_FAILURES - 1) {
            assert_eq!(auth.record_failure(ip), None);
        }
        assert!(auth.record_failure(ip).is_some());
        assert!(auth.check_rate_limit(ip).is_some());
        auth.clear_failures(ip);
        assert_eq!(auth.check_rate_limit(ip), None);
    }

    #[test]
    fn cdn_mode_classification_and_resolution_cover_all_presets() {
        assert_eq!(classify_cdn_mode(""), "local");
        assert_eq!(classify_cdn_mode("idolfestive"), "local");
        assert_eq!(classify_cdn_mode("idolfestive_tls"), "local_tls");
        assert_eq!(
            classify_cdn_mode("https://cdn.example.net/static/"),
            "custom"
        );

        assert_eq!(resolve_cdn_server("local", "").unwrap(), "idolfestive");
        assert_eq!(
            resolve_cdn_server("local_tls", "").unwrap(),
            "idolfestive_tls"
        );
        assert_eq!(
            resolve_cdn_server("custom", " https://mirror.local/static/ ").unwrap(),
            "https://mirror.local/static/"
        );
        assert!(resolve_cdn_server("custom", "   ").is_err());
        assert!(resolve_cdn_server("custom", "file:///etc/passwd").is_err());
        assert!(resolve_cdn_server("custom", "javascript:alert(1)").is_err());
        assert!(resolve_cdn_server("custom", "https://user:pass@evil.example/").is_err());
    }

    #[test]
    fn webui_origin_check_allows_same_origin_and_blocks_cross_origin() {
        let mut ok_hdrs = HeaderMap::new();
        ok_hdrs.insert(header::HOST, HeaderValue::from_static("100.64.0.5:8080"));
        ok_hdrs.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://100.64.0.5:8080"),
        );
        ok_hdrs.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
        assert!(is_same_origin_request(&ok_hdrs));

        let mut bad_origin = HeaderMap::new();
        bad_origin.insert(header::HOST, HeaderValue::from_static("100.64.0.5:8080"));
        bad_origin.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://evil.example"),
        );
        assert!(!is_same_origin_request(&bad_origin));

        let mut bad_sfs = HeaderMap::new();
        bad_sfs.insert(header::HOST, HeaderValue::from_static("100.64.0.5:8080"));
        bad_sfs.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
        assert!(!is_same_origin_request(&bad_sfs));

        // Cloudflare Tunnel forwarding to local 127.0.0.1 with X-Forwarded-Host
        let mut cf_hdrs = HeaderMap::new();
        cf_hdrs.insert(header::HOST, HeaderValue::from_static("127.0.0.1:8080"));
        cf_hdrs.insert(
            "x-forwarded-host",
            HeaderValue::from_static("idolfestive.example.com"),
        );
        cf_hdrs.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://idolfestive.example.com"),
        );
        assert!(is_same_origin_request(&cf_hdrs));

        // Chrome same-origin POST with `Origin: null` (e.g. cached no-referrer page) + `Sec-Fetch-Site: same-origin`
        let mut chrome_null_same_origin = HeaderMap::new();
        chrome_null_same_origin.insert(header::HOST, HeaderValue::from_static("127.0.0.1:8080"));
        chrome_null_same_origin.insert(header::ORIGIN, HeaderValue::from_static("null"));
        chrome_null_same_origin.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
        assert!(is_same_origin_request(&chrome_null_same_origin));

        // `Origin: null` without `Sec-Fetch-Site: same-origin` (sandboxed iframe / file:// / cross-site) must remain blocked
        let mut null_no_sfs = HeaderMap::new();
        null_no_sfs.insert(header::HOST, HeaderValue::from_static("127.0.0.1:8080"));
        null_no_sfs.insert(header::ORIGIN, HeaderValue::from_static("null"));
        assert!(!is_same_origin_request(&null_no_sfs));

        let mut null_cross_site = HeaderMap::new();
        null_cross_site.insert(header::HOST, HeaderValue::from_static("127.0.0.1:8080"));
        null_cross_site.insert(header::ORIGIN, HeaderValue::from_static("null"));
        null_cross_site.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
        assert!(!is_same_origin_request(&null_cross_site));

        // Default port normalization (`:443` for https, `:80` for http)
        let mut default_port = HeaderMap::new();
        default_port.insert(header::HOST, HeaderValue::from_static("idolfestive.example.com:443"));
        default_port.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://idolfestive.example.com"),
        );
        assert!(is_same_origin_request(&default_port));
    }

    #[test]
    fn moderation_helpers_truncate_escape_and_render_nav() {
        assert_eq!(truncate_identifier("", 16), "-");
        assert_eq!(truncate_identifier("short_id", 16), "short_id");
        assert_eq!(
            truncate_identifier("0123456789abcdef012345", 12),
            "012345678..."
        );
        assert!(ban_kind_badge(BAN_KIND_FULL).contains("tag-err"));
        assert!(ban_kind_badge(BAN_KIND_WARNING).contains("tag-skip"));
        assert!(audit_action_badge("ban").contains("tag-err"));
        assert!(audit_action_badge("unban").contains("tag-ok"));
        assert!(audit_action_badge("kick_session").contains("tag-skip"));

        let nav_html = render_auth_header(NavPage::Moderation, "admin");
        assert!(nav_html.contains("id=\"nav-drawer\" popover=\"manual\" role=\"dialog\""));
        assert!(nav_html.contains("id=\"sidebar-collapse-btn\""));
        assert!(nav_html.contains("Runtime"));
        assert!(nav_html.contains("Game &amp; Accounts"));
        assert!(nav_html.contains("System"));
        assert!(nav_html.contains("/webui/sources/"));
        assert!(nav_html.contains("/webui/traffic/"));
        assert!(nav_html.contains("/webui/notices/"));
        assert!(nav_html.contains("/webui/events/"));
        assert!(nav_html.contains("/webui/apk/"));
        assert!(nav_html.contains("/webui/settings/"));
        assert!(
            nav_html.contains("/webui/moderation/\" title=\"Moderation\" aria-current=\"page\"")
        );
        assert!(SHARED_CSS.contains("@container (width < 680px)"));
        assert!(SHARED_CSS.contains("color-scheme: light dark;"));
        assert!(SHARED_CSS.contains("prefers-reduced-motion: reduce"));
        assert!(SHARED_CSS.contains("html[data-sidebar=\"collapsed\"] .app-drawer"));
        assert!(SHARED_CSS.contains(".tab-btn[aria-selected=\"true\"]::after"));
    }

    #[test]
    fn telemetry_helpers_badge_and_path_safety_work() {
        assert!(crash_source_badge("crashlytics_report").contains("tag-err"));
        assert!(crash_source_badge("smartbeat_error").contains("tag-skip"));
        assert!(crash_source_badge("custom_source").contains("tag-neutral"));
        assert!(crash_source_badge("").contains("unknown"));

        assert!(is_safe_relative_crash_path("crashes/123_report.bin"));
        assert!(!is_safe_relative_crash_path(""));
        assert!(!is_safe_relative_crash_path("../etc/passwd"));
        assert!(!is_safe_relative_crash_path("/tmp/crash.bin"));
        assert!(!is_safe_relative_crash_path("crashes/../../secret.bin"));
    }
}
