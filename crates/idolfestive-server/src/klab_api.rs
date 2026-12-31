use axum::Router;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, OriginalUri, Query, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use idolfestive_protocol::envelope::{
    parse_signed_request, sign_response_raw, verify_request_signature,
};
use idolfestive_protocol::{
    FetchBootstrapRequest, GetPackUrlRequest, GetPackUrlResponse, StartupRequest,
};
use idolfestive_subsystem::dispatch::{ALL_GAME_RPC_PATHS, dispatch_rpc};
use idolfestive_userdata::{CAUTION_SCENE_HOME, CAUTION_TYPE_RESTRICTION};
use serde::Deserialize;
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;
use tracing::{debug, warn};

use crate::billing_api::{
    HEADER_BILLING_LOCALE, HEADER_BILLING_TOKEN, HEADER_BILLING_USER_ID, derive_user_billing_token,
};
use crate::state::AppState;

#[derive(Debug, Default, Deserialize)]
pub struct KlabQuery {
    pub l: Option<String>,
    pub u: Option<i32>,
    pub id: Option<i32>,
}

pub fn router() -> Router<Arc<AppState>> {
    let mut r = Router::new();
    for &path in ALL_GAME_RPC_PATHS {
        r = r.route(path, post(handle_klab_rpc));
    }
    r
}

/// Native SIFAS HTTP 403 Caution popup response (`DotUnder.ServerEventReceiver.OnCaution`).
/// Unsigned raw UTF-8 JSON triggers `CautionPopupBuilder.OpenCautionRebootPopup` on any RPC,
/// even before masterdata loads, and forces `LLAS.Launcher.Reboot` back to the Title screen.
pub fn caution_ban_response(
    caution_type: i32,
    caution_scene: i32,
    title: &str,
    message: &str,
) -> Response {
    let body = json!({
        "caution_type": caution_type,
        "caution_scene": caution_scene,
        "title": title,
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

/// Native SIFAS HTTP 403 empty response (`HttpSubject.OnClientError` -> `session_expired`),
/// displaying "You need to restart. Returning to title screen." without wiping local account data.
pub fn session_expired_response() -> Response {
    (StatusCode::FORBIDDEN, "").into_response()
}

async fn handle_klab_rpc(
    State(state): State<Arc<AppState>>,
    ConnectInfo(remote_addr): ConnectInfo<SocketAddr>,
    OriginalUri(uri): OriginalUri,
    Query(query): Query<KlabQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let uri_str = uri.to_string();
    let path = uri.path();
    let client_ip = remote_addr.ip().to_string();
    let locale = state.locales.get(query.l.as_deref());

    if let Ok(Some(ip_ban)) = state
        .userdata
        .active_identifier_ban(Some(&client_ip), None, None)
    {
        warn!(
            ip = %client_ip,
            uri = %uri_str,
            ban_id = ip_ban.id,
            "Blocked KLab RPC from banned IP"
        );
        return caution_ban_response(
            CAUTION_TYPE_RESTRICTION,
            CAUTION_SCENE_HOME,
            &ip_ban.title,
            &ip_ban.format_caution_message(),
        );
    }

    let signed = match parse_signed_request(&body) {
        Ok(s) => s,
        Err(e) => {
            warn!(uri = %uri_str, error = %e, "Malformed KLab request envelope");
            return (StatusCode::BAD_REQUEST, format!("malformed request: {}", e)).into_response();
        }
    };

    let sign_key: Vec<u8>;
    let command_id = query.id.unwrap_or(0);

    if let Some(uid) = query.u {
        let auth_opt = match state.userdata.get_auth(uid) {
            Ok(a) => a,
            Err(e) => {
                warn!(user_id = uid, error = %e, "DB error fetching auth");
                return (StatusCode::INTERNAL_SERVER_ERROR, "auth store error").into_response();
            }
        };
        let Some(mut auth) = auth_opt else {
            warn!(user_id = uid, uri = %uri_str, "Unknown user_id in KLab request");
            return session_expired_response();
        };

        if path == "/login/login" {
            if !verify_request_signature(
                &uri_str,
                &signed.raw_payload,
                &signed.signature,
                &auth.authorization_key,
            ) {
                warn!(user_id = uid, "Invalid authorization HMAC on /login/login");
                return (StatusCode::UNAUTHORIZED, "wrong authorization key").into_response();
            }
            let _ = state.userdata.record_user_device(uid, &client_ip, "", "", "");
            if let Ok(Some(ban)) = state.userdata.active_full_ban_for_user(uid) {
                warn!(
                    user_id = uid,
                    ban_id = ban.ban_id,
                    "Blocked banned account at /login/login"
                );
                return caution_ban_response(
                    ban.caution_type,
                    ban.caution_scene,
                    &ban.title,
                    &ban.format_caution_message(),
                );
            }
            sign_key = auth.authorization_key.clone();
        } else {
            let active_ban = state.userdata.active_full_ban_for_user(uid).ok().flatten();
            let valid_current = verify_request_signature(
                &uri_str,
                &signed.raw_payload,
                &signed.signature,
                &auth.session_key,
            );
            let valid_prev_for_ban = !valid_current
                && active_ban.is_some()
                && auth.prev_session_key.as_deref().is_some_and(|prev_key| {
                    verify_request_signature(
                        &uri_str,
                        &signed.raw_payload,
                        &signed.signature,
                        prev_key,
                    )
                });

            if !valid_current && !valid_prev_for_ban {
                warn!(user_id = uid, uri = %uri_str, "Invalid or revoked session HMAC");
                return session_expired_response();
            }

            if let Some(ban) = active_ban {
                warn!(
                    user_id = uid,
                    ban_id = ban.ban_id,
                    uri = %uri_str,
                    "Kicked banned account on active session RPC"
                );
                return caution_ban_response(
                    ban.caution_type,
                    ban.caution_scene,
                    &ban.title,
                    &ban.format_caution_message(),
                );
            }

            if auth.command_id + 1 != command_id {
                warn!(
                    user_id = uid,
                    expected = auth.command_id + 1,
                    actual = command_id,
                    "Wrong command id"
                );
                return session_expired_response();
            }
            auth.command_id = command_id;
            if let Err(e) = state.userdata.save_auth(&auth) {
                warn!(user_id = uid, error = %e, "Failed saving updated command_id");
            }
            sign_key = auth.session_key.clone();
        }

        if path == "/bootstrap/fetchBootstrap" {
            let boot_req: FetchBootstrapRequest =
                serde_json::from_str(&signed.raw_payload).unwrap_or_default();
            let _ = state.userdata.record_user_device(
                uid,
                &client_ip,
                "",
                &boot_req.device_token,
                &boot_req.device_name,
            );
            if !boot_req.device_token.trim().is_empty()
                && let Ok(Some(dev_ban)) = state.userdata.active_identifier_ban(
                    None,
                    None,
                    Some(&boot_req.device_token),
                )
            {
                warn!(
                    user_id = uid,
                    ban_id = dev_ban.id,
                    "Blocked banned device_token at /bootstrap/fetchBootstrap"
                );
                return caution_ban_response(
                    CAUTION_TYPE_RESTRICTION,
                    CAUTION_SCENE_HOME,
                    &dev_ban.title,
                    &dev_ban.format_caution_message(),
                );
            }
        }

        if path == "/takeOver/checkTakeOver" || path == "/takeOver/setTakeOver" {
            let payload_val: Value =
                serde_json::from_str(&signed.raw_payload).unwrap_or_default();
            let target_uid = payload_val
                .get("take_over_id")
                .and_then(Value::as_str)
                .and_then(|s| s.trim().parse::<i32>().ok())
                .or_else(|| payload_val.get("user_id").and_then(Value::as_i64).map(|v| v as i32));
            if let Some(target_uid) = target_uid
                && target_uid > 0
                && let Ok(Some(ban)) = state.userdata.active_full_ban_for_user(target_uid)
            {
                warn!(
                    actor_uid = uid,
                    target_uid,
                    ban_id = ban.ban_id,
                    "Blocked data transfer for banned account"
                );
                return caution_ban_response(
                    ban.caution_type,
                    ban.caution_scene,
                    &ban.title,
                    &ban.format_caution_message(),
                );
            }
        }
    } else {
        if !verify_request_signature(
            &uri_str,
            &signed.raw_payload,
            &signed.signature,
            &locale.startup_key,
        ) {
            warn!(uri = %uri_str, lang = %locale.language, "Invalid startup key HMAC");
            return (StatusCode::UNAUTHORIZED, "wrong startup key").into_response();
        }
        if path == "/login/startup" {
            let startup_req: StartupRequest =
                serde_json::from_str(&signed.raw_payload).unwrap_or_default();
            if !startup_req.resemara_detection_identifier.trim().is_empty()
                && let Ok(Some(dev_ban)) = state.userdata.active_identifier_ban(
                    Some(&client_ip),
                    Some(&startup_req.resemara_detection_identifier),
                    None,
                )
            {
                warn!(
                    ip = %client_ip,
                    ban_id = dev_ban.id,
                    "Blocked account creation for banned resemara identifier"
                );
                return caution_ban_response(
                    CAUTION_TYPE_RESTRICTION,
                    CAUTION_SCENE_HOME,
                    &dev_ban.title,
                    &dev_ban.format_caution_message(),
                );
            }
        }
        if path == "/takeOver/checkTakeOver" || path == "/takeOver/setTakeOver" {
            let payload_val: Value =
                serde_json::from_str(&signed.raw_payload).unwrap_or_default();
            if let Some(target_uid) = payload_val
                .get("take_over_id")
                .and_then(Value::as_str)
                .and_then(|s| s.trim().parse::<i32>().ok())
                && target_uid > 0
                && let Ok(Some(ban)) = state.userdata.active_full_ban_for_user(target_uid)
            {
                warn!(
                    ip = %client_ip,
                    target_uid,
                    ban_id = ban.ban_id,
                    "Blocked Title-screen data transfer for banned account"
                );
                return caution_ban_response(
                    ban.caution_type,
                    ban.caution_scene,
                    &ban.title,
                    &ban.format_caution_message(),
                );
            }
        }
        sign_key = locale.startup_key.clone();
    }

    if path == "/asset/getPackUrl" {
        return handle_get_pack_url(
            &state,
            &headers,
            &uri_str,
            &locale.master_version,
            &signed.raw_payload,
            &sign_key,
        );
    }

    let is_takeover_rpc = path == "/takeOver/checkTakeOver" || path == "/takeOver/setTakeOver";
    let takeover_target_uid: Option<i32> = if is_takeover_rpc {
        let payload_val: Value = serde_json::from_str(&signed.raw_payload).unwrap_or_default();
        payload_val
            .get("take_over_id")
            .and_then(Value::as_str)
            .and_then(|s| s.trim().parse::<i32>().ok())
            .filter(|&id| id > 0)
    } else {
        None
    };

    if is_takeover_rpc {
        let ip_key = format!("ip:{}", client_ip);
        let uid_key = takeover_target_uid.map(|id| format!("uid:{}", id));
        let retry_after = state
            .web_auth
            .check_takeover_rate_limit(&ip_key)
            .or_else(|| {
                uid_key
                    .as_deref()
                    .and_then(|k| state.web_auth.check_takeover_rate_limit(k))
            });
        if let Some(secs) = retry_after {
            warn!(
                ip = %client_ip,
                target_uid = ?takeover_target_uid,
                retry_after_secs = secs,
                "Rate-limited repeated failed /takeOver/* attempts"
            );
            return caution_ban_response(
                CAUTION_TYPE_RESTRICTION,
                CAUTION_SCENE_HOME,
                "Too Many Attempts",
                &format!(
                    "Too many failed transfer code attempts. Please wait {} seconds before trying again.",
                    secs
                ),
            );
        }
    }

    state.sync_runtime_config_from_disk();
    let cfg = state.config.read().clone();
    if path.starts_with("/billing/")
        || path.starts_with("/shop/")
        || path.starts_with("/subscription/")
    {
        tracing::info!(path = %path, user_id = ?query.u, "Shop/Billing RPC");
    } else {
        debug!(uri = %uri_str, user_id = ?query.u, "Dispatching KLab RPC");
    }

    let stages_dir = state
        .paths
        .stages_dir
        .as_ref()
        .map(|r| r.canonical_path.as_path());
    match dispatch_rpc(
        path,
        &state.userdata,
        &locale,
        &cfg,
        &state.rsa,
        &state.paths.backup_dir,
        stages_dir,
        query.u,
        command_id,
        &signed.raw_payload,
    ) {
        Ok(out) => {
            if is_takeover_rpc {
                let ip_key = format!("ip:{}", client_ip);
                let uid_key = takeover_target_uid.map(|id| format!("uid:{}", id));
                let rejected = path == "/takeOver/checkTakeOver"
                    && out.body.get("is_not_take_over").and_then(Value::as_bool) == Some(true);
                if rejected {
                    state.web_auth.record_takeover_failure(&ip_key);
                    if let Some(k) = uid_key.as_deref() {
                        state.web_auth.record_takeover_failure(k);
                    }
                } else {
                    state.web_auth.clear_takeover_failures(&ip_key);
                    if let Some(k) = uid_key.as_deref() {
                        state.web_auth.clear_takeover_failures(k);
                    }
                }
            }
            if path == "/login/startup"
                && let Some(new_uid) = out.body.get("user_id").and_then(Value::as_i64)
            {
                let startup_req: StartupRequest =
                    serde_json::from_str(&signed.raw_payload).unwrap_or_default();
                let _ = state.userdata.record_user_device(
                    new_uid as i32,
                    &client_ip,
                    &startup_req.resemara_detection_identifier,
                    "",
                    "",
                );
            }

            let final_key = out.sign_key_override.as_deref().unwrap_or(&sign_key);
            let json_body = serde_json::to_string(&out.body).unwrap_or_else(|_| "{}".into());
            let wire = sign_response_raw(
                &uri_str,
                &locale.master_version,
                out.response_type,
                &json_body,
                final_key,
            );
            let mut resp = (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/json")],
                wire,
            )
                .into_response();
            if let Some(uid) = query.u
                && uid > 0
            {
                let billing_tok = derive_user_billing_token(&state.rsa, uid);
                let hdrs = resp.headers_mut();
                if let Ok(v) = HeaderValue::from_str(&uid.to_string()) {
                    hdrs.insert(HeaderName::from_static(HEADER_BILLING_USER_ID), v);
                }
                if let Ok(v) = HeaderValue::from_str(&billing_tok) {
                    hdrs.insert(HeaderName::from_static(HEADER_BILLING_TOKEN), v);
                }
                if let Ok(v) = HeaderValue::from_str(&locale.language) {
                    hdrs.insert(HeaderName::from_static(HEADER_BILLING_LOCALE), v);
                }
            }
            resp
        }
        Err(e) => {
            if is_takeover_rpc {
                let ip_key = format!("ip:{}", client_ip);
                state.web_auth.record_takeover_failure(&ip_key);
                if let Some(uid) = takeover_target_uid {
                    state
                        .web_auth
                        .record_takeover_failure(&format!("uid:{}", uid));
                }
            }
            warn!(uri = %uri_str, error = %e, "RPC dispatch failed");
            (StatusCode::INTERNAL_SERVER_ERROR, format!("rpc error: {}", e)).into_response()
        }
    }
}

fn handle_get_pack_url(
    state: &Arc<AppState>,
    headers: &HeaderMap,
    uri_str: &str,
    master_version: &str,
    raw_payload: &str,
    sign_key: &[u8],
) -> Response {
    let req: GetPackUrlRequest = match serde_json::from_str(raw_payload) {
        Ok(r) => r,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                format!("bad getPackUrl payload: {}", e),
            )
                .into_response();
        }
    };

    state.sync_runtime_config_from_disk();
    let cfg = state.config.read().clone();
    let req_host = headers
        .get("x-forwarded-host")
        .or_else(|| headers.get(header::HOST))
        .and_then(|v| v.to_str().ok())
        .unwrap_or("127.0.0.1:8080");
    let req_proto = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .unwrap_or(if cfg.cdn_server == "idolfestive_tls" {
            "https"
        } else {
            "http"
        });

    let cdn_base = if cfg.cdn_server == "idolfestive" || cfg.cdn_server == "idolfestive_tls" {
        format!("{}://{}/static", req_proto, req_host)
    } else {
        cfg.cdn_server.trim_end_matches('/').to_string()
    };

    let mut resp = GetPackUrlResponse::default();
    for pack in req.pack_names.as_slice() {
        let dd = match state.asset_index.get_download_data(pack) {
            Ok(d) => d,
            Err(e) => {
                if let Some(fallback_base) = cfg.resolved_fallback_cdn_url() {
                    let target = format!("{}/{}", fallback_base, pack);
                    warn!(
                        pack = %pack,
                        fallback_url = %target,
                        error = %e,
                        "Pack absent from local asset_index; routing client to failsafe CDN"
                    );
                    resp.url_list.push(target);
                    continue;
                }
                warn!(pack = %pack, error = %e, "Asset pack lookup failed (failsafe CDN disabled)");
                return (StatusCode::NOT_FOUND, format!("unknown pack: {}", pack)).into_response();
            }
        };
        if dd.is_entire_file || cfg.cdn_partial_file_capability == "static_file" {
            resp.url_list.push(format!("{}/{}", cdn_base, pack));
        } else {
            match cfg.cdn_partial_file_capability.as_str() {
                "mapped_file" => resp.url_list.push(format!("{}_map/{}", cdn_base, pack)),
                "has_range_api" => resp.url_list.push(format!(
                    "{}_api?file={}&start={}&size={}",
                    cdn_base, dd.file, dd.start, dd.size
                )),
                _ => resp
                    .url_list
                    .push(format!("{}://{}/static_virtual/{}", req_proto, req_host, pack)),
            }
        }
    }

    let json_body = serde_json::to_string(&resp).unwrap_or_else(|_| r#"{"url_list":[]}"#.into());
    let wire = sign_response_raw(uri_str, master_version, 0, &json_body, sign_key);
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        wire,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;

    #[tokio::test]
    async fn caution_ban_response_matches_sifas_403_wire_schema() {
        let resp = caution_ban_response(
            CAUTION_TYPE_RESTRICTION,
            CAUTION_SCENE_HOME,
            "Account Suspended",
            "Reason: Test\n\nDuration: Permanent",
        );
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        let bytes = to_bytes(resp.into_body(), 4096).await.expect("body");
        let parsed: Value = serde_json::from_slice(&bytes).expect("valid unsigned json");
        assert_eq!(parsed["caution_type"], 20);
        assert_eq!(parsed["caution_scene"], 12);
        assert_eq!(parsed["title"], "Account Suspended");
        assert_eq!(parsed["message"], "Reason: Test\n\nDuration: Permanent");

        let expired = session_expired_response();
        assert_eq!(expired.status(), StatusCode::FORBIDDEN);
        let exp_bytes = to_bytes(expired.into_body(), 64).await.expect("body");
        assert!(exp_bytes.is_empty());
    }
}
