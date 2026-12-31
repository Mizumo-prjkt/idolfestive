use crate::web_auth::constant_time_eq;
use anyhow::{Context, Result, bail};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE_NO_PAD};
use chrono::Utc;
use parking_lot::Mutex;
use rand::RngCore as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const NOISE_PATTERN: &str = "Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s";
pub const CONTROL_IDENTITY_FILE: &str = "control_identity.json";
pub const AUTHORIZED_CLIENTS_FILE: &str = "authorized_clients.json";
pub const PUBKEY_PREFIX: &str = "idolfestive-pub-v1:";
pub const PAIR_BLOB_PREFIX: &str = "idolfestive-pair-v1:";

/// Strict cap on Noise message 1 size to prevent memory abuse by scanners.
pub const MAX_HANDSHAKE_MSG1_LEN: usize = 256;
pub const MAX_HANDSHAKE_MSG2_LEN: usize = 256;
/// Maximum allowed clock drift (+/- seconds) on handshake message 1 timestamp.
pub const HANDSHAKE_TIMESTAMP_WINDOW_SECS: i64 = 300;
/// Replay-cache window for seen handshake message 1 digests.
pub const REPLAY_CACHE_TTL_SECS: u64 = 300;
pub const REPLAY_CACHE_MAX_ENTRIES: usize = 4096;

/// Max plaintext bytes per Noise transport frame (65535 - 16 tag - 1 flag byte = 65518; keep headroom).
pub const MAX_NOISE_CHUNK_PLAINTEXT: usize = 65000;
/// Max reassembled RPC payload (4 MiB).
pub const MAX_RPC_PAYLOAD_BYTES: usize = 4 * 1024 * 1024;

const HANDSHAKE_ACK_MAGIC: &[u8; 8] = b"ELCH-OK\0";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlScope {
    ReadOnly,
    Admin,
}

impl ControlScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::Admin => "admin",
        }
    }

    pub fn allows_admin(self) -> bool {
        matches!(self, Self::Admin)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ControlIdentity {
    pub public_key: String,
    pub private_key_b64: String,
    pub fingerprint: String,
    pub created_at: String,
}

impl ControlIdentity {
    pub fn generate() -> Result<Self> {
        let params: snow::params::NoiseParams = NOISE_PATTERN
            .parse()
            .context("invalid Noise pattern constant")?;
        let kp = snow::Builder::new(params)
            .generate_keypair()
            .context("failed generating Curve25519 keypair")?;
        if kp.private.len() != 32 || kp.public.len() != 32 {
            bail!("unexpected Curve25519 key length");
        }
        let public_key = encode_public_key(&kp.public);
        let fingerprint = public_key_fingerprint(&kp.public);
        let private_key_b64 = STANDARD_NO_PAD.encode(&kp.private);
        Ok(Self {
            public_key,
            private_key_b64,
            fingerprint,
            created_at: Utc::now().to_rfc3339(),
        })
    }

    pub fn private_key_bytes(&self) -> Result<[u8; 32]> {
        let raw = STANDARD_NO_PAD
            .decode(self.private_key_b64.trim())
            .context("invalid base64 private key")?;
        let arr: [u8; 32] = raw
            .try_into()
            .map_err(|_| anyhow::anyhow!("private key must be 32 bytes"))?;
        Ok(arr)
    }

    pub fn public_key_bytes(&self) -> Result<[u8; 32]> {
        decode_public_key(&self.public_key)
    }

    pub fn load_or_create(path: &Path) -> Result<Self> {
        if path.is_file() {
            let raw = fs::read_to_string(path)
                .with_context(|| format!("failed reading {}", path.display()))?;
            let id: Self = serde_json::from_str(&raw)
                .with_context(|| format!("invalid JSON in {}", path.display()))?;
            let _ = id.private_key_bytes()?;
            let _ = id.public_key_bytes()?;
            return Ok(id);
        }
        let id = Self::generate()?;
        write_secret_json(path, &id)?;
        Ok(id)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthorizedClient {
    pub id: String,
    pub name: String,
    pub public_key: String,
    pub fingerprint: String,
    pub psk_b64: String,
    pub scope: ControlScope,
    pub created_at: String,
    #[serde(default)]
    pub last_seen_at: Option<String>,
    #[serde(default)]
    pub revoked: bool,
}

impl AuthorizedClient {
    pub fn public_key_bytes(&self) -> Result<[u8; 32]> {
        decode_public_key(&self.public_key)
    }

    pub fn psk_bytes(&self) -> Result<[u8; 32]> {
        let raw = STANDARD_NO_PAD
            .decode(self.psk_b64.trim())
            .context("invalid base64 PSK")?;
        let arr: [u8; 32] = raw
            .try_into()
            .map_err(|_| anyhow::anyhow!("PSK must be 32 bytes"))?;
        Ok(arr)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AuthorizedClientsStore {
    #[serde(default)]
    pub clients: Vec<AuthorizedClient>,
}

impl AuthorizedClientsStore {
    pub fn load(path: &Path) -> Result<Self> {
        if !path.is_file() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed reading {}", path.display()))?;
        let store: Self = serde_json::from_str(&raw)
            .with_context(|| format!("invalid JSON in {}", path.display()))?;
        Ok(store)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        write_secret_json(path, self)
    }

    pub fn active_count(&self) -> usize {
        self.clients.iter().filter(|c| !c.revoked).count()
    }

    /// Registers (or replaces a revoked entry for) an authorized mobile client, generating a fresh
    /// 256-bit Pre-Shared Key and returning the created entry.
    pub fn authorize_client(
        &mut self,
        name: &str,
        public_key_str: &str,
        scope: ControlScope,
    ) -> Result<AuthorizedClient> {
        let pub_bytes = decode_public_key(public_key_str)?;
        let normalized_pub = encode_public_key(&pub_bytes);
        let fingerprint = public_key_fingerprint(&pub_bytes);

        let clean_name = name.trim();
        if clean_name.is_empty() {
            bail!("client name cannot be empty");
        }

        if self
            .clients
            .iter()
            .any(|c| !c.revoked && c.public_key == normalized_pub)
        {
            bail!("this client public key is already authorized");
        }

        let mut psk = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut psk);

        let mut id_bytes = [0u8; 6];
        rand::thread_rng().fill_bytes(&mut id_bytes);
        let id = format!("cli_{}", hex::encode(id_bytes));

        let entry = AuthorizedClient {
            id,
            name: clean_name.to_string(),
            public_key: normalized_pub,
            fingerprint,
            psk_b64: STANDARD_NO_PAD.encode(psk),
            scope,
            created_at: Utc::now().to_rfc3339(),
            last_seen_at: None,
            revoked: false,
        };
        self.clients.push(entry.clone());
        Ok(entry)
    }

    /// Constant-time lookup of an active (non-revoked) authorized client by raw 32-byte public key.
    pub fn find_active_by_pubkey(&self, candidate: &[u8]) -> Option<AuthorizedClient> {
        if candidate.len() != 32 {
            return None;
        }
        let mut matched: Option<AuthorizedClient> = None;
        for client in &self.clients {
            if client.revoked {
                continue;
            }
            if let Ok(pk) = client.public_key_bytes()
                && constant_time_eq(&pk, candidate)
            {
                matched = Some(client.clone());
            }
        }
        matched
    }

    pub fn revoke(&mut self, client_id: &str) -> bool {
        if let Some(c) = self.clients.iter_mut().find(|c| c.id == client_id) {
            c.revoked = true;
            true
        } else {
            false
        }
    }

    pub fn remove(&mut self, client_id: &str) -> bool {
        let before = self.clients.len();
        self.clients.retain(|c| c.id != client_id);
        self.clients.len() != before
    }

    pub fn touch_last_seen(&mut self, client_id: &str) {
        if let Some(c) = self.clients.iter_mut().find(|c| c.id == client_id) {
            c.last_seen_at = Some(Utc::now().to_rfc3339());
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairingBlob {
    pub v: u8,
    pub label: String,
    pub host: String,
    pub port: u16,
    pub server_pubkey: String,
    pub psk_b64: String,
}

impl PairingBlob {
    pub fn new(
        label: impl Into<String>,
        host: impl Into<String>,
        port: u16,
        server_pubkey: &str,
        psk_b64: &str,
    ) -> Result<Self> {
        let pk_bytes = decode_public_key(server_pubkey)?;
        let psk_raw = STANDARD_NO_PAD
            .decode(psk_b64.trim())
            .context("invalid PSK base64")?;
        if psk_raw.len() != 32 {
            bail!("PSK must be 32 bytes");
        }
        let host_string = host.into();
        let host_clean = host_string.trim();
        if host_clean.is_empty() || port == 0 {
            bail!("host and non-zero port are required");
        }
        Ok(Self {
            v: 1,
            label: label.into(),
            host: host_clean.to_string(),
            port,
            server_pubkey: encode_public_key(&pk_bytes),
            psk_b64: psk_b64.trim().to_string(),
        })
    }

    pub fn encode(&self) -> Result<String> {
        let json = serde_json::to_vec(self)?;
        Ok(format!("{}{}", PAIR_BLOB_PREFIX, URL_SAFE_NO_PAD.encode(json)))
    }

    pub fn decode(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        let payload = trimmed
            .strip_prefix(PAIR_BLOB_PREFIX)
            .ok_or_else(|| anyhow::anyhow!("pairing string must start with '{}'", PAIR_BLOB_PREFIX))?;
        let bytes = URL_SAFE_NO_PAD
            .decode(payload)
            .context("invalid base64url encoding in pairing blob")?;
        let blob: Self = serde_json::from_slice(&bytes)
            .context("invalid JSON inside pairing blob")?;
        if blob.v != 1 {
            bail!("unsupported pairing blob version {}", blob.v);
        }
        let _ = decode_public_key(&blob.server_pubkey)?;
        let _ = blob.psk_bytes()?;
        if blob.host.trim().is_empty() || blob.port == 0 {
            bail!("pairing blob missing host or port");
        }
        Ok(blob)
    }

    pub fn server_pubkey_bytes(&self) -> Result<[u8; 32]> {
        decode_public_key(&self.server_pubkey)
    }

    pub fn server_fingerprint(&self) -> Result<String> {
        Ok(public_key_fingerprint(&self.server_pubkey_bytes()?))
    }

    pub fn psk_bytes(&self) -> Result<[u8; 32]> {
        let raw = STANDARD_NO_PAD
            .decode(self.psk_b64.trim())
            .context("invalid PSK in pairing blob")?;
        let arr: [u8; 32] = raw
            .try_into()
            .map_err(|_| anyhow::anyhow!("PSK in pairing blob must be 32 bytes"))?;
        Ok(arr)
    }
}

pub fn encode_public_key(bytes: &[u8]) -> String {
    format!("{}{}", PUBKEY_PREFIX, STANDARD_NO_PAD.encode(bytes))
}

pub fn decode_public_key(raw: &str) -> Result<[u8; 32]> {
    let trimmed = raw.trim();
    let b64 = trimmed
        .strip_prefix(PUBKEY_PREFIX)
        .ok_or_else(|| anyhow::anyhow!("public key must start with '{}'", PUBKEY_PREFIX))?;
    let bytes = STANDARD_NO_PAD
        .decode(b64)
        .context("invalid base64 in public key")?;
    let arr: [u8; 32] = bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("public key must be exactly 32 bytes"))?;
    Ok(arr)
}

pub fn public_key_fingerprint(pubkey_bytes: &[u8]) -> String {
    let digest = Sha256::digest(pubkey_bytes);
    digest[..12]
        .iter()
        .map(|b| format!("{:02X}", b))
        .collect::<Vec<_>>()
        .join(":")
}

pub fn control_identity_path(workspace_root: &Path) -> PathBuf {
    workspace_root.join(CONTROL_IDENTITY_FILE)
}

pub fn authorized_clients_path(workspace_root: &Path) -> PathBuf {
    workspace_root.join(AUTHORIZED_CLIENTS_FILE)
}

fn write_secret_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let serialized = serde_json::to_string_pretty(value)?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, format!("{}\n", serialized))
        .with_context(|| format!("failed writing {}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, path)
        .with_context(|| format!("failed committing {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// Bounded in-memory replay cache preventing Noise msg1 replay within `REPLAY_CACHE_TTL_SECS`.
pub struct ReplayCache {
    seen: Mutex<ReplayCacheInner>,
}

struct ReplayCacheInner {
    map: HashMap<[u8; 32], Instant>,
    order: VecDeque<([u8; 32], Instant)>,
}

impl Default for ReplayCache {
    fn default() -> Self {
        Self::new()
    }
}

impl ReplayCache {
    pub fn new() -> Self {
        Self {
            seen: Mutex::new(ReplayCacheInner {
                map: HashMap::new(),
                order: VecDeque::new(),
            }),
        }
    }

    /// Returns `true` if `digest` is fresh and recorded, or `false` if it was already seen.
    pub fn check_and_insert(&self, msg1_bytes: &[u8]) -> bool {
        let digest: [u8; 32] = Sha256::digest(msg1_bytes).into();
        let now = Instant::now();
        let ttl = Duration::from_secs(REPLAY_CACHE_TTL_SECS);
        let mut guard = self.seen.lock();

        while let Some((old_key, old_ts)) = guard.order.front().copied() {
            if now.duration_since(old_ts) > ttl || guard.map.len() >= REPLAY_CACHE_MAX_ENTRIES {
                guard.order.pop_front();
                if guard.map.get(&old_key).copied() == Some(old_ts) {
                    guard.map.remove(&old_key);
                }
            } else {
                break;
            }
        }

        if let Some(prev) = guard.map.get(&digest).copied()
            && now.duration_since(prev) <= ttl
        {
            return false;
        }

        guard.map.insert(digest, now);
        guard.order.push_back((digest, now));
        true
    }
}

/// Server-side silent-drop Noise_IKpsk2 handshake processor.
/// Returns `Ok((TransportState, AuthorizedClient, msg2_bytes))` ONLY if msg1 decrypts,
/// belongs to an active authorized client, passes timestamp check, and is not a replay.
/// Any error means the caller MUST send 0 bytes and drop the socket immediately.
pub fn server_process_noise_msg1(
    server_priv: &[u8; 32],
    clients: &AuthorizedClientsStore,
    replay_cache: &ReplayCache,
    msg1: &[u8],
) -> Result<(snow::TransportState, AuthorizedClient, Vec<u8>)> {
    if msg1.is_empty() || msg1.len() > MAX_HANDSHAKE_MSG1_LEN {
        bail!("invalid msg1 length");
    }

    let params: snow::params::NoiseParams = NOISE_PATTERN.parse()?;
    let mut responder = snow::Builder::new(params)
        .local_private_key(server_priv)
        .build_responder()?;

    let mut payload = [0u8; 64];
    let payload_len = responder
        .read_message(msg1, &mut payload)
        .context("Noise msg1 authentication failed")?;

    if payload_len != 16 {
        bail!("unexpected msg1 payload size");
    }

    let remote_static = responder
        .get_remote_static()
        .ok_or_else(|| anyhow::anyhow!("missing remote static key"))?;

    let client = clients
        .find_active_by_pubkey(remote_static)
        .ok_or_else(|| anyhow::anyhow!("unauthorized client key"))?;

    let ts_secs = i64::from_be_bytes(payload[0..8].try_into().unwrap());
    let now_secs = Utc::now().timestamp();
    if (now_secs - ts_secs).abs() > HANDSHAKE_TIMESTAMP_WINDOW_SECS {
        bail!("handshake timestamp outside allowed window");
    }

    if !replay_cache.check_and_insert(msg1) {
        bail!("replayed handshake message 1");
    }

    let psk = client.psk_bytes()?;
    responder.set_psk(2, &psk)?;

    let mut msg2 = vec![0u8; MAX_HANDSHAKE_MSG2_LEN];
    let msg2_len = responder.write_message(HANDSHAKE_ACK_MAGIC, &mut msg2)?;
    msg2.truncate(msg2_len);

    let transport = responder.into_transport_mode()?;
    Ok((transport, client, msg2))
}

/// Typed JSON-RPC requests sent over the encrypted Noise_IKpsk2 channel.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum ControlRequest {
    Ping,
    GetStatus,
    GetOfflineReadiness,
    GetPublicKey,
    GetLogs {
        #[serde(default)]
        limit: Option<usize>,
    },
    GetHttpTraffic {
        #[serde(default)]
        limit: Option<usize>,
    },
    ClearHttpTraffic,
    ListAccounts,
    CreateAccount {
        #[serde(default)]
        transfer_password: Option<String>,
    },
    SetTransferCode {
        user_id: i64,
        #[serde(default)]
        transfer_password: Option<String>,
    },
    SetAccountBan {
        user_id: i64,
        banned: bool,
        #[serde(default)]
        reason: Option<String>,
    },
    KickAccountSession {
        user_id: i64,
        #[serde(default)]
        reason: Option<String>,
    },
    AddPresent {
        user_id: i64,
        content_type: i32,
        content_id: i32,
        amount: i32,
        #[serde(default)]
        title: Option<String>,
    },
    ListNotices,
    CreateNotice {
        #[serde(default = "default_notice_category")]
        category: i32,
        title: String,
        detail_text: String,
        #[serde(default)]
        is_pinned: bool,
    },
    ToggleNotice {
        notice_id: i64,
        enabled: bool,
    },
    DeleteNotice {
        notice_id: i64,
    },
    ListEvents,
    StartEvent {
        event_id: i32,
        #[serde(default)]
        duration_days: Option<i64>,
        #[serde(default)]
        duration_preset: Option<String>,
    },
    StopEvent,
    ToggleGachaBanner {
        gacha_master_id: i32,
        enabled: bool,
    },
    ListBackups,
    CreateBackup {
        #[serde(default)]
        label: Option<String>,
    },
    ListCrashReports {
        #[serde(default)]
        limit: Option<usize>,
    },
    PurgeCrashReports,
    GetServerConfig,
    UpdateServerConfig {
        #[serde(default)]
        cdn_server: Option<String>,
        #[serde(default)]
        cdn_partial_file_capability: Option<String>,
        #[serde(default)]
        local_cdn_path: Option<String>,
        #[serde(default)]
        cdn_fallback_enabled: Option<bool>,
        #[serde(default)]
        cdn_fallback_url: Option<String>,
        #[serde(default)]
        tap_bond_gain: Option<i32>,
        #[serde(default)]
        mission_multiplier: Option<i32>,
        #[serde(default)]
        tutorial: Option<bool>,
        #[serde(default)]
        subscription_mode: Option<String>,
        #[serde(default)]
        telemetry_mode: Option<String>,
        #[serde(default)]
        server_notice_enabled: Option<bool>,
        #[serde(default)]
        server_notice_version: Option<i32>,
        #[serde(default)]
        server_notice_title: Option<String>,
        #[serde(default)]
        server_notice_message: Option<String>,
        #[serde(default)]
        timezone: Option<String>,
        #[serde(default)]
        maintenance_url: Option<String>,
        #[serde(default)]
        subscription_gold_price: Option<i32>,
        #[serde(default)]
        subscription_coin_price: Option<i32>,
        #[serde(default)]
        crash_retention_days: Option<i32>,
        #[serde(default)]
        resource_config_type: Option<String>,
        #[serde(default)]
        auto_judge_type: Option<i32>,
    },
    // --- Account detail & management parity ---
    GetAccountDetail {
        user_id: i64,
    },
    UpdateAccountProfile {
        user_id: i64,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        nickname: Option<String>,
        #[serde(default)]
        message: Option<String>,
        #[serde(default)]
        rank: Option<i32>,
        #[serde(default)]
        free_sns_coin: Option<i32>,
        #[serde(default)]
        game_money: Option<i32>,
        #[serde(default)]
        card_exp: Option<i32>,
        #[serde(default)]
        subscription_coin: Option<i32>,
        #[serde(default)]
        live_point_broken: Option<i32>,
        #[serde(default)]
        activity_point_count: Option<i32>,
        #[serde(default)]
        tutorial_phase: Option<i32>,
    },
    RefillAccountStamina {
        user_id: i64,
    },
    RemovePresents {
        user_id: i64,
        present_ids: Vec<i64>,
    },
    ListBillingReceipts {
        #[serde(default)]
        user_id: Option<i64>,
        #[serde(default)]
        query: Option<String>,
        #[serde(default)]
        limit: Option<usize>,
    },
    SetAccountSubscription {
        user_id: i64,
        months: i32,
        #[serde(default)]
        auto_renew: Option<bool>,
    },
    ExtendAccountSubscription {
        user_id: i64,
        months: i32,
        #[serde(default)]
        deliver_veteran_bonuses: Option<bool>,
    },
    CreateAccountBan {
        user_id: i64,
        ban_kind: String,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        reason: Option<String>,
        #[serde(default)]
        duration: Option<String>,
        #[serde(default)]
        caution_type: Option<i32>,
        #[serde(default)]
        caution_scene: Option<i32>,
    },
    MarkCautionRead {
        user_id: i64,
        ban_id: i64,
    },
    BanIdentifier {
        target_type: String,
        target_value: String,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        reason: Option<String>,
        #[serde(default)]
        duration: Option<String>,
        #[serde(default)]
        allow_loopback: bool,
    },
    UnbanIdentifier {
        id: i64,
    },
    ListIdentifierBans {
        #[serde(default)]
        active_only: bool,
        #[serde(default)]
        limit: Option<usize>,
    },
    ExportAccount {
        user_id: i64,
    },
    DeleteAccount {
        user_id: i64,
    },
    // --- Notices branding & Daily Theater parity ---
    UpdateNotice {
        notice_id: i64,
        category: i32,
        title: String,
        detail_text: String,
        #[serde(default)]
        is_pinned: bool,
        #[serde(default)]
        show_in_new: Option<bool>,
    },
    GetNoticeProfile,
    UpdateNoticeProfile {
        group_name: String,
        rules_text: String,
        community_text: String,
        show_rules_notice: bool,
    },
    GetDailyTheater {
        #[serde(default)]
        lang: Option<String>,
    },
    SaveDailyTheaterSettings {
        mode: String,
        #[serde(default)]
        pinned_id: Option<i32>,
        prefer_custom_latest: bool,
        include_official: bool,
    },
    CreateDailyTheaterSkit {
        lang: String,
        year: i32,
        month: i32,
        day: i32,
        title: String,
        detail_text: String,
        enabled: bool,
    },
    UpdateDailyTheaterSkit {
        id: i32,
        lang: String,
        year: i32,
        month: i32,
        day: i32,
        title: String,
        detail_text: String,
        enabled: bool,
    },
    DeleteDailyTheaterSkit {
        id: i32,
    },
    // --- Events, leaderboards & scouting parity ---
    GetEventLeaderboard {
        event_id: i32,
        #[serde(default)]
        sort_by_voltage: bool,
        #[serde(default)]
        limit: Option<usize>,
    },
    ResetEventProgress {
        event_id: i32,
    },
    DistributeEventRewards {
        #[serde(default)]
        force_if_live: bool,
    },
    ToggleActiveEventGacha {
        enabled: bool,
    },
    UpsertGachaBanner {
        #[serde(default)]
        gacha_master_id: Option<i32>,
        title: String,
        #[serde(default = "default_banner_kind")]
        banner_kind: String,
        #[serde(default = "default_banner_asset")]
        banner_image_asset: String,
        #[serde(default)]
        featured_card_ids: Vec<i32>,
        #[serde(default)]
        start_at: Option<i64>,
        #[serde(default)]
        end_at: Option<i64>,
        #[serde(default)]
        duration_days: Option<i64>,
        #[serde(default = "default_true")]
        enabled: bool,
    },
    DeleteGachaBanner {
        gacha_master_id: i32,
    },
    // --- Backup verify / restore / delete parity ---
    VerifyBackup {
        snapshot_id: String,
    },
    RestoreBackup {
        snapshot_id: String,
    },
    DeleteBackup {
        snapshot_id: String,
    },
    // --- Crash report inspection parity ---
    GetCrashReport {
        id: i64,
    },
    DeleteCrashReport {
        id: i64,
    },
    // --- Catalog & runtime overview parity ---
    GetCatalogSummary,
}

fn default_notice_category() -> i32 {
    1
}

fn default_banner_kind() -> String {
    "pickup".to_string()
}

fn default_banner_asset() -> String {
    "@_c".to_string()
}

fn default_true() -> bool {
    true
}

impl ControlRequest {
    pub fn method_name(&self) -> &'static str {
        match self {
            Self::Ping => "ping",
            Self::GetStatus => "get_status",
            Self::GetOfflineReadiness => "get_offline_readiness",
            Self::GetPublicKey => "get_public_key",
            Self::GetLogs { .. } => "get_logs",
            Self::GetHttpTraffic { .. } => "get_http_traffic",
            Self::ClearHttpTraffic => "clear_http_traffic",
            Self::ListAccounts => "list_accounts",
            Self::CreateAccount { .. } => "create_account",
            Self::SetTransferCode { .. } => "set_transfer_code",
            Self::SetAccountBan { .. } => "set_account_ban",
            Self::KickAccountSession { .. } => "kick_account_session",
            Self::AddPresent { .. } => "add_present",
            Self::ListNotices => "list_notices",
            Self::CreateNotice { .. } => "create_notice",
            Self::ToggleNotice { .. } => "toggle_notice",
            Self::DeleteNotice { .. } => "delete_notice",
            Self::ListEvents => "list_events",
            Self::StartEvent { .. } => "start_event",
            Self::StopEvent => "stop_event",
            Self::ToggleGachaBanner { .. } => "toggle_gacha_banner",
            Self::ListBackups => "list_backups",
            Self::CreateBackup { .. } => "create_backup",
            Self::ListCrashReports { .. } => "list_crash_reports",
            Self::PurgeCrashReports => "purge_crash_reports",
            Self::GetServerConfig => "get_server_config",
            Self::UpdateServerConfig { .. } => "update_server_config",
            Self::GetAccountDetail { .. } => "get_account_detail",
            Self::UpdateAccountProfile { .. } => "update_account_profile",
            Self::RefillAccountStamina { .. } => "refill_account_stamina",
            Self::RemovePresents { .. } => "remove_presents",
            Self::ListBillingReceipts { .. } => "list_billing_receipts",
            Self::SetAccountSubscription { .. } => "set_account_subscription",
            Self::ExtendAccountSubscription { .. } => "extend_account_subscription",
            Self::CreateAccountBan { .. } => "create_account_ban",
            Self::MarkCautionRead { .. } => "mark_caution_read",
            Self::BanIdentifier { .. } => "ban_identifier",
            Self::UnbanIdentifier { .. } => "unban_identifier",
            Self::ListIdentifierBans { .. } => "list_identifier_bans",
            Self::ExportAccount { .. } => "export_account",
            Self::DeleteAccount { .. } => "delete_account",
            Self::UpdateNotice { .. } => "update_notice",
            Self::GetNoticeProfile => "get_notice_profile",
            Self::UpdateNoticeProfile { .. } => "update_notice_profile",
            Self::GetDailyTheater { .. } => "get_daily_theater",
            Self::SaveDailyTheaterSettings { .. } => "save_daily_theater_settings",
            Self::CreateDailyTheaterSkit { .. } => "create_daily_theater_skit",
            Self::UpdateDailyTheaterSkit { .. } => "update_daily_theater_skit",
            Self::DeleteDailyTheaterSkit { .. } => "delete_daily_theater_skit",
            Self::GetEventLeaderboard { .. } => "get_event_leaderboard",
            Self::ResetEventProgress { .. } => "reset_event_progress",
            Self::DistributeEventRewards { .. } => "distribute_event_rewards",
            Self::ToggleActiveEventGacha { .. } => "toggle_active_event_gacha",
            Self::UpsertGachaBanner { .. } => "upsert_gacha_banner",
            Self::DeleteGachaBanner { .. } => "delete_gacha_banner",
            Self::VerifyBackup { .. } => "verify_backup",
            Self::RestoreBackup { .. } => "restore_backup",
            Self::DeleteBackup { .. } => "delete_backup",
            Self::GetCrashReport { .. } => "get_crash_report",
            Self::DeleteCrashReport { .. } => "delete_crash_report",
            Self::GetCatalogSummary => "get_catalog_summary",
        }
    }

    pub fn requires_admin(&self) -> bool {
        matches!(
            self,
            Self::ClearHttpTraffic
                | Self::CreateAccount { .. }
                | Self::SetTransferCode { .. }
                | Self::SetAccountBan { .. }
                | Self::KickAccountSession { .. }
                | Self::AddPresent { .. }
                | Self::CreateNotice { .. }
                | Self::ToggleNotice { .. }
                | Self::DeleteNotice { .. }
                | Self::StartEvent { .. }
                | Self::StopEvent
                | Self::ToggleGachaBanner { .. }
                | Self::CreateBackup { .. }
                | Self::PurgeCrashReports
                | Self::UpdateServerConfig { .. }
                | Self::GetAccountDetail { .. }
                | Self::ListBillingReceipts { .. }
                | Self::ListIdentifierBans { .. }
                | Self::GetCrashReport { .. }
                | Self::UpdateAccountProfile { .. }
                | Self::RefillAccountStamina { .. }
                | Self::RemovePresents { .. }
                | Self::SetAccountSubscription { .. }
                | Self::ExtendAccountSubscription { .. }
                | Self::CreateAccountBan { .. }
                | Self::MarkCautionRead { .. }
                | Self::BanIdentifier { .. }
                | Self::UnbanIdentifier { .. }
                | Self::ExportAccount { .. }
                | Self::DeleteAccount { .. }
                | Self::UpdateNotice { .. }
                | Self::UpdateNoticeProfile { .. }
                | Self::SaveDailyTheaterSettings { .. }
                | Self::CreateDailyTheaterSkit { .. }
                | Self::UpdateDailyTheaterSkit { .. }
                | Self::DeleteDailyTheaterSkit { .. }
                | Self::ResetEventProgress { .. }
                | Self::DistributeEventRewards { .. }
                | Self::ToggleActiveEventGacha { .. }
                | Self::UpsertGachaBanner { .. }
                | Self::DeleteGachaBanner { .. }
                | Self::RestoreBackup { .. }
                | Self::DeleteBackup { .. }
                | Self::DeleteCrashReport { .. }
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ControlResponse {
    pub ok: bool,
    pub method: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ControlResponse {
    pub fn ok(method: impl Into<String>, data: serde_json::Value) -> Self {
        Self {
            ok: true,
            method: method.into(),
            data: Some(data),
            error: None,
        }
    }

    pub fn err(method: impl Into<String>, error: impl Into<String>) -> Self {
        Self {
            ok: false,
            method: method.into(),
            data: None,
            error: Some(error.into()),
        }
    }
}

/// Writes an arbitrary plaintext payload (up to `MAX_RPC_PAYLOAD_BYTES`) across one or more
/// Noise AEAD transport frames over a synchronous writer.
pub fn write_noise_payload_sync<W: Write>(
    writer: &mut W,
    transport: &mut snow::TransportState,
    plaintext: &[u8],
) -> Result<()> {
    if plaintext.len() > MAX_RPC_PAYLOAD_BYTES {
        bail!("RPC payload exceeds maximum size");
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
        if ct_len > u16::MAX as usize {
            bail!("encrypted frame exceeded u16::MAX");
        }
        writer.write_all(&(ct_len as u16).to_be_bytes())?;
        writer.write_all(&cipher_buf[..ct_len])?;

        offset = end;
        if is_final {
            break;
        }
    }
    writer.flush()?;
    Ok(())
}

/// Reads a chunked Noise AEAD transport message from a synchronous reader.
pub fn read_noise_payload_sync<R: Read>(
    reader: &mut R,
    transport: &mut snow::TransportState,
) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut cipher_buf = Vec::new();
    let mut plain_buf = vec![0u8; 65535];

    loop {
        let mut len_hdr = [0u8; 2];
        reader.read_exact(&mut len_hdr)?;
        let ct_len = u16::from_be_bytes(len_hdr) as usize;
        if ct_len == 0 {
            bail!("empty Noise transport frame");
        }
        cipher_buf.resize(ct_len, 0);
        reader.read_exact(&mut cipher_buf)?;

        let pt_len = transport.read_message(&cipher_buf, &mut plain_buf)?;
        if pt_len == 0 {
            bail!("malformed empty Noise transport chunk");
        }
        let flag = plain_buf[0];
        let data = &plain_buf[1..pt_len];
        if out.len() + data.len() > MAX_RPC_PAYLOAD_BYTES {
            bail!("incoming RPC payload exceeds maximum size");
        }
        out.extend_from_slice(data);
        if flag == 1 {
            break;
        } else if flag != 0 {
            bail!("invalid Noise chunk flag {}", flag);
        }
    }
    Ok(out)
}

/// Best-effort local non-loopback LAN IPv4 address via kernel routing table lookup (sends 0 packets).
pub fn detect_local_lan_ipv4() -> Option<String> {
    for probe in ["1.1.1.1:80", "192.168.0.1:80", "10.0.0.1:80"] {
        if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0")
            && sock.connect(probe).is_ok()
            && let Ok(SocketAddr::V4(v4)) = sock.local_addr()
        {
            let ip = *v4.ip();
            if !ip.is_loopback() && !ip.is_unspecified() {
                return Some(ip.to_string());
            }
        }
    }
    None
}

/// Synchronous Noise_IKpsk2 client call (used by Android JNI and unit tests).
pub fn send_control_request_sync(
    client_identity: &ControlIdentity,
    pairing: &PairingBlob,
    request: &ControlRequest,
    timeout: Duration,
) -> Result<ControlResponse> {
    send_control_request_sync_with_endpoint(client_identity, pairing, None, None, request, timeout)
}

/// Synchronous Noise_IKpsk2 client call allowing a runtime host/port override (e.g. switching between
/// USB `127.0.0.1` and discovered WLAN IP without re-pairing).
pub fn send_control_request_sync_with_endpoint(
    client_identity: &ControlIdentity,
    pairing: &PairingBlob,
    host_override: Option<&str>,
    port_override: Option<u16>,
    request: &ControlRequest,
    timeout: Duration,
) -> Result<ControlResponse> {
    let target_host = host_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(pairing.host.trim());
    let target_port = port_override.filter(|p| *p > 0).unwrap_or(pairing.port);

    let addr = resolve_socket_addr(target_host, target_port)?;
    let mut stream = TcpStream::connect_timeout(&addr, timeout).map_err(|err| {
        match err.kind() {
            std::io::ErrorKind::ConnectionRefused => anyhow::anyhow!(
                "connection refused by {}:{} (on PC: enable Control RPC, bind to 0.0.0.0:{} for WLAN or run adb reverse tcp:{}, save settings, and restart server)",
                target_host,
                target_port,
                target_port,
                target_port
            ),
            std::io::ErrorKind::TimedOut => anyhow::anyhow!(
                "timed out connecting to {}:{} (check same Wi-Fi/WLAN and allow TCP port {} in PC firewall)",
                target_host,
                target_port,
                target_port
            ),
            _ => anyhow::anyhow!(
                "failed connecting to remote control endpoint {}:{}: {}",
                target_host,
                target_port,
                err
            ),
        }
    })?;
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let client_priv = client_identity.private_key_bytes()?;
    let server_pub = pairing.server_pubkey_bytes()?;
    let psk = pairing.psk_bytes()?;

    let params: snow::params::NoiseParams = NOISE_PATTERN.parse()?;
    let mut initiator = snow::Builder::new(params)
        .local_private_key(&client_priv)
        .remote_public_key(&server_pub)
        .psk(2, &psk)
        .build_initiator()?;

    let mut payload = [0u8; 16];
    payload[0..8].copy_from_slice(&Utc::now().timestamp().to_be_bytes());
    rand::thread_rng().fill_bytes(&mut payload[8..16]);

    let mut msg1 = vec![0u8; MAX_HANDSHAKE_MSG1_LEN];
    let msg1_len = initiator.write_message(&payload, &mut msg1)?;
    msg1.truncate(msg1_len);

    stream.write_all(&(msg1.len() as u16).to_be_bytes())?;
    stream.write_all(&msg1)?;
    stream.flush()?;

    // Read msg2 (if unauthorized/revoked/wrong key/clock skew, server silently drops with 0 bytes).
    let mut len_hdr = [0u8; 2];
    stream.read_exact(&mut len_hdr).map_err(|_| {
        anyhow::anyhow!(
            "connection silently closed by {}:{} (verify this phone's key is authorized & not revoked, pairing blob matches server key & PSK, and PC/phone clocks are within 5 minutes)",
            target_host,
            target_port
        )
    })?;
    let msg2_len = u16::from_be_bytes(len_hdr) as usize;
    if msg2_len == 0 || msg2_len > MAX_HANDSHAKE_MSG2_LEN {
        bail!("invalid server handshake frame length {}", msg2_len);
    }
    let mut msg2 = vec![0u8; msg2_len];
    stream.read_exact(&mut msg2)?;

    let mut ack = [0u8; 64];
    let ack_len = initiator
        .read_message(&msg2, &mut ack)
        .context("server handshake authentication failed (mismatched server key or PSK)")?;
    if ack_len != HANDSHAKE_ACK_MAGIC.len() || &ack[..ack_len] != HANDSHAKE_ACK_MAGIC {
        bail!("unexpected server handshake acknowledgement");
    }

    let mut transport = initiator.into_transport_mode()?;

    let req_bytes = serde_json::to_vec(request)?;
    write_noise_payload_sync(&mut stream, &mut transport, &req_bytes)?;

    let resp_bytes = read_noise_payload_sync(&mut stream, &mut transport)?;
    let resp: ControlResponse =
        serde_json::from_slice(&resp_bytes).context("invalid JSON response from control server")?;
    Ok(resp)
}

fn resolve_socket_addr(host: &str, port: u16) -> Result<SocketAddr> {
    let target = format!("{}:{}", host.trim(), port);
    target
        .to_socket_addrs()
        .with_context(|| format!("failed resolving '{}'", target))?
        .next()
        .ok_or_else(|| anyhow::anyhow!("no socket address resolved for '{}'", target))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn identity_pairing_and_noise_ikpsk2_silent_drop_roundtrip() {
        let server_id = ControlIdentity::generate().unwrap();
        let client_id = ControlIdentity::generate().unwrap();
        let rogue_id = ControlIdentity::generate().unwrap();

        let mut store = AuthorizedClientsStore::default();
        let entry = store
            .authorize_client("Pixel 8", &client_id.public_key, ControlScope::Admin)
            .unwrap();
        assert_eq!(store.active_count(), 1);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let pairing = PairingBlob::new(
            "Linux Box",
            "127.0.0.1",
            port,
            &server_id.public_key,
            &entry.psk_b64,
        )
        .unwrap();
        let encoded = pairing.encode().unwrap();
        let decoded = PairingBlob::decode(&encoded).unwrap();
        assert_eq!(decoded.port, port);
        assert_eq!(decoded.server_pubkey, server_id.public_key);

        let server_priv = server_id.private_key_bytes().unwrap();
        let store_srv = store.clone();

        let srv = thread::spawn(move || {
            let replay = ReplayCache::new();
            for _ in 0..3 {
                let (mut sock, _) = listener.accept().unwrap();
                let _ = sock.set_read_timeout(Some(Duration::from_secs(2)));
                let mut hdr = [0u8; 2];
                if sock.read_exact(&mut hdr).is_err() {
                    continue;
                }
                let len = u16::from_be_bytes(hdr) as usize;
                if len == 0 || len > MAX_HANDSHAKE_MSG1_LEN {
                    continue;
                }
                let mut msg1 = vec![0u8; len];
                if sock.read_exact(&mut msg1).is_err() {
                    continue;
                }
                let Ok((mut transport, _client, msg2)) =
                    server_process_noise_msg1(&server_priv, &store_srv, &replay, &msg1)
                else {
                    // Silent drop: 0 bytes written
                    continue;
                };
                sock.write_all(&(msg2.len() as u16).to_be_bytes()).unwrap();
                sock.write_all(&msg2).unwrap();
                sock.flush().unwrap();

                let req_bytes = read_noise_payload_sync(&mut sock, &mut transport).unwrap();
                let req: ControlRequest = serde_json::from_slice(&req_bytes).unwrap();
                let resp = ControlResponse::ok(
                    req.method_name(),
                    serde_json::json!({ "pong": true, "blob": "A".repeat(80_000) }),
                );
                let resp_bytes = serde_json::to_vec(&resp).unwrap();
                write_noise_payload_sync(&mut sock, &mut transport, &resp_bytes).unwrap();
            }
        });

        // 1. Scanner sending plain HTTP GET gets 0 bytes and immediate EOF!
        {
            let mut scan = TcpStream::connect(("127.0.0.1", port)).unwrap();
            scan.write_all(b"GET /admin HTTP/1.1\r\nHost: localhost\r\n\r\n")
                .unwrap();
            let mut buf = Vec::new();
            let _ = scan.read_to_end(&mut buf);
            assert!(buf.is_empty(), "scanner must receive 0 bytes");
        }

        // 2. Unauthorized Noise client (rogue key) gets silently dropped!
        {
            let err = send_control_request_sync(
                &rogue_id,
                &decoded,
                &ControlRequest::Ping,
                Duration::from_secs(2),
            )
            .unwrap_err();
            assert!(err.to_string().contains("silently closed"));
        }

        // 3. Authorized client succeeds even with >65 KiB multi-chunk encrypted response!
        {
            let resp = send_control_request_sync(
                &client_id,
                &decoded,
                &ControlRequest::Ping,
                Duration::from_secs(2),
            )
            .unwrap();
            assert!(resp.ok);
            let blob = resp.data.unwrap()["blob"].as_str().unwrap().to_string();
            assert_eq!(blob.len(), 80_000);
        }

        srv.join().unwrap();
    }

    #[test]
    fn replay_cache_rejects_duplicate_msg1() {
        let server_id = ControlIdentity::generate().unwrap();
        let client_id = ControlIdentity::generate().unwrap();
        let mut store = AuthorizedClientsStore::default();
        let entry = store
            .authorize_client("Test Phone", &client_id.public_key, ControlScope::ReadOnly)
            .unwrap();

        let params: snow::params::NoiseParams = NOISE_PATTERN.parse().unwrap();
        let mut init = snow::Builder::new(params)
            .local_private_key(&client_id.private_key_bytes().unwrap())
            .remote_public_key(&server_id.public_key_bytes().unwrap())
            .psk(2, &entry.psk_bytes().unwrap())
            .build_initiator()
            .unwrap();
        let mut payload = [0u8; 16];
        payload[0..8].copy_from_slice(&Utc::now().timestamp().to_be_bytes());
        let mut msg1 = vec![0u8; MAX_HANDSHAKE_MSG1_LEN];
        let n = init.write_message(&payload, &mut msg1).unwrap();
        msg1.truncate(n);

        let replay = ReplayCache::new();
        let server_priv = server_id.private_key_bytes().unwrap();
        assert!(server_process_noise_msg1(&server_priv, &store, &replay, &msg1).is_ok());
        assert!(server_process_noise_msg1(&server_priv, &store, &replay, &msg1).is_err());
    }
}
