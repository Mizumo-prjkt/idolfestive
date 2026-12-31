use crate::state::AppState;
use anyhow::{Context, Result, bail};
use chrono::Utc;
use idolfestive_core::{
    AuthorizedClient, AuthorizedClientsStore, ControlIdentity, ControlRequest, ControlResponse,
    MAX_HANDSHAKE_MSG1_LEN, MAX_NOISE_CHUNK_PLAINTEXT, MAX_RPC_PAYLOAD_BYTES, MemorySnapshot,
    ReplayCache, RuntimeEnvironment, SubscriptionMode, authorized_clients_path,
    control_identity_path, enums::TUTORIAL_PHASE_TUTORIAL_END, read_log_tail, server_log_path,
    server_process_noise_msg1,
};
use idolfestive_gamedata::{CustomDailyTheaterInput, DailyTheaterDisplayMode, UserRankData};
use idolfestive_protocol::{Content, LocalizedText};
use idolfestive_userdata::{
    ActiveEventConfig, BillingReceiptRecord, CAUTION_SCENE_HOME, CAUTION_TYPE_RESTRICTION,
    CAUTION_TYPE_WARNING, CustomGachaBannerConfig, DEFAULT_CRASH_PREVIEW_MAX_BYTES,
    InGameNoticeInput, SubscriptionSummary, UserDataStore, create_workspace_backup,
    delete_workspace_backup, generate_transfer_code, inspect_crash_payload, list_workspace_backups,
    parse_duration_spec, resolve_safe_crash_payload_path, restore_workspace_backup,
    validate_transfer_password, verify_workspace_backup,
};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, Semaphore};
use tracing::{info, warn};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(3);
const RPC_IDLE_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_TOTAL_CONCURRENT_HANDSHAKES: usize = 64;
const MAX_FAILURES_PER_IP_WINDOW: u32 = 20;
const FAILURE_WINDOW_SECS: u64 = 60;
const LAST_SEEN_TOUCH_MIN_INTERVAL: Duration = Duration::from_secs(60);

/// Control RPC schema version advertised in `ping` and `get_status`.
/// Version 2 includes the full 61-method desktop-parity contract (Event Catalog, Game Catalog,
/// Account Details/Moderation/Billing, Notice Profile, Daily Theater, Backups, Crash Reports).
pub const CONTROL_RPC_PROTOCOL_VERSION: u32 = 2;

/// Shared JSON builder for `get_catalog_summary` used by both desktop/live `control_listener`
/// and Android Standalone offline `local_admin`.
pub fn build_catalog_summary_json(
    locales: &idolfestive_gamedata::LocaleRegistry,
    asset_index: Option<&idolfestive_clientdb::AssetIndex>,
) -> serde_json::Value {
    let locale = locales.get(None);
    let master = &locale.masterdata;
    let dict = &locale.dictionary;
    let serverdata = &locale.serverdata;
    let mut members: Vec<serde_json::Value> = master
        .members
        .values()
        .map(|m| {
            serde_json::json!({
                "id": m.id,
                "name": dict.resolve(&m.name_key),
                "group": m.member_group,
                "birth_month": m.birth_month,
                "birth_day": m.birth_day,
                "card_count": master.cards_by_member.get(&m.id).map_or(0, Vec::len),
            })
        })
        .collect();
    members.sort_by_key(|v| v.get("id").and_then(|x| x.as_i64()).unwrap_or(0));
    let member_names: HashMap<i32, String> = master
        .members
        .values()
        .map(|m| (m.id, dict.resolve(&m.name_key)))
        .collect();
    let mut cards: Vec<serde_json::Value> = master
        .cards
        .values()
        .map(|c| {
            let member_name = member_names
                .get(&c.member_m_id)
                .cloned()
                .unwrap_or_else(|| format!("Member #{}", c.member_m_id));
            serde_json::json!({
                "id": c.id,
                "member_name": member_name,
                "rarity": c.card_rarity_type,
                "attribute": c.card_attribute,
                "role": c.role,
                "passive_slots": c.passive_skill_slot,
            })
        })
        .collect();
    cards.sort_by_key(|v| v.get("id").and_then(|x| x.as_i64()).unwrap_or(0));
    let mut lives: Vec<serde_json::Value> = master
        .lives
        .values()
        .map(|l| {
            serde_json::json!({
                "live_id": l.live_id,
                "name": dict.resolve(&l.name_key),
                "member_group": l.member_group,
                "is_2d": l.is_2d_live,
                "difficulty_count": l.difficulty_ids.len(),
            })
        })
        .collect();
    lives.sort_by_key(|v| v.get("live_id").and_then(|x| x.as_i64()).unwrap_or(0));
    let gachas: Vec<serde_json::Value> = serverdata
        .gacha_list
        .iter()
        .map(|g| {
            let title = g
                .client_gacha
                .get("title")
                .and_then(|t| t.get("dot_under_text"))
                .and_then(|v| v.as_str())
                .unwrap_or("Untitled banner")
                .to_string();
            let draw_count = g
                .client_gacha
                .get("gacha_draws")
                .and_then(|v| v.as_array())
                .map_or(0, Vec::len);
            serde_json::json!({
                "gacha_master_id": g.gacha_master_id,
                "title": title,
                "draw_count": draw_count,
                "group_count": g.gacha_groups.len(),
            })
        })
        .collect();
    let mut languages: Vec<String> = locales.locales.keys().cloned().collect();
    languages.sort();
    serde_json::json!({
        "available": true,
        "languages": languages,
        "members": members,
        "cards": cards,
        "lives": lives,
        "gachas": gachas,
        "counts": {
            "members": members.len(),
            "cards": cards.len(),
            "lives": lives.len(),
            "gachas": gachas.len(),
            "trades": serverdata.trades.len(),
            "trade_products": serverdata.trade_products.len(),
            "missions": master.missions.len(),
            "difficulties": master.live_difficulties.len(),
            "training_trees": master.training_trees.len(),
            "ng_words": serverdata.ng_words.len(),
        },
        "asset_metapacks": asset_index.map_or(0, |a| a.metapacks.len()),
        "asset_packs": asset_index.map_or(0, |a| a.packs.len()),
        "assets_indexed": asset_index.is_some(),
    })
}

#[derive(Default)]
struct IpAbuseGuard {
    failures: HashMap<IpAddr, (u32, Instant)>,
}

impl IpAbuseGuard {
    fn is_blocked(&mut self, ip: IpAddr) -> bool {
        let now = Instant::now();
        if let Some((count, since)) = self.failures.get(&ip).copied() {
            if now.duration_since(since) > Duration::from_secs(FAILURE_WINDOW_SECS) {
                self.failures.remove(&ip);
                return false;
            }
            return count >= MAX_FAILURES_PER_IP_WINDOW;
        }
        false
    }

    fn record_failure(&mut self, ip: IpAddr) {
        let now = Instant::now();
        if self.failures.len() > 2048 {
            self.failures.retain(|_, (_, ts)| {
                now.duration_since(*ts) <= Duration::from_secs(FAILURE_WINDOW_SECS)
            });
        }
        let entry = self.failures.entry(ip).or_insert((0, now));
        if now.duration_since(entry.1) > Duration::from_secs(FAILURE_WINDOW_SECS) {
            *entry = (1, now);
        } else {
            entry.0 = entry.0.saturating_add(1);
        }
    }
}

struct ControlServerRuntime {
    state: Arc<AppState>,
    server_priv: [u8; 32],
    replay_cache: ReplayCache,
    abuse_guard: Mutex<IpAbuseGuard>,
    last_seen_throttle: Mutex<HashMap<String, Instant>>,
    handshake_slots: Arc<Semaphore>,
}

/// Spawns the silent-drop encrypted Noise_IKpsk2 control listener if enabled in config.
/// Returns the bound local address when active, or `Ok(None)` when disabled.
pub async fn spawn_control_rpc_listener(
    state: Arc<AppState>,
    shutdown: Arc<Notify>,
) -> Result<Option<SocketAddr>> {
    let (enabled, addr_str) = {
        let cfg = state.config.read();
        (cfg.control_rpc_enabled, cfg.control_rpc_address.clone())
    };
    if !enabled {
        return Ok(None);
    }

    let id_path = control_identity_path(&state.paths.workspace_root);
    let identity = ControlIdentity::load_or_create(&id_path)?;
    let server_priv = identity.private_key_bytes()?;

    let auth_path = authorized_clients_path(&state.paths.workspace_root);
    let store = AuthorizedClientsStore::load(&auth_path).unwrap_or_default();

    let bind_addr: SocketAddr = addr_str.trim().parse().map_err(|err| {
        anyhow::anyhow!("invalid control_rpc_address '{}': {}", addr_str.trim(), err)
    })?;

    let listener = TcpListener::bind(bind_addr).await?;
    let local_addr = listener.local_addr()?;

    info!(
        control_addr = %local_addr,
        server_fingerprint = %identity.fingerprint,
        authorized_clients = store.active_count(),
        "Encrypted Noise_IKpsk2 silent-drop control RPC listening"
    );

    let rt = Arc::new(ControlServerRuntime {
        state,
        server_priv,
        replay_cache: ReplayCache::new(),
        abuse_guard: Mutex::new(IpAbuseGuard::default()),
        last_seen_throttle: Mutex::new(HashMap::new()),
        handshake_slots: Arc::new(Semaphore::new(MAX_TOTAL_CONCURRENT_HANDSHAKES)),
    });

    tokio::spawn(async move {
        run_accept_loop(listener, rt, shutdown).await;
    });

    Ok(Some(local_addr))
}

async fn run_accept_loop(
    listener: TcpListener,
    rt: Arc<ControlServerRuntime>,
    shutdown: Arc<Notify>,
) {
    loop {
        tokio::select! {
            _ = shutdown.notified() => break,
            accept_res = listener.accept() => {
                let Ok((stream, peer_addr)) = accept_res else {
                    continue;
                };
                // Drop immediately if peer IP exceeded failure window (0 bytes sent).
                if rt.abuse_guard.lock().is_blocked(peer_addr.ip()) {
                    drop(stream);
                    continue;
                }
                let Ok(permit) = rt.handshake_slots.clone().try_acquire_owned() else {
                    drop(stream);
                    continue;
                };
                let rt_conn = rt.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    handle_control_connection(stream, peer_addr, rt_conn).await;
                });
            }
        }
    }
}

async fn handle_control_connection(
    mut stream: TcpStream,
    peer_addr: SocketAddr,
    rt: Arc<ControlServerRuntime>,
) {
    let _ = stream.set_nodelay(true);

    // 1. Read Noise msg1 with strict size cap and short timeout.
    let msg1 = match tokio::time::timeout(HANDSHAKE_TIMEOUT, read_handshake_msg1(&mut stream)).await
    {
        Ok(Ok(buf)) => buf,
        _ => {
            rt.abuse_guard.lock().record_failure(peer_addr.ip());
            // Silent drop: 0 bytes written.
            return;
        }
    };

    // 2. Reload authorized_clients.json so grants/revocations take effect live.
    let auth_path = authorized_clients_path(&rt.state.paths.workspace_root);
    let store = match AuthorizedClientsStore::load(&auth_path) {
        Ok(s) if s.active_count() > 0 => s,
        _ => {
            rt.abuse_guard.lock().record_failure(peer_addr.ip());
            return;
        }
    };

    // 3. Verify Noise_IKpsk2 msg1 cryptographically (silent drop on ANY mismatch).
    let (mut transport, client, msg2) =
        match server_process_noise_msg1(&rt.server_priv, &store, &rt.replay_cache, &msg1) {
            Ok(v) => v,
            Err(_) => {
                rt.abuse_guard.lock().record_failure(peer_addr.ip());
                return;
            }
        };

    // 4. Send msg2 (only reached by authenticated, authorized, non-replayed clients).
    let mut frame = Vec::with_capacity(2 + msg2.len());
    frame.extend_from_slice(&(msg2.len() as u16).to_be_bytes());
    frame.extend_from_slice(&msg2);
    if tokio::time::timeout(HANDSHAKE_TIMEOUT, stream.write_all(&frame))
        .await
        .is_err()
    {
        return;
    }

    maybe_touch_last_seen(&rt, &auth_path, &client.id);

    // 5. Handle encrypted RPC requests on this authenticated stream.
    loop {
        let req_bytes = match tokio::time::timeout(
            RPC_IDLE_TIMEOUT,
            read_noise_payload_async(&mut stream, &mut transport),
        )
        .await
        {
            Ok(Ok(bytes)) => bytes,
            _ => break,
        };

        let response = match serde_json::from_slice::<ControlRequest>(&req_bytes) {
            Ok(req) => dispatch_control_request(&rt.state, &client, req),
            Err(err) => ControlResponse::err("invalid", format!("malformed request JSON: {}", err)),
        };

        let Ok(resp_bytes) = serde_json::to_vec(&response) else {
            break;
        };
        if tokio::time::timeout(
            RPC_IDLE_TIMEOUT,
            write_noise_payload_async(&mut stream, &mut transport, &resp_bytes),
        )
        .await
        .is_err()
        {
            break;
        }
    }
}

fn maybe_touch_last_seen(rt: &ControlServerRuntime, auth_path: &std::path::Path, client_id: &str) {
    let now = Instant::now();
    {
        let mut throttle = rt.last_seen_throttle.lock();
        if let Some(prev) = throttle.get(client_id).copied()
            && now.duration_since(prev) < LAST_SEEN_TOUCH_MIN_INTERVAL
        {
            return;
        }
        throttle.insert(client_id.to_string(), now);
    }
    if let Ok(mut store) = AuthorizedClientsStore::load(auth_path) {
        store.touch_last_seen(client_id);
        let _ = store.save(auth_path);
    }
}

async fn read_handshake_msg1(stream: &mut TcpStream) -> Result<Vec<u8>> {
    let mut hdr = [0u8; 2];
    stream.read_exact(&mut hdr).await?;
    let len = u16::from_be_bytes(hdr) as usize;
    if len == 0 || len > MAX_HANDSHAKE_MSG1_LEN {
        bail!("invalid msg1 length");
    }
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf).await?;
    Ok(buf)
}

async fn read_noise_payload_async(
    stream: &mut TcpStream,
    transport: &mut snow::TransportState,
) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut cipher_buf = Vec::new();
    let mut plain_buf = vec![0u8; 65535];

    loop {
        let mut hdr = [0u8; 2];
        stream.read_exact(&mut hdr).await?;
        let ct_len = u16::from_be_bytes(hdr) as usize;
        if ct_len == 0 {
            bail!("empty Noise transport frame");
        }
        cipher_buf.resize(ct_len, 0);
        stream.read_exact(&mut cipher_buf).await?;

        let pt_len = transport.read_message(&cipher_buf, &mut plain_buf)?;
        if pt_len == 0 {
            bail!("empty Noise chunk");
        }
        let flag = plain_buf[0];
        let data = &plain_buf[1..pt_len];
        if out.len() + data.len() > MAX_RPC_PAYLOAD_BYTES {
            bail!("RPC payload too large");
        }
        out.extend_from_slice(data);
        if flag == 1 {
            break;
        } else if flag != 0 {
            bail!("invalid chunk flag");
        }
    }
    Ok(out)
}

async fn write_noise_payload_async(
    stream: &mut TcpStream,
    transport: &mut snow::TransportState,
    plaintext: &[u8],
) -> Result<()> {
    if plaintext.len() > MAX_RPC_PAYLOAD_BYTES {
        bail!("RPC response too large");
    }
    let mut cipher_buf = vec![0u8; MAX_NOISE_CHUNK_PLAINTEXT + 64];
    let mut chunk_buf = Vec::with_capacity(MAX_NOISE_CHUNK_PLAINTEXT + 1);
    let total = plaintext.len();
    let mut offset = 0usize;

    loop {
        let end = (offset + MAX_NOISE_CHUNK_PLAINTEXT).min(total);
        let is_final = end == total;
        chunk_buf.clear();
        chunk_buf.push(if is_final { 1u8 } else { 0u8 });
        chunk_buf.extend_from_slice(&plaintext[offset..end]);

        let ct_len = transport.write_message(&chunk_buf, &mut cipher_buf)?;
        stream.write_all(&(ct_len as u16).to_be_bytes()).await?;
        stream.write_all(&cipher_buf[..ct_len]).await?;

        offset = end;
        if is_final {
            break;
        }
    }
    stream.flush().await?;
    Ok(())
}

#[derive(Debug, Default, Clone)]
pub struct AccountProfilePatch {
    pub name: Option<String>,
    pub nickname: Option<String>,
    pub message: Option<String>,
    pub rank: Option<i32>,
    pub free_sns_coin: Option<i32>,
    pub game_money: Option<i32>,
    pub card_exp: Option<i32>,
    pub subscription_coin: Option<i32>,
    pub live_point_broken: Option<i32>,
    pub activity_point_count: Option<i32>,
    pub tutorial_phase: Option<i32>,
}

fn user_profile_json(st: &idolfestive_protocol::UserStatus) -> serde_json::Value {
    serde_json::json!({
        "name": st.name.dot_under_text,
        "nickname": st.nickname.dot_under_text,
        "message": st.message.dot_under_text,
        "last_login_at": st.last_login_at,
        "rank": st.rank,
        "exp": st.exp,
        "max_friend_num": st.max_friend_num,
        "recommend_card_master_id": st.recommend_card_master_id,
        "live_point_full_at": st.live_point_full_at,
        "live_point_broken": st.live_point_broken,
        "activity_point_count": st.activity_point_count,
        "activity_point_reset_at": st.activity_point_reset_at,
        "game_money": st.game_money,
        "card_exp": st.card_exp,
        "free_sns_coin": st.free_sns_coin,
        "subscription_coin": st.subscription_coin,
        "birth_month": st.birth_month,
        "birth_day": st.birth_day,
        "favorite_member_id": st.favorite_member_id,
        "lp_magnification": st.lp_magnification,
        "device_token": st.device_token,
        "tutorial_phase": st.tutorial_phase,
        "tutorial_end_at": st.tutorial_end_at,
        "login_days": st.login_days,
        "is_auto_mode": st.is_auto_mode,
        "live_max_score": st.live_max_score,
        "live_max_combo": st.live_max_combo,
        "tutorial_complete": st.tutorial_phase >= TUTORIAL_PHASE_TUTORIAL_END,
    })
}

pub fn receipt_json(rec: &BillingReceiptRecord) -> serde_json::Value {
    let mut value = serde_json::to_value(rec).unwrap_or_else(|_| serde_json::json!({}));
    if let Some(obj) = value.as_object_mut() {
        obj.insert(
            "deliveries".to_string(),
            serde_json::json!(rec.deliveries()),
        );
        obj.insert(
            "status_label".to_string(),
            serde_json::json!(rec.status_label()),
        );
        obj.insert(
            "currency_label".to_string(),
            serde_json::json!(rec.currency_label()),
        );
        obj.insert(
            "is_finalized".to_string(),
            serde_json::json!(rec.is_finalized()),
        );
    }
    value
}

pub fn account_detail_json(store: &UserDataStore, user_id: i32) -> Result<serde_json::Value> {
    let uid = user_id;
    let Some((model, panels)) = store.load_user_model(uid)? else {
        bail!("account #{} not found", uid);
    };
    let now = Utc::now().timestamp();
    let presents = store.list_presents(uid).unwrap_or_default();
    let contents_map = store.list_contents(uid).unwrap_or_default();
    let mut contents: Vec<(i32, i32, i32)> = contents_map
        .into_iter()
        .map(|((ct, cid), amt)| (ct, cid, amt))
        .collect();
    contents.sort_by_key(|(ct, cid, _)| (*ct, *cid));
    let content_rows: Vec<serde_json::Value> = contents
        .iter()
        .map(|(ct, cid, amt)| {
            serde_json::json!({
                "content_type": ct,
                "content_id": cid,
                "content_amount": amt,
            })
        })
        .collect();
    let active_ban = store.active_full_ban_for_user(uid).ok().flatten();
    let cautions = store.active_soft_cautions_for_user(uid).unwrap_or_default();
    let ban_history = store
        .list_account_bans(Some(uid), false, 100)
        .unwrap_or_default();
    let devices = store.list_user_devices(uid, 12).unwrap_or_default();
    let receipts: Vec<serde_json::Value> = store
        .list_user_billing_receipts(uid, 100)
        .unwrap_or_default()
        .iter()
        .map(receipt_json)
        .collect();
    let has_transfer_password = store.has_transfer_password(uid).unwrap_or(false);
    let audit_log = store.list_moderation_audit_log(12).unwrap_or_default();
    let sub_history = store.get_subscription_history(uid).ok().flatten();
    let subscription =
        SubscriptionSummary::from_model_and_history(&model, sub_history.as_ref(), now);
    let st = &model.user_status;
    let banned = active_ban.is_some();
    let ban_expires_at = active_ban.as_ref().and_then(|b| b.expires_at);
    let profile = user_profile_json(st);
    let counts = serde_json::json!({
        "members": model.user_member_by_member_id.len(),
        "cards": model.user_card_by_card_id.len(),
        "suits": model.user_suit_by_suit_id.len(),
        "live_decks": model.user_live_deck_by_id.len(),
        "live_parties": model.user_live_party_by_id.len(),
        "lesson_decks": model.user_lesson_deck_by_id.len(),
        "accessories": model.user_accessory_by_user_accessory_id.len(),
        "missions": model.user_mission_by_mission_id.len(),
        "story_main": model.user_story_main_by_story_main_id.len(),
        "story_side": model.user_story_side_by_id.len(),
        "story_member": model.user_story_member_by_id.len(),
        "gacha_tickets": model.user_gacha_ticket_by_ticket_id.len(),
        "presents": presents.len(),
        "contents": content_rows.len(),
        "love_panels": panels.len(),
    });
    Ok(serde_json::json!({
        "user_id": uid,
        "name": st.name.dot_under_text,
        "summary": {
            "user_id": uid,
            "name": st.name.dot_under_text,
            "rank": st.rank,
            "free_sns_coin": st.free_sns_coin,
            "game_money": st.game_money,
            "last_login_at": st.last_login_at,
            "is_banned": banned,
            "ban_expires_at": ban_expires_at,
        },
        "profile": profile,
        "subscription": subscription,
        "presents": presents,
        "present_count": presents.len(),
        "contents": content_rows,
        "content_count": content_rows.len(),
        "active_ban": active_ban,
        "cautions": cautions,
        "ban_history": ban_history,
        "devices": devices,
        "receipts": receipts,
        "has_transfer_password": has_transfer_password,
        "audit_log": audit_log,
        "counts": counts,
        "now": now,
    }))
}

pub fn apply_account_profile_update(
    store: &UserDataStore,
    user_id: i32,
    patch: &AccountProfilePatch,
    user_ranks: Option<&HashMap<i32, UserRankData>>,
) -> Result<serde_json::Value> {
    let uid = user_id;
    let Some((mut model, panels)) = store.load_user_model(uid)? else {
        bail!("account #{} not found", uid);
    };

    if let Some(raw) = &patch.name {
        let value = raw.trim();
        if value.is_empty() || value.chars().count() > 10 {
            bail!("Player name must be 1 to 10 characters");
        }
    }
    if let Some(raw) = &patch.nickname {
        let value = raw.trim();
        if value.is_empty() || value.chars().count() > 10 {
            bail!("Nickname must be 1 to 10 characters");
        }
    }
    if let Some(raw) = &patch.message
        && raw.trim().chars().count() > 60
    {
        bail!("Profile bio must be at most 60 characters");
    }
    if let Some(rank) = patch.rank
        && !(1..=320).contains(&rank)
    {
        bail!("Rank must be between 1 and 320");
    }
    let non_negatives = [
        ("Free Star Gems", patch.free_sns_coin),
        ("Gold", patch.game_money),
        ("Card EXP", patch.card_exp),
        ("Member Coins", patch.subscription_coin),
        ("Bonus LP", patch.live_point_broken),
        ("Training AP", patch.activity_point_count),
    ];
    for (label, maybe_value) in non_negatives {
        if let Some(value) = maybe_value
            && value < 0
        {
            bail!("{} must be a non-negative integer", label);
        }
    }
    if let Some(phase) = patch.tutorial_phase
        && !(1..=99).contains(&phase)
    {
        bail!("Tutorial phase must be between 1 and 99 (99 = complete)");
    }

    if let Some(raw) = &patch.name {
        model.user_status.name = LocalizedText::new(raw.trim());
    }
    if let Some(raw) = &patch.nickname {
        model.user_status.nickname = LocalizedText::new(raw.trim());
    }
    if let Some(raw) = &patch.message {
        model.user_status.message = LocalizedText::new(raw.trim());
    }
    if let Some(rank) = patch.rank
        && model.user_status.rank != rank
    {
        let rank_row = user_ranks.and_then(|ranks| ranks.get(&rank)).context(
            "Start the Standalone Server to change rank, EXP and friend limit together.",
        )?;
        model.user_status.rank = rank;
        model.user_status.exp = rank_row.exp;
        model.user_status.max_friend_num = rank_row.friend_limit;
    }
    if let Some(v) = patch.free_sns_coin {
        model.user_status.free_sns_coin = v;
    }
    if let Some(v) = patch.game_money {
        model.user_status.game_money = v;
    }
    if let Some(v) = patch.card_exp {
        model.user_status.card_exp = v;
    }
    if let Some(v) = patch.subscription_coin {
        model.user_status.subscription_coin = v;
    }
    if let Some(v) = patch.live_point_broken {
        model.user_status.live_point_broken = v;
    }
    if let Some(v) = patch.activity_point_count {
        model.user_status.activity_point_count = v;
    }
    if let Some(phase) = patch.tutorial_phase {
        model.user_status.tutorial_phase = phase;
        if phase == TUTORIAL_PHASE_TUTORIAL_END && model.user_status.tutorial_end_at == 0 {
            model.user_status.tutorial_end_at = Utc::now().timestamp();
        }
    }

    store.save_user_model(uid, &model, &panels)?;
    Ok(serde_json::json!({
        "user_id": uid,
        "saved": true,
        "profile": user_profile_json(&model.user_status),
    }))
}

pub fn dispatch_control_request(
    state: &Arc<AppState>,
    client: &AuthorizedClient,
    req: ControlRequest,
) -> ControlResponse {
    let method = req.method_name();
    if req.requires_admin() && !client.scope.allows_admin() {
        warn!(
            client_id = %client.id,
            client_name = %client.name,
            scope = client.scope.as_str(),
            method = method,
            "control_rpc denied: admin scope required"
        );
        return ControlResponse::err(method, "Admin scope is required for this action");
    }

    info!(
        client_id = %client.id,
        client_name = %client.name,
        scope = client.scope.as_str(),
        method = method,
        "control_rpc request"
    );

    match req {
        ControlRequest::Ping => ControlResponse::ok(
            method,
            serde_json::json!({
                "service": "idolfestive",
                "version": env!("CARGO_PKG_VERSION"),
                "rpc_version": CONTROL_RPC_PROTOCOL_VERSION,
                "runtime": RuntimeEnvironment::detect().api_name(),
                "uptime_secs": state.started_at.elapsed().as_secs(),
                "client_id": client.id,
                "client_name": client.name,
                "scope": client.scope.as_str(),
            }),
        ),
        ControlRequest::GetStatus => {
            let cfg = state.config.read().clone();
            let user_count = state.userdata.user_count().unwrap_or(0);
            let mem_rss_mib = MemorySnapshot::current().map(|m| m.rss_mib());
            let auth_path = authorized_clients_path(&state.paths.workspace_root);
            let active_clients = AuthorizedClientsStore::load(&auth_path)
                .map(|s| s.active_count())
                .unwrap_or(0);
            ControlResponse::ok(
                method,
                serde_json::json!({
                    "service": "idolfestive",
                    "version": env!("CARGO_PKG_VERSION"),
                    "rpc_version": CONTROL_RPC_PROTOCOL_VERSION,
                    "runtime": RuntimeEnvironment::detect().api_name(),
                    "run_mode": state.run_mode,
                    "effective_data_mode": state.paths.effective_mode.to_string(),
                    "server_running": true,
                    "region_mode": state.region_init_mode.to_string(),
                    "bind_address": cfg.server_address,
                    "control_rpc_address": cfg.control_rpc_address,
                    "web_admin_enabled": cfg.web_admin_enabled,
                    "uptime_secs": state.started_at.elapsed().as_secs(),
                    "memory_rss_mib": mem_rss_mib,
                    "user_count": user_count,
                    "authorized_clients": active_clients,
                    "rsa_xml_sha1": state.rsa.public_key_xml_sha1(),
                }),
            )
        }
        ControlRequest::GetOfflineReadiness => {
            let cfg = state.config.read().clone();
            let report = state.local_cdn.evaluate_offline_readiness(
                &state.paths,
                &cfg,
                Some(&state.asset_index),
                true,
            );
            ControlResponse::ok(
                method,
                serde_json::to_value(report).unwrap_or_else(|_| serde_json::json!({})),
            )
        }
        ControlRequest::GetPublicKey => {
            let pub_path = &state.paths.public_key_pem.canonical_path;
            match std::fs::read_to_string(pub_path) {
                Ok(pem) => ControlResponse::ok(
                    method,
                    serde_json::json!({
                        "sha1": state.rsa.public_key_xml_sha1(),
                        "pem": pem,
                    }),
                ),
                Err(err) => ControlResponse::err(
                    method,
                    format!("failed reading server public key: {}", err),
                ),
            }
        }
        ControlRequest::GetLogs { limit } => {
            let max_lines = limit.unwrap_or(80).clamp(1, 500);
            let log_file = server_log_path(&state.paths.workspace_root);
            let lines = read_log_tail(&log_file, max_lines);
            ControlResponse::ok(
                method,
                serde_json::json!({
                    "count": lines.len(),
                    "lines": lines,
                }),
            )
        }
        ControlRequest::GetHttpTraffic { limit } => {
            let max_rows = limit.unwrap_or(80).clamp(1, 300);
            let snap = state.http_log.snapshot(max_rows);
            ControlResponse::ok(
                method,
                serde_json::to_value(snap).unwrap_or_else(|_| serde_json::json!({})),
            )
        }
        ControlRequest::ClearHttpTraffic => {
            state.http_log.clear();
            ControlResponse::ok(method, serde_json::json!({ "cleared": true }))
        }
        ControlRequest::ListAccounts => match state.userdata.list_users(200) {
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
        },
        ControlRequest::CreateAccount { transfer_password } => {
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
            let locale = state.locales.get(None);
            let cfg = state.config.read().clone();
            match state.userdata.create_new_account(&locale, &cfg, None, &pw) {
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
            let uid = user_id as i32;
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
            match state.userdata.set_password(uid, &code) {
                Ok(()) => ControlResponse::ok(
                    method,
                    serde_json::json!({
                        "user_id": uid,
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
            let actor = format!("remote:{}", client.id);
            let uid = user_id as i32;
            let res = if banned {
                let why = reason
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("Suspended via encrypted mobile client");
                state
                    .userdata
                    .ban_account(uid, "full", 0, 0, "Account Suspended", why, None, &actor)
                    .map(|_| serde_json::json!({ "user_id": uid, "banned": true }))
            } else {
                let why = reason
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("Unbanned via encrypted mobile client");
                state
                    .userdata
                    .unban_account(uid, &actor, why)
                    .map(|revoked| serde_json::json!({ "user_id": uid, "banned": false, "revoked": revoked }))
            };
            match res {
                Ok(data) => ControlResponse::ok(method, data),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::KickAccountSession { user_id, reason } => {
            let actor = format!("remote:{}", client.id);
            let why = reason
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("Session kicked via encrypted mobile client");
            match state
                .userdata
                .kick_account_session(user_id as i32, &actor, why)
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
            match state.userdata.add_present(user_id as i32, content, msg, 30) {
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
        ControlRequest::ListNotices => match state.userdata.list_in_game_notices() {
            Ok(notices) => ControlResponse::ok(
                method,
                serde_json::json!({
                    "count": notices.len(),
                    "notices": notices,
                }),
            ),
            Err(err) => ControlResponse::err(method, err.to_string()),
        },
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
            match state.userdata.create_in_game_notice(&input) {
                Ok(rec) => ControlResponse::ok(
                    method,
                    serde_json::to_value(rec).unwrap_or_else(|_| serde_json::json!({})),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::ToggleNotice { notice_id, enabled } => {
            let nid = notice_id as i32;
            match state.userdata.get_in_game_notice(nid) {
                Ok(Some(existing)) => {
                    let input = InGameNoticeInput {
                        category: existing.category,
                        show_in_new: enabled,
                        is_new: existing.is_new,
                        is_pinned: existing.is_pinned,
                        title: existing.title,
                        detail_text: existing.detail_text,
                        published_at: Some(existing.published_at),
                    };
                    match state.userdata.update_in_game_notice(nid, &input) {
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
                Ok(None) => ControlResponse::err(method, format!("notice #{} not found", nid)),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::DeleteNotice { notice_id } => {
            match state.userdata.delete_in_game_notice(notice_id as i32) {
                Ok(deleted) => ControlResponse::ok(
                    method,
                    serde_json::json!({ "notice_id": notice_id, "deleted": deleted }),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::ListEvents => {
            let active = state.userdata.get_active_event().ok().flatten();
            let banners = state
                .userdata
                .list_custom_gacha_banners()
                .unwrap_or_default();
            let locale = state.locales.get(Some("en"));
            let catalog = locale.serverdata.events.ordered_summaries(
                &locale.language,
                &locale.dictionary,
                &locale.masterdata,
            );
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
        ControlRequest::StartEvent {
            event_id,
            duration_days,
            duration_preset,
        } => {
            let locale = state.locales.get(Some("en"));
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
            let cfg = ActiveEventConfig::start_now(event_id, event_type, live_secs, result_secs);
            let name =
                locale
                    .serverdata
                    .events
                    .event_name(event_id, &locale.language, &locale.dictionary);
            match state.userdata.set_active_event(&cfg) {
                Ok(()) => ControlResponse::ok(
                    method,
                    serde_json::json!({
                        "event_id": event_id,
                        "name": name,
                        "duration_days": live_secs as f64 / 86_400.0,
                        "active_event": cfg,
                    }),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::StopEvent => match state.userdata.clear_active_event() {
            Ok(()) => ControlResponse::ok(method, serde_json::json!({ "stopped": true })),
            Err(err) => ControlResponse::err(method, err.to_string()),
        },
        ControlRequest::ToggleGachaBanner {
            gacha_master_id,
            enabled,
        } => match state
            .userdata
            .toggle_custom_gacha_banner(gacha_master_id, enabled)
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
        ControlRequest::ListBackups => match list_workspace_backups(&state.paths.backup_dir) {
            Ok(backups) => ControlResponse::ok(
                method,
                serde_json::json!({
                    "count": backups.len(),
                    "backups": backups,
                }),
            ),
            Err(err) => ControlResponse::err(method, err.to_string()),
        },
        ControlRequest::CreateBackup { label } => {
            match create_workspace_backup(&state.paths, label.as_deref(), state.region_init_mode) {
                Ok(manifest) => ControlResponse::ok(
                    method,
                    serde_json::to_value(manifest).unwrap_or_else(|_| serde_json::json!({})),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::ListCrashReports { limit } => {
            let max = limit.unwrap_or(50).clamp(1, 200) as i64;
            match state.userdata.list_crash_reports(max) {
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
        ControlRequest::PurgeCrashReports => match state.userdata.purge_all_crash_reports() {
            Ok((count, _files)) => {
                ControlResponse::ok(method, serde_json::json!({ "purged": count }))
            }
            Err(err) => ControlResponse::err(method, err.to_string()),
        },
        ControlRequest::GetServerConfig => {
            let cfg = state.config.read().clone();
            ControlResponse::ok(
                method,
                serde_json::json!({
                    "server_address": cfg.server_address,
                    "control_rpc_address": cfg.control_rpc_address,
                    "web_admin_enabled": cfg.web_admin_enabled,
                    "cdn_server": cfg.cdn_server,
                    "cdn_partial_file_capability": cfg.cdn_partial_file_capability,
                    "local_cdn_path": cfg.local_cdn_path,
                    "cdn_fallback_enabled": cfg.cdn_fallback_enabled,
                    "cdn_fallback_url": cfg.cdn_fallback_url,
                    "default_cdn_url": idolfestive_core::DEFAULT_CDN_URL,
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
            let mut current = state.config.write();
            let mut cfg = current.clone();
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
            if let Err(err) = cfg.save(&state.paths.config_json) {
                return ControlResponse::err(method, err.to_string());
            }
            *current = cfg;
            let cfg = &*current;
            ControlResponse::ok(
                method,
                serde_json::json!({
                    "saved": true,
                    "cdn_server": cfg.cdn_server,
                    "local_cdn_path": cfg.local_cdn_path,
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
            )
        }
        ControlRequest::GetAccountDetail { user_id } => {
            match account_detail_json(&state.userdata, user_id as i32) {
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
            let locale = state.locales.get(None);
            match apply_account_profile_update(
                &state.userdata,
                user_id as i32,
                &patch,
                Some(&locale.masterdata.user_ranks),
            ) {
                Ok(data) => ControlResponse::ok(method, data),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::RefillAccountStamina { user_id } => {
            let uid = user_id as i32;
            let res = (|| -> Result<serde_json::Value> {
                let Some((mut model, panels)) = state.userdata.load_user_model(uid)? else {
                    bail!("account #{} not found", uid);
                };
                let now = Utc::now().timestamp();
                model.user_status.live_point_full_at = now;
                model.user_status.activity_point_count =
                    model.user_status.activity_point_count.max(3);
                state.userdata.save_user_model(uid, &model, &panels)?;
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
        } => match state.userdata.remove_presents(user_id as i32, &present_ids) {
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
            let res = match user_id {
                Some(uid) => state
                    .userdata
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
                None => state
                    .userdata
                    .list_recent_billing_receipts(query.as_deref(), max),
            };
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
            let is_auto = auto_renew.unwrap_or_else(|| {
                state.config.read().subscription_mode == SubscriptionMode::FreeAuto
            });
            let res = if months <= 0 {
                state.userdata.revoke_user_subscription(uid).map(|summary| {
                    serde_json::json!({
                        "user_id": uid,
                        "revoked": true,
                        "subscription": summary,
                    })
                })
            } else {
                state
                    .userdata
                    .set_user_subscription_months(uid, months, is_auto)
                    .map(|summary| {
                        serde_json::json!({
                            "user_id": uid,
                            "revoked": false,
                            "subscription": summary,
                        })
                    })
            };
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
            let uid = user_id as i32;
            let locale = state.locales.get(None);
            let is_auto = state.config.read().subscription_mode == SubscriptionMode::FreeAuto;
            match state.userdata.grant_or_extend_subscription(
                &locale,
                uid,
                months.max(1),
                is_auto,
                deliver_veteran_bonuses.unwrap_or(true),
            ) {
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
            let actor = format!("remote:{}", client.id);
            match state.userdata.ban_account(
                uid,
                effective_kind,
                ctype,
                cscene,
                title.as_deref().unwrap_or(""),
                reason.as_deref().unwrap_or(""),
                duration_secs,
                &actor,
            ) {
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
            match state.userdata.mark_caution_read(user_id as i32, ban_id) {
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
            let actor = format!("remote:{}", client.id);
            match state.userdata.ban_identifier(
                &target_type,
                &target_value,
                title.as_deref().unwrap_or(""),
                reason.as_deref().unwrap_or(""),
                duration_secs,
                &actor,
                allow_loopback,
            ) {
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
            let actor = format!("remote:{}", client.id);
            match state.userdata.unban_identifier(id, &actor) {
                Ok(unbanned) => ControlResponse::ok(
                    method,
                    serde_json::json!({ "id": id, "unbanned": unbanned }),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::ListIdentifierBans { active_only, limit } => {
            let max = limit.unwrap_or(100).clamp(1, 500) as i64;
            match state.userdata.list_identifier_bans(active_only, max) {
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
                let Some(export) = state.userdata.export_account_json(uid)? else {
                    bail!("account #{} not found", uid);
                };
                let target = state.paths.backup_dir.join(format!("export_{}.json", uid));
                std::fs::create_dir_all(&state.paths.backup_dir)?;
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
            match state.userdata.delete_account(user_id as i32) {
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
            let res = (|| -> Result<serde_json::Value> {
                let Some(existing) = state.userdata.get_in_game_notice(nid)? else {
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
                let updated = state.userdata.update_in_game_notice(nid, &input)?;
                Ok(serde_json::to_value(updated).unwrap_or_else(|_| serde_json::json!({})))
            })();
            match res {
                Ok(data) => ControlResponse::ok(method, data),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::GetNoticeProfile => match state.userdata.get_notice_profile() {
            Ok(profile) => ControlResponse::ok(
                method,
                serde_json::json!({
                    "profile": profile,
                    "badge_label": profile.badge_label(),
                    "effective_notice": profile.to_in_game_notice(),
                }),
            ),
            Err(err) => ControlResponse::err(method, err.to_string()),
        },
        ControlRequest::UpdateNoticeProfile {
            group_name,
            rules_text,
            community_text,
            show_rules_notice,
        } => {
            match state.userdata.save_notice_profile(
                &group_name,
                &rules_text,
                &community_text,
                show_rules_notice,
            ) {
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
            }
        }
        ControlRequest::GetDailyTheater { lang } => {
            let requested_lang = lang
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_else(|| {
                    let default_lang = state.locales.default_language.clone();
                    if default_lang.is_empty() {
                        "en".to_string()
                    } else {
                        default_lang
                    }
                });
            let mut languages: Vec<String> = state.locales.locales.keys().cloned().collect();
            languages.sort();
            if languages.is_empty() {
                languages = vec![
                    "en".to_string(),
                    "ja".to_string(),
                    "ko".to_string(),
                    "zh".to_string(),
                ];
            }
            let store = &state.locales.custom_daily_theater;
            let res = (|| -> Result<serde_json::Value> {
                let locale = state.locales.get(Some(&requested_lang));
                let settings = store.get_settings()?;
                let skits = store.list_skits()?;
                let merged = store.merged_archive(&locale.serverdata, &requested_lang);
                let archive: Vec<serde_json::Value> = merged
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
                let official_count = locale
                    .serverdata
                    .daily_theaters
                    .get(&requested_lang)
                    .or_else(|| locale.serverdata.daily_theaters.get("en"))
                    .map_or(0, |m| m.len());
                let now = Utc::now().timestamp();
                let today = store.resolve_today_skit(&locale.serverdata, &requested_lang, now);
                Ok(serde_json::json!({
                    "lang": requested_lang,
                    "available_languages": languages,
                    "official_available": true,
                    "settings": settings,
                    "custom_skits": skits,
                    "custom_count": skits.len(),
                    "official_count": official_count,
                    "archive_count": archive.len(),
                    "archive": archive,
                    "today": today,
                    "now": now,
                    "speakers": idolfestive_gamedata::DAILY_THEATER_SPEAKERS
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
            let mode = DailyTheaterDisplayMode::parse_lossy(&mode);
            match state.locales.custom_daily_theater.save_settings(
                mode,
                pinned_id,
                prefer_custom_latest,
                include_official,
            ) {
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
            let input = CustomDailyTheaterInput {
                lang,
                year,
                month,
                day,
                title,
                detail_text,
                enabled,
            };
            match state.locales.custom_daily_theater.create_skit(&input) {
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
            let input = CustomDailyTheaterInput {
                lang,
                year,
                month,
                day,
                title,
                detail_text,
                enabled,
            };
            match state.locales.custom_daily_theater.update_skit(id, &input) {
                Ok(skit) => {
                    ControlResponse::ok(method, serde_json::json!({ "saved": true, "skit": skit }))
                }
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::DeleteDailyTheaterSkit { id } => {
            match state.locales.custom_daily_theater.delete_skit(id) {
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
            let res = (|| -> Result<serde_json::Value> {
                let entries =
                    state
                        .userdata
                        .list_event_leaderboard(event_id, sort_by_voltage, max)?;
                let participants = state
                    .userdata
                    .count_event_participants(event_id)
                    .unwrap_or(0);
                let locale = state.locales.get(None);
                let event_name = locale.serverdata.events.event_name(
                    event_id,
                    &locale.language,
                    &locale.dictionary,
                );
                Ok(serde_json::json!({
                    "event_id": event_id,
                    "event_name": event_name,
                    "sort_by_voltage": sort_by_voltage,
                    "limit": max,
                    "participant_count": participants,
                    "count": entries.len(),
                    "entries": entries,
                }))
            })();
            match res {
                Ok(data) => ControlResponse::ok(method, data),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::ResetEventProgress { event_id } => {
            match state.userdata.reset_event_progress(event_id) {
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
            let locale = state.locales.get(None);
            match state
                .userdata
                .distribute_active_event_ranking_rewards(&locale, force_if_live)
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
            let res = (|| -> Result<serde_json::Value> {
                let Some(mut active) = state.userdata.get_active_event()? else {
                    bail!("No active event to modify");
                };
                active.enable_event_gacha = enabled;
                state.userdata.set_active_event(&active)?;
                Ok(serde_json::json!({
                    "event_id": active.event_id,
                    "enable_event_gacha": enabled,
                    "changed": true,
                }))
            })();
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
                let saved = state.userdata.upsert_custom_gacha_banner(banner)?;
                Ok(serde_json::json!({ "saved": true, "banner": saved }))
            })();
            match res {
                Ok(data) => ControlResponse::ok(method, data),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::DeleteGachaBanner { gacha_master_id } => {
            match state.userdata.delete_custom_gacha_banner(gacha_master_id) {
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
            match verify_workspace_backup(&state.paths.backup_dir, &snapshot_id) {
                Ok(report) => ControlResponse::ok(
                    method,
                    serde_json::to_value(report).unwrap_or_else(|_| serde_json::json!({})),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::RestoreBackup { snapshot_id } => {
            match restore_workspace_backup(&state.paths, &snapshot_id) {
                Ok(report) => {
                    let mut value =
                        serde_json::to_value(report).unwrap_or_else(|_| serde_json::json!({}));
                    if let Some(obj) = value.as_object_mut() {
                        obj.insert("restored".to_string(), serde_json::json!(true));
                        obj.insert(
                            "note".to_string(),
                            serde_json::json!(
                                "Restart the server to reload the restored configuration and game data."
                            ),
                        );
                    }
                    ControlResponse::ok(method, value)
                }
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::DeleteBackup { snapshot_id } => {
            match delete_workspace_backup(&state.paths.backup_dir, &snapshot_id) {
                Ok(()) => ControlResponse::ok(
                    method,
                    serde_json::json!({ "snapshot_id": snapshot_id, "deleted": true }),
                ),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::GetCrashReport { id } => {
            let res = (|| -> Result<serde_json::Value> {
                let Some(report) = state.userdata.get_crash_report(id)? else {
                    bail!("crash report #{} not found", id);
                };
                let inspection = inspect_crash_payload(
                    &state.paths.workspace_root,
                    &report,
                    DEFAULT_CRASH_PREVIEW_MAX_BYTES,
                );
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
            })();
            match res {
                Ok(data) => ControlResponse::ok(method, data),
                Err(err) => ControlResponse::err(method, err.to_string()),
            }
        }
        ControlRequest::DeleteCrashReport { id } => match state.userdata.delete_crash_report(id) {
            Ok(removed_rel) => {
                let mut file_removed = false;
                if let Some(rel) = removed_rel.as_deref()
                    && let Some(full) =
                        resolve_safe_crash_payload_path(&state.paths.workspace_root, rel)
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
        },
        ControlRequest::GetCatalogSummary => ControlResponse::ok(
            method,
            build_catalog_summary_json(&state.locales, Some(&state.asset_index)),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn ip_abuse_guard_blocks_after_threshold() {
        let mut guard = IpAbuseGuard::default();
        let ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 42));
        for _ in 0..MAX_FAILURES_PER_IP_WINDOW {
            assert!(!guard.is_blocked(ip));
            guard.record_failure(ip);
        }
        assert!(guard.is_blocked(ip));
        let other = IpAddr::V4(Ipv4Addr::new(198, 51, 100, 7));
        assert!(!guard.is_blocked(other));
    }

    #[test]
    fn all_parity_control_request_json_variants_deserialize() {
        let samples = [
            r#"{"method":"ping"}"#,
            r#"{"method":"get_status"}"#,
            r#"{"method":"get_offline_readiness"}"#,
            r#"{"method":"get_public_key"}"#,
            r#"{"method":"get_logs","limit":50}"#,
            r#"{"method":"get_http_traffic","limit":50}"#,
            r#"{"method":"clear_http_traffic"}"#,
            r#"{"method":"list_accounts"}"#,
            r#"{"method":"get_account_detail","user_id":1001}"#,
            r#"{"method":"get_notice_profile"}"#,
            r#"{"method":"get_daily_theater","lang":"en"}"#,
            r#"{"method":"save_daily_theater_settings","mode":"latest","prefer_custom_latest":true,"include_official":true}"#,
            r#"{"method":"list_events"}"#,
            r#"{"method":"start_event","event_id":10001,"duration_preset":"7d"}"#,
            r#"{"method":"get_event_leaderboard","event_id":10001,"sort_by_voltage":false,"limit":50}"#,
            r#"{"method":"distribute_event_rewards","force_if_live":false}"#,
            r#"{"method":"toggle_active_event_gacha","enabled":true}"#,
            r#"{"method":"get_catalog_summary"}"#,
            r#"{"method":"list_identifier_bans","active_only":false,"limit":50}"#,
            r#"{"method":"list_billing_receipts","limit":50}"#,
            r#"{"method":"verify_backup","snapshot_id":"snap_1"}"#,
            r#"{"method":"get_crash_report","id":1}"#,
            r#"{"method":"get_server_config"}"#,
            r#"{"method":"update_server_config","cdn_server":"idolfestive","cdn_fallback_enabled":false}"#,
        ];
        for raw in samples {
            let parsed: ControlRequest = serde_json::from_str(raw)
                .unwrap_or_else(|e| panic!("failed to parse {}: {}", raw, e));
            assert!(!parsed.method_name().is_empty());
        }
    }
}
