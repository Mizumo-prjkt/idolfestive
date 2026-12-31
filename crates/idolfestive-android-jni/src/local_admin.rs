use crate::runtime;
use anyhow::{Context, Result, bail};
use chrono::Utc;
use idolfestive_clientdb::LocalCdnStore;
use idolfestive_core::{
    AuthorizedClient, ControlRequest, ControlResponse, ControlScope, DEFAULT_CDN_URL,
    DataSourceMode, MemorySnapshot, RegionInitMode, ResolvedPaths, RsaKeys, RuntimeConfig,
    RuntimeEnvironment, SubscriptionMode, read_log_tail, server_log_path,
};
use idolfestive_gamedata::{
    CustomDailyTheaterInput, CustomDailyTheaterStore, DAILY_THEATER_SPEAKERS,
    DailyTheaterDisplayMode, LocaleRegistry, ServerData,
};
use idolfestive_protocol::Content;
use idolfestive_server::control_listener::{
    AccountProfilePatch, CONTROL_RPC_PROTOCOL_VERSION, account_detail_json,
    apply_account_profile_update, build_catalog_summary_json, dispatch_control_request,
    receipt_json,
};
use idolfestive_userdata::{
    ActiveEventConfig, CAUTION_SCENE_HOME, CAUTION_TYPE_RESTRICTION, CAUTION_TYPE_WARNING,
    CustomGachaBannerConfig, DEFAULT_CRASH_PREVIEW_MAX_BYTES, InGameNoticeInput, UserDataStore,
    create_workspace_backup, delete_workspace_backup, generate_transfer_code,
    inspect_crash_payload, list_workspace_backups, parse_duration_spec,
    resolve_safe_crash_payload_path, restore_workspace_backup, validate_transfer_password,
    verify_workspace_backup,
};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

static OFFLINE_LOCALES: parking_lot::Mutex<
    Option<(PathBuf, RegionInitMode, Arc<LocaleRegistry>)>,
> = parking_lot::Mutex::new(None);

/// Drops the cached offline `LocaleRegistry` before starting the embedded Standalone Server
/// so Android does not hold two copies of masterdata/serverdata in RAM.
pub fn clear_offline_locales_cache() {
    *OFFLINE_LOCALES.lock() = None;
}

fn try_load_offline_locales(
    workspace_root: &Path,
    cfg: &RuntimeConfig,
) -> Option<Arc<LocaleRegistry>> {
    let region_mode = cfg.region_init_mode;
    {
        let guard = OFFLINE_LOCALES.lock();
        if let Some((cached_ws, cached_region, cached_reg)) = guard.as_ref()
            && cached_ws == workspace_root
            && *cached_region == region_mode
        {
            return Some(cached_reg.clone());
        }
    }
    let paths = ResolvedPaths::resolve(workspace_root, None, DataSourceMode::RealStatic).ok()?;
    let reg = LocaleRegistry::load_for(&paths, &HashMap::new(), false, region_mode).ok()?;
    let arc = Arc::new(reg);
    *OFFLINE_LOCALES.lock() = Some((workspace_root.to_path_buf(), region_mode, arc.clone()));
    Some(arc)
}

fn synthetic_local_admin_client() -> AuthorizedClient {
    AuthorizedClient {
        id: "android-local".to_string(),
        name: "Android Standalone".to_string(),
        public_key: String::new(),
        fingerprint: "LOCAL".to_string(),
        psk_b64: String::new(),
        scope: ControlScope::Admin,
        created_at: String::new(),
        last_seen_at: None,
        revoked: false,
    }
}

/// Executes any typed `ControlRequest` JSON directly against the local Android Standalone workspace.
/// When the embedded server is running, dispatches directly into live `AppState` (instant config
/// updates, HTTP traffic, live event catalog, and account creation). When stopped, operates safely
/// against `/data/data/.../files/` (`config.json`, `userdata.db`, `backup/`, `publickey.pem`, logs).
pub fn local_control_call(workspace_root: &Path, request_json: &str) -> Result<ControlResponse> {
    if workspace_root.as_os_str().is_empty() {
        bail!("workspace_root is required");
    }
    let req: ControlRequest =
        serde_json::from_str(request_json).context("invalid ControlRequest JSON")?;
    let local_client = synthetic_local_admin_client();

    if let Some(live_state) = runtime::live_app_state() {
        return Ok(dispatch_control_request(&live_state, &local_client, req));
    }

    Ok(dispatch_offline_request(workspace_root, req))
}

fn dispatch_offline_request(workspace_root: &Path, req: ControlRequest) -> ControlResponse {
    // A section refresh can issue several requests while the first call creates config.json.
    static OFFLINE_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
    let _guard = OFFLINE_LOCK.lock();
    let method = req.method_name();
    let cfg_path = workspace_root.join("config.json");
    let db_root = match RuntimeConfig::load_or_create(&cfg_path) {
        Ok(cfg) => workspace_root.join(cfg.paths.db_dir.trim()),
        Err(err) => return ControlResponse::err(method, err.to_string()),
    };
    let db_path = db_root.join("userdata.db");
    let backup_dir = db_root.join("backup");

    match req {
        ControlRequest::Ping => ControlResponse::ok(
            method,
            serde_json::json!({
                "service": "idolfestive",
                "version": env!("CARGO_PKG_VERSION"),
                "rpc_version": CONTROL_RPC_PROTOCOL_VERSION,
                "runtime": RuntimeEnvironment::detect().api_name(),
                "uptime_secs": 0,
                "client_id": "android-local",
                "client_name": "Android Standalone",
                "scope": "admin",
                "server_running": false,
            }),
        ),
        ControlRequest::GetStatus => {
            let cfg = RuntimeConfig::load_or_create(&cfg_path).unwrap_or_default();
            let user_count = UserDataStore::open(&db_path)
                .ok()
                .and_then(|s| s.user_count().ok())
                .unwrap_or(0);
            let mem_rss_mib = MemorySnapshot::current().map(|m| m.rss_mib());
            let rsa_xml_sha1 = RsaKeys::load(
                &workspace_root.join("privatekey.pem"),
                &workspace_root.join("publickey.pem"),
            )
            .ok()
            .map(|r| r.public_key_xml_sha1())
            .unwrap_or_default();
            ControlResponse::ok(
                method,
                serde_json::json!({
                    "service": "idolfestive",
                    "version": env!("CARGO_PKG_VERSION"),
                    "rpc_version": CONTROL_RPC_PROTOCOL_VERSION,
                    "runtime": RuntimeEnvironment::detect().api_name(),
                    "run_mode": "standalone-stopped",
                    "effective_data_mode": "real",
                    "region_mode": cfg.region_init_mode.to_string(),
                    "bind_address": cfg.server_address,
                    "control_rpc_address": cfg.control_rpc_address,
                    "web_admin_enabled": false,
                    "uptime_secs": 0,
                    "memory_rss_mib": mem_rss_mib,
                    "user_count": user_count,
                    "authorized_clients": 0,
                    "rsa_xml_sha1": rsa_xml_sha1,
                    "server_running": false,
                }),
            )
        }
        ControlRequest::GetOfflineReadiness => {
            let cfg = RuntimeConfig::load_or_create(&cfg_path).unwrap_or_default();
            match ResolvedPaths::resolve(workspace_root, None, DataSourceMode::RealStatic) {
                Ok(paths) => {
                    let local_cdn = LocalCdnStore::discover(&paths, Some(&cfg.local_cdn_path));
                    let report = local_cdn.evaluate_offline_readiness(&paths, &cfg, None, false);
                    ControlResponse::ok(
                        method,
                        serde_json::to_value(report).unwrap_or_else(|_| serde_json::json!({})),
                    )
                }
                Err(err) => ControlResponse::ok(
                    method,
                    serde_json::json!({
                        "fully_independent": false,
                        "indexed_assets": 0,
                        "blocking_reasons": [format!("Workspace incomplete: {}", err)],
                    }),
                ),
            }
        }
        ControlRequest::GetPublicKey => {
            let pub_path = workspace_root.join("publickey.pem");
            let priv_path = workspace_root.join("privatekey.pem");
            match fs::read_to_string(&pub_path) {
                Ok(pem) => {
                    let sha1 = RsaKeys::load(&priv_path, &pub_path)
                        .ok()
                        .map(|r| r.public_key_xml_sha1())
                        .unwrap_or_default();
                    ControlResponse::ok(
                        method,
                        serde_json::json!({
                            "sha1": sha1,
                            "pem": pem,
                        }),
                    )
                }
                Err(err) => ControlResponse::err(
                    method,
                    format!("failed reading local publickey.pem: {}", err),
                ),
            }
        }
        ControlRequest::GetLogs { limit } => {
            let max_lines = limit.unwrap_or(80).clamp(1, 500);
            let log_file = server_log_path(workspace_root);
            let lines = read_log_tail(&log_file, max_lines);
            ControlResponse::ok(
                method,
                serde_json::json!({
                    "count": lines.len(),
                    "lines": lines,
                }),
            )
        }
        ControlRequest::GetHttpTraffic { .. } => ControlResponse::ok(
            method,
            serde_json::json!({
                "total_recorded": 0,
                "records": [],
                "note": "Start Standalone Server to inspect live HTTP traffic.",
            }),
        ),
        ControlRequest::ClearHttpTraffic => {
            ControlResponse::ok(method, serde_json::json!({ "cleared": true }))
        }
        ControlRequest::ListAccounts => {
            match UserDataStore::open(&db_path).and_then(|store| store.list_users(200)) {
                Ok(users) => {
                    let rows: Vec<serde_json::Value> = users
                        .into_iter()
                        .map(|u| {
                            serde_json::json!({
                                "user_id": u.user_id,
                                "name": u.name,
                                "rank": u.rank,
                                "free_sns_coin": u.free_sns_coin,
                                "game_money": u.game_money,
                                "last_login_at": u.last_login_at,
                                "is_banned": u.is_banned,
                                "ban_expires_at": u.ban_expires_at,
                            })
                        })
                        .collect();
                    ControlResponse::ok(
                        method,
                        serde_json::json!({
                            "count": rows.len(),
                            "accounts": rows,
                        }),
                    )
                }
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::CreateAccount { transfer_password } => {
            let cfg = RuntimeConfig::load_or_create(&cfg_path).unwrap_or_default();
            let Some(locales) = try_load_offline_locales(workspace_root, &cfg) else {
                return ControlResponse::err(
                    method,
                    "Workspace masterdata is not imported yet. Import masterdata and server init JSONs in Settings or start the Standalone Server first.",
                );
            };
            let pw = match transfer_password
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(raw) => match validate_transfer_password(raw) {
                    Ok(v) => v,
                    Err(err) => return ControlResponse::err(method, err.to_string()),
                },
                None => generate_transfer_code(),
            };
            let locale = locales.get(None);
            match UserDataStore::open(&db_path)
                .and_then(|s| s.create_new_account(&locale, &cfg, None, &pw))
            {
                Ok((uid, _)) => ControlResponse::ok(
                    method,
                    serde_json::json!({
                        "user_id": uid,
                        "transfer_password": pw,
                    }),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::SetTransferCode {
            user_id,
            transfer_password,
        } => {
            let code = match transfer_password
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(raw) => match validate_transfer_password(raw) {
                    Ok(v) => v,
                    Err(err) => return ControlResponse::err(method, err.to_string()),
                },
                None => generate_transfer_code(),
            };
            match UserDataStore::open(&db_path).and_then(|s| s.set_password(user_id as i32, &code))
            {
                Ok(()) => ControlResponse::ok(
                    method,
                    serde_json::json!({
                        "user_id": user_id,
                        "transfer_password": code,
                    }),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::SetAccountBan {
            user_id,
            banned,
            reason,
        } => {
            let uid = user_id as i32;
            let actor = "android-standalone";
            let res = UserDataStore::open(&db_path).and_then(|store| {
                if banned {
                    let why = reason
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("Suspended from Android Standalone console");
                    store
                        .ban_account(uid, "full", 0, 0, "Account Suspended", why, None, actor)
                        .map(|_| serde_json::json!({ "user_id": uid, "banned": true }))
                } else {
                    let why = reason
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("Unbanned from Android Standalone console");
                    store
                        .unban_account(uid, actor, why)
                        .map(|revoked| serde_json::json!({ "user_id": uid, "banned": false, "revoked": revoked }))
                }
            });
            match res {
                Ok(data) => ControlResponse::ok(method, data),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::KickAccountSession { user_id, reason } => {
            let why = reason
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("Session kicked from Android Standalone console");
            match UserDataStore::open(&db_path)
                .and_then(|s| s.kick_account_session(user_id as i32, "android-standalone", why))
            {
                Ok(_) => ControlResponse::ok(
                    method,
                    serde_json::json!({ "user_id": user_id, "kicked": true }),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::AddPresent {
            user_id,
            content_type,
            content_id,
            amount,
            title,
        } => {
            let content = Content {
                content_type,
                content_id,
                content_amount: amount.max(1),
            };
            let msg = title
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("Gift from Administrator");
            match UserDataStore::open(&db_path)
                .and_then(|s| s.add_present(user_id as i32, content, msg, 30))
            {
                Ok(present_id) => ControlResponse::ok(
                    method,
                    serde_json::json!({
                        "present_id": present_id,
                        "user_id": user_id,
                        "content_type": content_type,
                        "content_id": content_id,
                        "amount": amount.max(1),
                    }),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::ListNotices => {
            match UserDataStore::open(&db_path).and_then(|s| s.list_in_game_notices()) {
                Ok(notices) => ControlResponse::ok(
                    method,
                    serde_json::json!({
                        "count": notices.len(),
                        "notices": notices,
                    }),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::CreateNotice {
            category,
            title,
            detail_text,
            is_pinned,
        } => {
            let input = InGameNoticeInput {
                category: category.clamp(1, 4),
                show_in_new: true,
                is_new: true,
                is_pinned,
                title,
                detail_text,
                published_at: None,
            };
            match UserDataStore::open(&db_path).and_then(|s| s.create_in_game_notice(&input)) {
                Ok(rec) => ControlResponse::ok(
                    method,
                    serde_json::to_value(rec).unwrap_or_else(|_| serde_json::json!({})),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::ToggleNotice { notice_id, enabled } => {
            let nid = notice_id as i32;
            let res = UserDataStore::open(&db_path).and_then(|store| {
                let Some(existing) = store.get_in_game_notice(nid)? else {
                    bail!("notice #{} not found", nid);
                };
                let input = InGameNoticeInput {
                    category: existing.category,
                    show_in_new: enabled,
                    is_new: existing.is_new,
                    is_pinned: existing.is_pinned,
                    title: existing.title,
                    detail_text: existing.detail_text,
                    published_at: Some(existing.published_at),
                };
                store.update_in_game_notice(nid, &input)
            });
            match res {
                Ok(updated) => ControlResponse::ok(
                    method,
                    serde_json::json!({
                        "notice_id": updated.notice_id,
                        "show_in_new": updated.show_in_new,
                    }),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::DeleteNotice { notice_id } => match UserDataStore::open(&db_path)
            .and_then(|s| s.delete_in_game_notice(notice_id as i32))
        {
            Ok(deleted) => ControlResponse::ok(
                method,
                serde_json::json!({ "notice_id": notice_id, "deleted": deleted }),
            ),
            Err(err) => ControlResponse::err(method, err.to_string()),
        },
        ControlRequest::ListEvents => match UserDataStore::open(&db_path) {
            Ok(store) => {
                let active = store.get_active_event().ok().flatten();
                let banners = store.list_custom_gacha_banners().unwrap_or_default();
                let cfg = RuntimeConfig::load_or_create(&cfg_path).unwrap_or_default();
                let catalog = if let Some(locales) = try_load_offline_locales(workspace_root, &cfg)
                {
                    let locale = locales.get(Some("en"));
                    locale.serverdata.events.ordered_summaries(
                        &locale.language,
                        &locale.dictionary,
                        &locale.masterdata,
                    )
                } else {
                    Vec::new()
                };
                let catalog_count = catalog.len();
                ControlResponse::ok(
                    method,
                    serde_json::json!({
                        "active_event": active,
                        "phase": active.as_ref().map(|e| e.phase_at(Utc::now().timestamp()).label()),
                        "durations": idolfestive_userdata::events::EVENT_DURATIONS,
                        "banner_presets": idolfestive_userdata::custom_gacha_presets(),
                        "custom_banners": banners,
                        "catalog": catalog,
                        "catalog_count": catalog_count,
                    }),
                )
            }
            Err(err) => ControlResponse::err(method, err.to_string()),
        },
        ControlRequest::StartEvent {
            event_id,
            duration_days,
            duration_preset,
        } => {
            let cfg = RuntimeConfig::load_or_create(&cfg_path).unwrap_or_default();
            let Some(locales) = try_load_offline_locales(workspace_root, &cfg) else {
                return ControlResponse::err(
                    method,
                    "Workspace masterdata is not imported yet. Import masterdata and server init JSONs in Settings or start the Standalone Server first.",
                );
            };
            let locale = locales.get(Some("en"));
            let Some(event_type) = locale.serverdata.events.event_type_of(event_id) else {
                return ControlResponse::err(
                    method,
                    format!("event #{} not found in loaded event catalog", event_id),
                );
            };
            let days = duration_days.unwrap_or(7).clamp(1, 30);
            let (live_secs, result_secs) = if let Some(key) = duration_preset {
                let Some(preset) = idolfestive_userdata::events::EVENT_DURATIONS
                    .iter()
                    .find(|p| p.key == key)
                else {
                    return ControlResponse::err(method, "Unknown event duration preset");
                };
                (preset.live_secs, preset.result_secs)
            } else {
                (days * 86_400, 2 * 86_400)
            };
            let ev_cfg = ActiveEventConfig::start_now(event_id, event_type, live_secs, result_secs);
            let name =
                locale
                    .serverdata
                    .events
                    .event_name(event_id, &locale.language, &locale.dictionary);
            match UserDataStore::open(&db_path).and_then(|s| s.set_active_event(&ev_cfg)) {
                Ok(()) => ControlResponse::ok(
                    method,
                    serde_json::json!({
                        "event_id": event_id,
                        "name": name,
                        "duration_days": live_secs as f64 / 86_400.0,
                        "active_event": ev_cfg,
                    }),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::StopEvent => {
            match UserDataStore::open(&db_path).and_then(|s| s.clear_active_event()) {
                Ok(()) => ControlResponse::ok(method, serde_json::json!({ "stopped": true })),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::ToggleGachaBanner {
            gacha_master_id,
            enabled,
        } => match UserDataStore::open(&db_path)
            .and_then(|s| s.toggle_custom_gacha_banner(gacha_master_id, enabled))
        {
            Ok(changed) => ControlResponse::ok(
                method,
                serde_json::json!({
                    "gacha_master_id": gacha_master_id,
                    "enabled": enabled,
                    "changed": changed,
                }),
            ),
            Err(err) => ControlResponse::err(method, err.to_string()),
        },
        ControlRequest::ListBackups => {
            let _ = fs::create_dir_all(&backup_dir);
            match list_workspace_backups(&backup_dir) {
                Ok(backups) => ControlResponse::ok(
                    method,
                    serde_json::json!({
                        "count": backups.len(),
                        "backups": backups,
                    }),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::CreateBackup { label } => {
            let cfg = RuntimeConfig::load_or_create(&cfg_path).unwrap_or_default();
            match ResolvedPaths::resolve(workspace_root, None, DataSourceMode::RealStatic).and_then(
                |paths| create_workspace_backup(&paths, label.as_deref(), cfg.region_init_mode),
            ) {
                Ok(manifest) => ControlResponse::ok(
                    method,
                    serde_json::to_value(manifest).unwrap_or_else(|_| serde_json::json!({})),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::ListCrashReports { limit } => {
            let max = limit.unwrap_or(50).clamp(1, 200) as i64;
            match UserDataStore::open(&db_path).and_then(|s| s.list_crash_reports(max)) {
                Ok(reports) => ControlResponse::ok(
                    method,
                    serde_json::json!({
                        "count": reports.len(),
                        "reports": reports,
                    }),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::PurgeCrashReports => {
            match UserDataStore::open(&db_path).and_then(|s| s.purge_all_crash_reports()) {
                Ok((count, _files)) => {
                    ControlResponse::ok(method, serde_json::json!({ "purged": count }))
                }
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::GetServerConfig => {
            let cfg = RuntimeConfig::load_or_create(&cfg_path).unwrap_or_default();
            ControlResponse::ok(
                method,
                serde_json::json!({
                    "server_address": cfg.server_address,
                    "control_rpc_address": cfg.control_rpc_address,
                    "web_admin_enabled": false,
                    "cdn_server": cfg.cdn_server,
                    "cdn_partial_file_capability": cfg.cdn_partial_file_capability,
                    "local_cdn_path": cfg.local_cdn_path,
                    "cdn_fallback_enabled": cfg.cdn_fallback_enabled,
                    "cdn_fallback_url": cfg.cdn_fallback_url,
                    "default_cdn_url": DEFAULT_CDN_URL,
                    "timezone": cfg.timezone,
                    "maintenance_url": cfg.maintenance_url,
                    "tap_bond_gain": cfg.tap_bond_gain,
                    "mission_multiplier": cfg.mission_multiplier,
                    "tutorial": cfg.tutorial,
                    "subscription_mode": cfg.subscription_mode.as_str(),
                    "subscription_gold_price": cfg.subscription_gold_price,
                    "subscription_coin_price": cfg.subscription_coin_price,
                    "telemetry_mode": cfg.telemetry_mode,
                    "crash_retention_days": cfg.crash_retention_days,
                    "resource_config_type": cfg.resource_config_type,
                    "auto_judge_type": cfg.auto_judge_type,
                    "server_notice_enabled": cfg.server_notice_enabled,
                    "server_notice_version": cfg.server_notice_version,
                    "server_notice_title": cfg.server_notice_title,
                    "server_notice_message": cfg.server_notice_message,
                }),
            )
        }
        ControlRequest::UpdateServerConfig {
            cdn_server,
            cdn_partial_file_capability,
            local_cdn_path,
            cdn_fallback_enabled,
            cdn_fallback_url,
            tap_bond_gain,
            mission_multiplier,
            tutorial,
            subscription_mode,
            telemetry_mode,
            server_notice_enabled,
            server_notice_version,
            server_notice_title,
            server_notice_message,
            timezone,
            maintenance_url,
            subscription_gold_price,
            subscription_coin_price,
            crash_retention_days,
            resource_config_type,
            auto_judge_type,
        } => {
            let mut cfg = RuntimeConfig::load_or_create(&cfg_path).unwrap_or_default();
            cfg.web_admin_enabled = false;
            if let Some(v) = cdn_server {
                let cleaned = v.trim();
                if !cleaned.is_empty() {
                    cfg.cdn_server = cleaned.to_string();
                }
            }
            if let Some(v) = cdn_partial_file_capability {
                let cleaned = v.trim().to_ascii_lowercase();
                if matches!(
                    cleaned.as_str(),
                    "nothing" | "mapped_file" | "range_request"
                ) {
                    cfg.cdn_partial_file_capability = cleaned;
                }
            }
            if let Some(v) = local_cdn_path {
                cfg.local_cdn_path = v.trim().to_string();
            }
            if let Some(v) = cdn_fallback_enabled {
                cfg.cdn_fallback_enabled = v;
            }
            if let Some(v) = cdn_fallback_url {
                let cleaned = v.trim();
                if !cleaned.is_empty() {
                    cfg.cdn_fallback_url = cleaned.to_string();
                }
            }
            if let Some(v) = tap_bond_gain {
                cfg.tap_bond_gain = v.clamp(1, 100_000);
            }
            if let Some(v) = mission_multiplier {
                cfg.mission_multiplier = v.clamp(1, 100);
            }
            if let Some(v) = tutorial {
                cfg.tutorial = v;
            }
            if let Some(mode) = subscription_mode {
                cfg.subscription_mode = SubscriptionMode::parse_lossy(&mode);
            }
            if let Some(tm) = telemetry_mode {
                cfg.telemetry_mode = if tm.eq_ignore_ascii_case("collect") {
                    "collect".to_string()
                } else {
                    "sink".to_string()
                };
            }
            if let Some(en) = server_notice_enabled {
                cfg.server_notice_enabled = en;
            }
            if let Some(version) = server_notice_version {
                cfg.server_notice_version = version.max(1);
            }
            if let Some(t) = server_notice_title {
                cfg.server_notice_title = t.trim().to_string();
            }
            if let Some(m) = server_notice_message {
                cfg.server_notice_message = m.trim().to_string();
            }
            if let Some(tz) = timezone {
                let cleaned = tz.trim();
                if cleaned.parse::<chrono_tz::Tz>().is_err() {
                    return ControlResponse::err(method, format!("invalid timezone '{}'", cleaned));
                }
                cfg.timezone = cleaned.to_string();
            }
            if let Some(v) = maintenance_url {
                cfg.maintenance_url = v.trim().to_string();
            }
            if let Some(v) = subscription_gold_price {
                cfg.subscription_gold_price = v.clamp(1, 1_000_000_000);
            }
            if let Some(v) = subscription_coin_price {
                cfg.subscription_coin_price = v.clamp(1, 1_000_000_000);
            }
            if let Some(v) = crash_retention_days {
                cfg.crash_retention_days = v.clamp(1, 365);
            }
            if let Some(v) = resource_config_type {
                let cleaned = v.trim().to_ascii_lowercase();
                if matches!(cleaned.as_str(), "comfortable" | "free" | "original") {
                    cfg.resource_config_type = cleaned;
                }
            }
            if let Some(v) = auto_judge_type
                && matches!(v, 1 | 10 | 12 | 14 | 20 | 30)
            {
                cfg.auto_judge_type = v;
            }
            match cfg.save(&cfg_path) {
                Ok(()) => ControlResponse::ok(
                    method,
                    serde_json::json!({
                        "saved": true,
                        "cdn_server": cfg.cdn_server,
                        "cdn_partial_file_capability": cfg.cdn_partial_file_capability,
                        "cdn_fallback_enabled": cfg.cdn_fallback_enabled,
                        "cdn_fallback_url": cfg.cdn_fallback_url,
                        "timezone": cfg.timezone,
                        "maintenance_url": cfg.maintenance_url,
                        "tap_bond_gain": cfg.tap_bond_gain,
                        "mission_multiplier": cfg.mission_multiplier,
                        "tutorial": cfg.tutorial,
                        "subscription_mode": cfg.subscription_mode.as_str(),
                        "subscription_gold_price": cfg.subscription_gold_price,
                        "subscription_coin_price": cfg.subscription_coin_price,
                        "telemetry_mode": cfg.telemetry_mode,
                        "crash_retention_days": cfg.crash_retention_days,
                        "resource_config_type": cfg.resource_config_type,
                        "auto_judge_type": cfg.auto_judge_type,
                        "server_notice_enabled": cfg.server_notice_enabled,
                        "server_notice_version": cfg.server_notice_version,
                    }),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::GetAccountDetail { user_id } => {
            match UserDataStore::open(&db_path)
                .and_then(|store| account_detail_json(&store, user_id as i32))
            {
                Ok(data) => ControlResponse::ok(method, data),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::UpdateAccountProfile {
            user_id,
            name,
            nickname,
            message,
            rank,
            free_sns_coin,
            game_money,
            card_exp,
            subscription_coin,
            live_point_broken,
            activity_point_count,
            tutorial_phase,
        } => {
            let patch = AccountProfilePatch {
                name,
                nickname,
                message,
                rank,
                free_sns_coin,
                game_money,
                card_exp,
                subscription_coin,
                live_point_broken,
                activity_point_count,
                tutorial_phase,
            };
            match UserDataStore::open(&db_path).and_then(|store| {
                apply_account_profile_update(&store, user_id as i32, &patch, None)
            }) {
                Ok(data) => ControlResponse::ok(method, data),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::RefillAccountStamina { user_id } => {
            let uid = user_id as i32;
            let res = (|| -> Result<serde_json::Value> {
                let store = UserDataStore::open(&db_path)?;
                let Some((mut model, panels)) = store.load_user_model(uid)? else {
                    bail!("account #{} not found", uid);
                };
                let now = Utc::now().timestamp();
                model.user_status.live_point_full_at = now;
                model.user_status.activity_point_count =
                    model.user_status.activity_point_count.max(3);
                store.save_user_model(uid, &model, &panels)?;
                Ok(serde_json::json!({
                    "user_id": uid,
                    "refilled": true,
                    "live_point_full_at": model.user_status.live_point_full_at,
                    "activity_point_count": model.user_status.activity_point_count,
                }))
            })();
            match res {
                Ok(data) => ControlResponse::ok(method, data),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::RemovePresents {
            user_id,
            present_ids,
        } => match UserDataStore::open(&db_path)
            .and_then(|store| store.remove_presents(user_id as i32, &present_ids))
        {
            Ok(removed) => ControlResponse::ok(
                method,
                serde_json::json!({
                    "user_id": user_id,
                    "removed": removed,
                    "removed_count": removed.len(),
                }),
            ),
            Err(err) => ControlResponse::err(method, err.to_string()),
        },
        ControlRequest::ListBillingReceipts {
            user_id,
            query,
            limit,
        } => {
            let max = limit.unwrap_or(100).clamp(1, 500) as i64;
            let needle = query
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_ascii_lowercase());
            let res = UserDataStore::open(&db_path).and_then(|store| match user_id {
                Some(uid) => store
                    .list_user_billing_receipts(uid as i32, max)
                    .map(|rows| {
                        rows.into_iter()
                            .filter(|r| {
                                let Some(n) = needle.as_deref() else {
                                    return true;
                                };
                                r.order_id.to_ascii_lowercase().contains(n)
                                    || r.sku.to_ascii_lowercase().contains(n)
                                    || r.title.to_ascii_lowercase().contains(n)
                                    || r.item_type.to_ascii_lowercase().contains(n)
                                    || r.user_id.to_string().contains(n)
                            })
                            .collect::<Vec<_>>()
                    }),
                None => store.list_recent_billing_receipts(query.as_deref(), max),
            });
            match res {
                Ok(rows) => {
                    let receipts: Vec<serde_json::Value> = rows.iter().map(receipt_json).collect();
                    ControlResponse::ok(
                        method,
                        serde_json::json!({
                            "count": receipts.len(),
                            "receipts": receipts,
                        }),
                    )
                }
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::SetAccountSubscription {
            user_id,
            months,
            auto_renew,
        } => {
            let uid = user_id as i32;
            let cfg = RuntimeConfig::load_or_create(&cfg_path).unwrap_or_default();
            let is_auto =
                auto_renew.unwrap_or_else(|| cfg.subscription_mode == SubscriptionMode::FreeAuto);
            let res = UserDataStore::open(&db_path).and_then(|store| {
                if months <= 0 {
                    store.revoke_user_subscription(uid).map(|summary| {
                        serde_json::json!({
                            "user_id": uid,
                            "revoked": true,
                            "subscription": summary,
                        })
                    })
                } else {
                    store
                        .set_user_subscription_months(uid, months, is_auto)
                        .map(|summary| {
                            serde_json::json!({
                                "user_id": uid,
                                "revoked": false,
                                "subscription": summary,
                            })
                        })
                }
            });
            match res {
                Ok(data) => ControlResponse::ok(method, data),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::ExtendAccountSubscription {
            user_id,
            months,
            deliver_veteran_bonuses,
        } => {
            let cfg = RuntimeConfig::load_or_create(&cfg_path).unwrap_or_default();
            let Some(locales) = try_load_offline_locales(workspace_root, &cfg) else {
                return ControlResponse::err(
                    method,
                    "Workspace masterdata is not imported yet. Import masterdata or start the Standalone Server first.",
                );
            };
            let uid = user_id as i32;
            let locale = locales.get(None);
            let is_auto = cfg.subscription_mode == SubscriptionMode::FreeAuto;
            match UserDataStore::open(&db_path).and_then(|s| {
                s.grant_or_extend_subscription(
                    &locale,
                    uid,
                    months.max(1),
                    is_auto,
                    deliver_veteran_bonuses.unwrap_or(true),
                )
            }) {
                Ok(summary) => ControlResponse::ok(
                    method,
                    serde_json::json!({
                        "user_id": uid,
                        "months": months.max(1),
                        "subscription": summary,
                    }),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::CreateAccountBan {
            user_id,
            ban_kind,
            title,
            reason,
            duration,
            caution_type,
            caution_scene,
        } => {
            let duration_secs =
                match parse_duration_spec(duration.as_deref().unwrap_or("permanent")) {
                    Ok(v) => v,
                    Err(err) => return ControlResponse::err(method, err.to_string()),
                };
            let uid = user_id as i32;
            let kind = ban_kind.trim();
            let effective_kind = if kind == "warning" {
                "warning"
            } else if kind == "scene_restriction" {
                "scene_restriction"
            } else {
                "full"
            };
            let ctype = caution_type.unwrap_or(if effective_kind == "warning" {
                CAUTION_TYPE_WARNING
            } else {
                CAUTION_TYPE_RESTRICTION
            });
            let cscene = caution_scene.unwrap_or(CAUTION_SCENE_HOME);
            let actor = "android-standalone";
            match UserDataStore::open(&db_path).and_then(|store| {
                store.ban_account(
                    uid,
                    effective_kind,
                    ctype,
                    cscene,
                    title.as_deref().unwrap_or(""),
                    reason.as_deref().unwrap_or(""),
                    duration_secs,
                    actor,
                )
            }) {
                Ok(ban) => ControlResponse::ok(
                    method,
                    serde_json::json!({
                        "user_id": uid,
                        "ban_id": ban.ban_id,
                        "ban": ban,
                    }),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::MarkCautionRead { user_id, ban_id } => {
            match UserDataStore::open(&db_path)
                .and_then(|store| store.mark_caution_read(user_id as i32, ban_id))
            {
                Ok(()) => ControlResponse::ok(
                    method,
                    serde_json::json!({
                        "user_id": user_id,
                        "ban_id": ban_id,
                        "marked": true,
                    }),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::BanIdentifier {
            target_type,
            target_value,
            title,
            reason,
            duration,
            allow_loopback,
        } => {
            let duration_secs =
                match parse_duration_spec(duration.as_deref().unwrap_or("permanent")) {
                    Ok(v) => v,
                    Err(err) => return ControlResponse::err(method, err.to_string()),
                };
            let actor = "android-standalone";
            match UserDataStore::open(&db_path).and_then(|store| {
                store.ban_identifier(
                    &target_type,
                    &target_value,
                    title.as_deref().unwrap_or(""),
                    reason.as_deref().unwrap_or(""),
                    duration_secs,
                    actor,
                    allow_loopback,
                )
            }) {
                Ok(ban) => ControlResponse::ok(
                    method,
                    serde_json::json!({
                        "ban_id": ban.id,
                        "ban": ban,
                    }),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::UnbanIdentifier { id } => {
            match UserDataStore::open(&db_path)
                .and_then(|store| store.unban_identifier(id, "android-standalone"))
            {
                Ok(unbanned) => ControlResponse::ok(
                    method,
                    serde_json::json!({ "id": id, "unbanned": unbanned }),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::ListIdentifierBans { active_only, limit } => {
            let max = limit.unwrap_or(100).clamp(1, 500) as i64;
            match UserDataStore::open(&db_path)
                .and_then(|store| store.list_identifier_bans(active_only, max))
            {
                Ok(bans) => ControlResponse::ok(
                    method,
                    serde_json::json!({
                        "count": bans.len(),
                        "bans": bans,
                    }),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::ExportAccount { user_id } => {
            let uid = user_id as i32;
            let res = (|| -> Result<serde_json::Value> {
                let store = UserDataStore::open(&db_path)?;
                let Some(export) = store.export_account_json(uid)? else {
                    bail!("account #{} not found", uid);
                };
                let export_dir =
                    ResolvedPaths::resolve(workspace_root, None, DataSourceMode::RealStatic)
                        .map(|p| p.backup_dir)
                        .unwrap_or_else(|_| backup_dir.clone());
                let target = export_dir.join(format!("export_{}.json", uid));
                std::fs::create_dir_all(&export_dir)?;
                let raw = serde_json::to_string_pretty(&export)?;
                std::fs::write(&target, &raw)?;
                Ok(serde_json::json!({
                    "user_id": uid,
                    "exported": true,
                    "path": target.display().to_string(),
                    "bytes": raw.len(),
                    "export": export,
                }))
            })();
            match res {
                Ok(data) => ControlResponse::ok(method, data),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::DeleteAccount { user_id } => {
            match UserDataStore::open(&db_path)
                .and_then(|store| store.delete_account(user_id as i32))
            {
                Ok(deleted) => ControlResponse::ok(
                    method,
                    serde_json::json!({ "user_id": user_id, "deleted": deleted }),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::UpdateNotice {
            notice_id,
            category,
            title,
            detail_text,
            is_pinned,
            show_in_new,
        } => {
            let nid = notice_id as i32;
            let res = UserDataStore::open(&db_path).and_then(|store| {
                let Some(existing) = store.get_in_game_notice(nid)? else {
                    bail!("notice #{} not found", nid);
                };
                let input = InGameNoticeInput {
                    category: category.clamp(1, 4),
                    show_in_new: show_in_new.unwrap_or(existing.show_in_new),
                    is_new: existing.is_new,
                    is_pinned,
                    title,
                    detail_text,
                    published_at: Some(existing.published_at),
                };
                store.update_in_game_notice(nid, &input)
            });
            match res {
                Ok(updated) => ControlResponse::ok(
                    method,
                    serde_json::to_value(updated).unwrap_or_else(|_| serde_json::json!({})),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::GetNoticeProfile => {
            match UserDataStore::open(&db_path).and_then(|store| store.get_notice_profile()) {
                Ok(profile) => ControlResponse::ok(
                    method,
                    serde_json::json!({
                        "profile": profile,
                        "badge_label": profile.badge_label(),
                        "effective_notice": profile.to_in_game_notice(),
                    }),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::UpdateNoticeProfile {
            group_name,
            rules_text,
            community_text,
            show_rules_notice,
        } => match UserDataStore::open(&db_path).and_then(|store| {
            store.save_notice_profile(&group_name, &rules_text, &community_text, show_rules_notice)
        }) {
            Ok(profile) => ControlResponse::ok(
                method,
                serde_json::json!({
                    "saved": true,
                    "profile": profile,
                    "badge_label": profile.badge_label(),
                    "effective_notice": profile.to_in_game_notice(),
                }),
            ),
            Err(err) => ControlResponse::err(method, err.to_string()),
        },
        ControlRequest::GetDailyTheater { lang } => {
            let requested_lang = lang
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_else(|| "en".to_string());
            let db = ResolvedPaths::resolve(workspace_root, None, DataSourceMode::RealStatic)
                .map(|p| p.daily_theater_custom_db)
                .unwrap_or_else(|_| db_root.join("daily_theater_custom.db"));
            let res = (|| -> Result<serde_json::Value> {
                let store = CustomDailyTheaterStore::open(&db)?;
                let settings = store.get_settings()?;
                let skits = store.list_skits()?;
                let mut languages = vec![
                    "en".to_string(),
                    "ja".to_string(),
                    "ko".to_string(),
                    "zh".to_string(),
                ];
                for skit in &skits {
                    let code = skit.lang.trim().to_ascii_lowercase();
                    if !code.is_empty() && code != "all" && !languages.contains(&code) {
                        languages.push(code);
                    }
                }
                languages.sort();
                let archive: Vec<serde_json::Value> = skits
                    .iter()
                    .filter(|s| s.enabled)
                    .filter(|s| {
                        let code = s.lang.trim().to_ascii_lowercase();
                        code == "all" || code.is_empty() || code == requested_lang
                    })
                    .map(|s| {
                        serde_json::json!({
                            "daily_theater_id": s.daily_theater_id,
                            "lang": s.lang,
                            "year": s.year,
                            "month": s.month,
                            "day": s.day,
                            "title": s.title,
                            "published_at": s.published_at,
                            "members": s.members,
                            "is_custom": true,
                        })
                    })
                    .collect();
                let now = Utc::now().timestamp();
                let cfg = RuntimeConfig::load_or_create(&cfg_path).unwrap_or_default();
                let offline_locales = try_load_offline_locales(workspace_root, &cfg);
                let (merged_archive, official_count, today) = if let Some(l) = offline_locales.as_ref() {
                    let loc = l.get(Some(&requested_lang));
                    let merged = store.merged_archive(&loc.serverdata, &requested_lang);
                    let off_cnt = merged
                        .iter()
                        .filter(|d| d.daily_theater_id < idolfestive_gamedata::CUSTOM_DAILY_THEATER_ID_START)
                        .count();
                    let rows: Vec<serde_json::Value> = merged
                        .iter()
                        .map(|d| {
                            serde_json::json!({
                                "daily_theater_id": d.daily_theater_id,
                                "lang": d.lang,
                                "year": d.year,
                                "month": d.month,
                                "day": d.day,
                                "title": d.title,
                                "published_at": d.published_at,
                                "members": d.members,
                                "is_custom": d.daily_theater_id >= idolfestive_gamedata::CUSTOM_DAILY_THEATER_ID_START,
                            })
                        })
                        .collect();
                    let today_skit = store.resolve_today_skit(&loc.serverdata, &requested_lang, now);
                    (rows, off_cnt, today_skit)
                } else {
                    let today_skit = store.resolve_today_skit(&ServerData::default(), &requested_lang, now);
                    (archive, 0usize, today_skit)
                };
                Ok(serde_json::json!({
                    "lang": requested_lang,
                    "available_languages": languages,
                    "official_available": official_count > 0,
                    "offline_mode": true,
                    "note": if official_count > 0 {
                        ""
                    } else {
                        "Import masterdata and server init JSONs (or start Standalone Server) to include official Daily Theater archive entries."
                    },
                    "settings": settings,
                    "custom_skits": skits,
                    "custom_count": skits.len(),
                    "official_count": official_count,
                    "archive_count": merged_archive.len(),
                    "archive": merged_archive,
                    "today": today,
                    "now": now,
                    "speakers": DAILY_THEATER_SPEAKERS
                        .iter()
                        .map(|(id, name, tag)| serde_json::json!({
                            "id": id, "name": name, "tag": tag
                        }))
                        .collect::<Vec<_>>(),
                }))
            })();
            match res {
                Ok(data) => ControlResponse::ok(method, data),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::SaveDailyTheaterSettings {
            mode,
            pinned_id,
            prefer_custom_latest,
            include_official,
        } => {
            let db = ResolvedPaths::resolve(workspace_root, None, DataSourceMode::RealStatic)
                .map(|p| p.daily_theater_custom_db)
                .unwrap_or_else(|_| db_root.join("daily_theater_custom.db"));
            let mode = DailyTheaterDisplayMode::parse_lossy(&mode);
            match CustomDailyTheaterStore::open(&db).and_then(|store| {
                store.save_settings(mode, pinned_id, prefer_custom_latest, include_official)
            }) {
                Ok(settings) => ControlResponse::ok(
                    method,
                    serde_json::json!({ "saved": true, "settings": settings }),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::CreateDailyTheaterSkit {
            lang,
            year,
            month,
            day,
            title,
            detail_text,
            enabled,
        } => {
            let db = ResolvedPaths::resolve(workspace_root, None, DataSourceMode::RealStatic)
                .map(|p| p.daily_theater_custom_db)
                .unwrap_or_else(|_| db_root.join("daily_theater_custom.db"));
            let input = CustomDailyTheaterInput {
                lang,
                year,
                month,
                day,
                title,
                detail_text,
                enabled,
            };
            match CustomDailyTheaterStore::open(&db).and_then(|store| store.create_skit(&input)) {
                Ok(skit) => {
                    ControlResponse::ok(method, serde_json::json!({ "saved": true, "skit": skit }))
                }
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::UpdateDailyTheaterSkit {
            id,
            lang,
            year,
            month,
            day,
            title,
            detail_text,
            enabled,
        } => {
            let db = ResolvedPaths::resolve(workspace_root, None, DataSourceMode::RealStatic)
                .map(|p| p.daily_theater_custom_db)
                .unwrap_or_else(|_| db_root.join("daily_theater_custom.db"));
            let input = CustomDailyTheaterInput {
                lang,
                year,
                month,
                day,
                title,
                detail_text,
                enabled,
            };
            match CustomDailyTheaterStore::open(&db).and_then(|store| store.update_skit(id, &input))
            {
                Ok(skit) => {
                    ControlResponse::ok(method, serde_json::json!({ "saved": true, "skit": skit }))
                }
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::DeleteDailyTheaterSkit { id } => {
            let db = ResolvedPaths::resolve(workspace_root, None, DataSourceMode::RealStatic)
                .map(|p| p.daily_theater_custom_db)
                .unwrap_or_else(|_| db_root.join("daily_theater_custom.db"));
            match CustomDailyTheaterStore::open(&db).and_then(|store| store.delete_skit(id)) {
                Ok(deleted) => {
                    ControlResponse::ok(method, serde_json::json!({ "id": id, "deleted": deleted }))
                }
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::GetEventLeaderboard {
            event_id,
            sort_by_voltage,
            limit,
        } => {
            let max = limit.unwrap_or(200).clamp(1, 500);
            let cfg = RuntimeConfig::load_or_create(&cfg_path).unwrap_or_default();
            let event_name = try_load_offline_locales(workspace_root, &cfg)
                .map(|l| {
                    let loc = l.get(Some("en"));
                    loc.serverdata
                        .events
                        .event_name(event_id, &loc.language, &loc.dictionary)
                })
                .unwrap_or_else(|| format!("Event #{}", event_id));
            let res = UserDataStore::open(&db_path).and_then(|store| {
                let entries = store.list_event_leaderboard(event_id, sort_by_voltage, max)?;
                let participants = store.count_event_participants(event_id).unwrap_or(0);
                Ok(serde_json::json!({
                    "event_id": event_id,
                    "event_name": event_name,
                    "sort_by_voltage": sort_by_voltage,
                    "limit": max,
                    "participant_count": participants,
                    "count": entries.len(),
                    "entries": entries,
                    "offline_mode": true,
                }))
            });
            match res {
                Ok(data) => ControlResponse::ok(method, data),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::ResetEventProgress { event_id } => {
            match UserDataStore::open(&db_path)
                .and_then(|store| store.reset_event_progress(event_id))
            {
                Ok(removed) => ControlResponse::ok(
                    method,
                    serde_json::json!({
                        "event_id": event_id,
                        "removed": removed,
                        "reset": true,
                    }),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::DistributeEventRewards { force_if_live } => {
            let cfg = RuntimeConfig::load_or_create(&cfg_path).unwrap_or_default();
            let Some(locales) = try_load_offline_locales(workspace_root, &cfg) else {
                return ControlResponse::err(
                    method,
                    "Workspace masterdata is not imported yet. Import masterdata or start the Standalone Server first.",
                );
            };
            let locale = locales.get(None);
            match UserDataStore::open(&db_path)
                .and_then(|s| s.distribute_active_event_ranking_rewards(&locale, force_if_live))
            {
                Ok(Some(summary)) => {
                    let already = summary.already_distributed;
                    ControlResponse::ok(
                        method,
                        serde_json::json!({
                            "distributed": !already,
                            "already_distributed": already,
                            "summary": summary,
                        }),
                    )
                }
                Ok(None) => ControlResponse::ok(
                    method,
                    serde_json::json!({
                        "distributed": false,
                        "already_distributed": false,
                        "summary": serde_json::Value::Null,
                        "reason": "No active event or rewards are not ready yet. Use force_if_live to pay out live events early.",
                    }),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::ToggleActiveEventGacha { enabled } => {
            let res = UserDataStore::open(&db_path).and_then(|store| {
                let Some(mut active) = store.get_active_event()? else {
                    bail!("No active event to modify");
                };
                active.enable_event_gacha = enabled;
                store.set_active_event(&active)?;
                Ok(serde_json::json!({
                    "event_id": active.event_id,
                    "enable_event_gacha": enabled,
                    "changed": true,
                }))
            });
            match res {
                Ok(data) => ControlResponse::ok(method, data),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::UpsertGachaBanner {
            gacha_master_id,
            title,
            banner_kind,
            banner_image_asset,
            featured_card_ids,
            start_at,
            end_at,
            duration_days,
            enabled,
        } => {
            let res = (|| -> Result<serde_json::Value> {
                let clean_title = title.trim().to_string();
                if clean_title.is_empty() {
                    bail!("Enter a title for the custom Scouting banner first.");
                }
                if featured_card_ids.is_empty() {
                    bail!("Add at least 1 featured UR or SR card to rate-up.");
                }
                let now = Utc::now().timestamp();
                let start = start_at.unwrap_or(now - 60);
                let end = end_at.unwrap_or_else(|| {
                    let days = duration_days.unwrap_or(7).clamp(1, 365);
                    start.saturating_add(days.saturating_mul(86_400))
                });
                if end <= start {
                    bail!("Banner end time must be after start time");
                }
                let kind = match banner_kind.trim().to_ascii_lowercase().as_str() {
                    "pickup" => "pickup",
                    "fes" => "fes",
                    "party" => "party",
                    _ => "custom",
                };
                let asset = banner_image_asset.trim();
                let banner = CustomGachaBannerConfig {
                    gacha_master_id: gacha_master_id.unwrap_or(0),
                    title: clean_title,
                    banner_kind: kind.to_string(),
                    banner_image_asset: if asset.is_empty() {
                        "@_c".to_string()
                    } else {
                        asset.to_string()
                    },
                    featured_card_ids,
                    start_at: start,
                    end_at: end,
                    enabled,
                };
                let store = UserDataStore::open(&db_path)?;
                let saved = store.upsert_custom_gacha_banner(banner)?;
                Ok(serde_json::json!({ "saved": true, "banner": saved }))
            })();
            match res {
                Ok(data) => ControlResponse::ok(method, data),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::DeleteGachaBanner { gacha_master_id } => {
            match UserDataStore::open(&db_path)
                .and_then(|store| store.delete_custom_gacha_banner(gacha_master_id))
            {
                Ok(deleted) => ControlResponse::ok(
                    method,
                    serde_json::json!({
                        "gacha_master_id": gacha_master_id,
                        "deleted": deleted,
                    }),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::VerifyBackup { snapshot_id } => {
            let dir = ResolvedPaths::resolve(workspace_root, None, DataSourceMode::RealStatic)
                .map(|p| p.backup_dir)
                .unwrap_or_else(|_| backup_dir.clone());
            match verify_workspace_backup(&dir, &snapshot_id) {
                Ok(report) => ControlResponse::ok(
                    method,
                    serde_json::to_value(report).unwrap_or_else(|_| serde_json::json!({})),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::RestoreBackup { snapshot_id } => {
            let res = ResolvedPaths::resolve(workspace_root, None, DataSourceMode::RealStatic)
                .and_then(|paths| restore_workspace_backup(&paths, &snapshot_id));
            match res {
                Ok(report) => {
                    let mut value =
                        serde_json::to_value(report).unwrap_or_else(|_| serde_json::json!({}));
                    if let Some(obj) = value.as_object_mut() {
                        obj.insert("restored".to_string(), serde_json::json!(true));
                        obj.insert(
                            "note".to_string(),
                            serde_json::json!(
                                "Restart the server if live databases appear stale after restore."
                            ),
                        );
                    }
                    ControlResponse::ok(method, value)
                }
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::DeleteBackup { snapshot_id } => {
            let dir = ResolvedPaths::resolve(workspace_root, None, DataSourceMode::RealStatic)
                .map(|p| p.backup_dir)
                .unwrap_or_else(|_| backup_dir.clone());
            match delete_workspace_backup(&dir, &snapshot_id) {
                Ok(()) => ControlResponse::ok(
                    method,
                    serde_json::json!({ "snapshot_id": snapshot_id, "deleted": true }),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::GetCrashReport { id } => {
            let res = UserDataStore::open(&db_path).and_then(|store| {
                let Some(report) = store.get_crash_report(id)? else {
                    bail!("crash report #{} not found", id);
                };
                let inspection =
                    inspect_crash_payload(workspace_root, &report, DEFAULT_CRASH_PREVIEW_MAX_BYTES);
                Ok(serde_json::json!({
                    "report": report,
                    "inspection": {
                        "file_exists": inspection.file_exists,
                        "file_size": inspection.file_size,
                        "preview_bytes_read": inspection.preview_bytes_read,
                        "truncated": inspection.truncated,
                        "is_mostly_text": inspection.is_mostly_text,
                        "text_preview": inspection.text_preview,
                        "hex_preview": inspection.hex_preview,
                    },
                }))
            });
            match res {
                Ok(data) => ControlResponse::ok(method, data),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::DeleteCrashReport { id } => {
            match UserDataStore::open(&db_path).and_then(|store| store.delete_crash_report(id)) {
                Ok(removed_rel) => {
                    let mut file_removed = false;
                    if let Some(rel) = removed_rel.as_deref()
                        && let Some(full) = resolve_safe_crash_payload_path(workspace_root, rel)
                    {
                        file_removed = std::fs::remove_file(full).is_ok();
                    }
                    ControlResponse::ok(
                        method,
                        serde_json::json!({
                            "id": id,
                            "deleted": removed_rel.is_some(),
                            "file_removed": file_removed,
                        }),
                    )
                }
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::GetCatalogSummary => {
            let cfg = RuntimeConfig::load_or_create(&cfg_path).unwrap_or_default();
            if let Some(locales) = try_load_offline_locales(workspace_root, &cfg) {
                ControlResponse::ok(method, build_catalog_summary_json(&locales, None))
            } else {
                ControlResponse::ok(
                    method,
                    serde_json::json!({
                        "available": false,
                        "offline_mode": true,
                        "note": "Workspace masterdata and server init JSONs were not found yet. Import them in Settings or start the Standalone Server to browse the game catalog.",
                        "languages": [],
                        "members": [],
                        "cards": [],
                        "lives": [],
                        "gachas": [],
                        "counts": {
                            "members": 0,
                            "cards": 0,
                            "lives": 0,
                            "gachas": 0,
                            "trades": 0,
                            "trade_products": 0,
                            "missions": 0,
                            "difficulties": 0,
                            "training_trees": 0,
                            "ng_words": 0,
                        },
                        "asset_metapacks": 0,
                        "asset_packs": 0,
                        "assets_indexed": false,
                    }),
                )
            }
        }
    }
}
