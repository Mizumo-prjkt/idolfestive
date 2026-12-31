use axum::Router;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use idolfestive_core::{RsaKeys, constant_time_eq, format_commas, hmac_sha256_hex};
use idolfestive_subsystem::billing::{
    ExecuteExchangeError, build_inventory_json, build_offer_overlay_json,
    build_unfinalized_purchases_json, execute_private_exchange_purchase,
};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use tracing::{info, warn};

use crate::state::AppState;

pub const HEADER_BILLING_TOKEN: &str = "x-idolfestive-billing-token";
pub const HEADER_BILLING_USER_ID: &str = "x-idolfestive-user-id";
pub const HEADER_BILLING_LOCALE: &str = "x-idolfestive-locale";

/// Derives a deterministic, user-scoped authentication token from the server's RSA private key.
/// Returned exclusively on HMAC-verified KLab RPC responses so only authenticated game sessions
/// (via the in-process `idolfestive-bridge`) can access `/api/client-billing/*`.
pub fn derive_user_billing_token(rsa: &RsaKeys, user_id: i32) -> String {
    let key = rsa.derive_billing_hmac_key();
    hmac_sha256_hex(
        format!("idolfestive-client-billing-session:{}", user_id).as_bytes(),
        &key,
    )
}

fn verify_billing_auth(state: &AppState, headers: &HeaderMap) -> Result<i32, Response> {
    let uid = headers
        .get(HEADER_BILLING_USER_ID)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<i32>().ok())
        .filter(|&id| id > 0)
        .ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                axum::Json(json!({
                    "ok": false,
                    "code": "MISSING_SESSION",
                    "message": "No active game login session found for Private Exchange.",
                    "recovery": "Log into your account in-game first, then try again."
                })),
            )
                .into_response()
        })?;

    let token = headers
        .get(HEADER_BILLING_TOKEN)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    let expected = derive_user_billing_token(&state.rsa, uid);
    if !constant_time_eq(token.as_bytes(), expected.as_bytes()) {
        warn!(user_id = uid, "Rejected invalid X-IdolFestive-Billing-Token");
        return Err((
            StatusCode::FORBIDDEN,
            axum::Json(json!({
                "ok": false,
                "code": "INVALID_SESSION",
                "message": "Private Exchange session token was rejected by the server.",
                "recovery": "Return to the title screen and log in again."
            })),
        )
            .into_response());
    }
    Ok(uid)
}

fn resolve_server_origin(headers: &HeaderMap, fallback: &str) -> String {
    headers
        .get("x-forwarded-host")
        .or_else(|| headers.get(header::HOST))
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
        .to_string()
}

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/client-billing/inventory", get(handle_billing_inventory))
        .route("/api/client-billing/offer", get(handle_billing_offer))
        .route("/api/client-billing/execute", post(handle_billing_execute))
        .route("/api/client-billing/purchases", get(handle_billing_purchases))
        .route("/api/client-billing/finalize", post(handle_billing_finalize))
}

#[derive(Debug, Default, Deserialize)]
struct InventoryQuery {
    inapp: Option<String>,
    subs: Option<String>,
}

fn split_csv(raw: Option<&str>) -> Vec<String> {
    raw.unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

async fn handle_billing_inventory(
    State(state): State<Arc<AppState>>,
    Query(q): Query<InventoryQuery>,
) -> Response {
    state.sync_runtime_config_from_disk();
    let cfg = state.config.read().clone();
    let inapp = split_csv(q.inapp.as_deref());
    let subs = split_csv(q.subs.as_deref());
    let body = build_inventory_json(&cfg, &inapp, &subs);
    let count = body["Skus"].as_array().map(|a| a.len()).unwrap_or(0);
    info!(inapp_count = inapp.len(), subs_count = subs.len(), matched = count, "Private Exchange inventory queried");
    (StatusCode::OK, axum::Json(body)).into_response()
}

#[derive(Debug, Deserialize)]
struct OfferQuery {
    sku: String,
}

async fn handle_billing_offer(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<OfferQuery>,
) -> Response {
    let uid = match verify_billing_auth(&state, &headers) {
        Ok(u) => u,
        Err(resp) => return resp,
    };
    state.sync_runtime_config_from_disk();
    let cfg = state.config.read().clone();
    let origin = resolve_server_origin(&headers, &cfg.server_address);

    match build_offer_overlay_json(&state.userdata, &cfg, uid, q.sku.trim(), &origin) {
        Ok(val) => {
            info!(user_id = uid, sku = %q.sku.trim(), "Private Exchange offer opened");
            (StatusCode::OK, axum::Json(val)).into_response()
        }
        Err(e) => (
            StatusCode::NOT_FOUND,
            axum::Json(json!({
                "ok": false,
                "code": "OFFER_NOT_FOUND",
                "message": e.to_string(),
                "recovery": "Close this sheet and reopen the Shop to refresh offers."
            })),
        )
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
struct ExecuteRequest {
    sku: String,
    payment_currency: String,
    #[serde(default)]
    account_id: Option<String>,
    #[serde(default)]
    profile_id: Option<String>,
}

async fn handle_billing_execute(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::Json(req): axum::Json<ExecuteRequest>,
) -> Response {
    let uid = match verify_billing_auth(&state, &headers) {
        Ok(u) => u,
        Err(resp) => return resp,
    };
    state.sync_runtime_config_from_disk();
    let cfg = state.config.read().clone();
    let locale_code = headers
        .get(HEADER_BILLING_LOCALE)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let locale = state.locales.get(locale_code);
    let origin = resolve_server_origin(&headers, &cfg.server_address);

    match execute_private_exchange_purchase(
        &state.userdata,
        &locale,
        &cfg,
        &state.rsa,
        uid,
        req.sku.trim(),
        req.payment_currency.trim(),
        req.account_id.as_deref(),
        req.profile_id.as_deref(),
    ) {
        Ok(outcome) => {
            info!(
                user_id = uid,
                sku = %req.sku.trim(),
                currency = %req.payment_currency.trim(),
                receipt_id = %outcome.receipt_id,
                paid = %outcome.paid_label,
                "Private Exchange purchase completed"
            );
            (
                StatusCode::OK,
                axum::Json(json!({
                    "ok": true,
                    "server_origin": origin,
                    "receipt": {
                        "receipt_id": outcome.receipt_id,
                        "title": outcome.title,
                        "paid_label": outcome.paid_label,
                        "remaining_label": outcome.remaining_label,
                        "deliveries": outcome.deliveries,
                    },
                    "purchase_json": outcome.purchase_json,
                })),
            )
                .into_response()
        }
        Err(ExecuteExchangeError::InsufficientBalance {
            currency_label,
            shortfall,
            balance,
            required,
        }) => (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({
                "ok": false,
                "code": "INSUFFICIENT_BALANCE",
                "message": format!(
                    "Not enough {}. You have {} and need {} (short by {}).",
                    currency_label,
                    format_commas(balance),
                    format_commas(required),
                    format_commas(shortfall)
                ),
                "recovery": "Switch to another currency above or earn more in-game."
            })),
        )
            .into_response(),
        Err(ExecuteExchangeError::NotFound(msg)) => (
            StatusCode::NOT_FOUND,
            axum::Json(json!({
                "ok": false,
                "code": "NOT_FOUND",
                "message": msg,
                "recovery": "Close this sheet and reopen the Shop."
            })),
        )
            .into_response(),
        Err(ExecuteExchangeError::Internal(msg)) => {
            warn!(user_id = uid, error = %msg, "Private Exchange execution failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                axum::Json(json!({
                    "ok": false,
                    "code": "SERVER_ERROR",
                    "message": "The server could not finalize this exchange. Nothing was deducted.",
                    "recovery": "Check that idolfestive is healthy and tap Retry."
                })),
            )
                .into_response()
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct PurchasesQuery {
    sku_type: Option<String>,
}

async fn handle_billing_purchases(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<PurchasesQuery>,
) -> Response {
    let uid = match verify_billing_auth(&state, &headers) {
        Ok(u) => u,
        Err(resp) => return resp,
    };
    state.sync_runtime_config_from_disk();
    let cfg = state.config.read().clone();
    match build_unfinalized_purchases_json(&state.userdata, &cfg, uid, q.sku_type.as_deref()) {
        Ok(val) => (StatusCode::OK, axum::Json(val)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(json!({
                "ok": false,
                "error": e.to_string(),
            })),
        )
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
struct FinalizeRequest {
    purchase_token: String,
    #[serde(default)]
    acknowledge: bool,
    #[serde(default)]
    consume: bool,
}

async fn handle_billing_finalize(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::Json(req): axum::Json<FinalizeRequest>,
) -> Response {
    let uid = match verify_billing_auth(&state, &headers) {
        Ok(u) => u,
        Err(resp) => return resp,
    };
    match state.userdata.mark_billing_receipt_finalized(
        uid,
        req.purchase_token.trim(),
        req.acknowledge,
        req.consume,
    ) {
        Ok(updated) => (
            StatusCode::OK,
            axum::Json(json!({
                "ok": true,
                "updated": updated,
            })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(json!({
                "ok": false,
                "error": e.to_string(),
            })),
        )
            .into_response(),
    }
}
