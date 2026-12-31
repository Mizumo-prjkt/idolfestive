pub mod adb;
pub mod altcha;
pub mod config;
pub mod content_catalog;
pub mod control_rpc;
pub mod crypto;
pub mod daemon;
pub mod enums;
pub mod http_log;
pub mod lan_pair;
pub mod perf;
pub mod resolver;
pub mod sysmon;
pub mod time_util;
pub mod web_auth;
pub mod wire;

pub use adb::{
    AdbConfig, AdbDevice, AdbSnapshot, AdbTunnelDirection, AdbTunnelRule, adb_connect,
    adb_disconnect, adb_enable_tcpip, adb_install_apk, add_forward_rule, add_reverse_rule,
    auto_reverse_with_config, clear_forward_rules, clear_reverse_rules, inspect_adb,
    remove_forward_rule, remove_reverse_rule,
};

pub use altcha::{
    ALTCHA_ALGORITHM_SHA256, AltchaChallenge, AltchaError, AltchaPayload, AltchaService,
    DEFAULT_ALTCHA_MAX_NUMBER, DEFAULT_ALTCHA_TTL_SECS, MAX_ALTCHA_MAX_NUMBER,
    MIN_ALTCHA_MAX_NUMBER,
};
pub use config::{
    DEFAULT_CDN_URL, DEFAULT_SUBSCRIPTION_COIN_PRICE, DEFAULT_SUBSCRIPTION_GOLD_PRICE,
    ExplicitPathsConfig, ResourceConfig, RuntimeConfig, SubscriptionMode, subscription_tier_name,
};
pub use content_catalog::{
    CONTENT_TYPE_CATALOG, ContentTypeDoc, DELIVERABLE_ITEM_BUNDLES, DELIVERABLE_ITEM_PRESETS,
    DeliverableBundleEntry, DeliverableItemBundle, DeliverableItemPreset, content_type_doc,
    content_type_label, deliverable_bundle_by_id, format_commas,
};
pub use control_rpc::{
    AUTHORIZED_CLIENTS_FILE, AuthorizedClient, AuthorizedClientsStore, CONTROL_IDENTITY_FILE,
    ControlIdentity, ControlRequest, ControlResponse, ControlScope, MAX_HANDSHAKE_MSG1_LEN,
    MAX_HANDSHAKE_MSG2_LEN, MAX_NOISE_CHUNK_PLAINTEXT, MAX_RPC_PAYLOAD_BYTES, NOISE_PATTERN,
    PAIR_BLOB_PREFIX, PUBKEY_PREFIX, PairingBlob, ReplayCache, authorized_clients_path,
    control_identity_path, decode_public_key, detect_local_lan_ipv4, encode_public_key,
    public_key_fingerprint, read_noise_payload_sync, send_control_request_sync,
    send_control_request_sync_with_endpoint, server_process_noise_msg1, write_noise_payload_sync,
};
pub use crypto::{
    HwdKeyset, RsaKeyPairGenerationReport, RsaKeys, hmac_sha1_hex, hmac_sha256_hex, xor_bytes,
};
pub use daemon::{
    DaemonRuntimeInfo, RUNTIME_STATE_FILE, ResolvedRunMode, RuntimeEnvironment, RuntimeFileGuard,
    SERVER_LOG_FILE, ServerRunMode, WorkspaceRuntimeStatus, inspect_workspace_runtime,
    is_process_alive, loopback_connect_target, probe_tcp_listening, read_log_tail,
    read_runtime_info, remove_runtime_info_if_pid, runtime_state_path, send_local_ipc_shutdown,
    server_log_path, spawn_detached_server_process, stop_workspace_server, wait_for_spawned_daemon,
    write_runtime_info,
};
pub use http_log::{HttpLogSnapshot, HttpRequestLog, HttpRequestRecord, read_jsonl_records};
pub use lan_pair::{
    APK_PAIR_ANNOUNCE_MAGIC, APK_PAIR_DISCOVER_MAGIC, APK_PAIR_MULTICAST_V4,
    APK_PAIR_UDP_ANNOUNCE_PORT, APK_PAIR_UDP_DISCOVER_PORT, ApkPairAnnouncement,
    ApkPairDiscoverPacket, DiscoveredApkClient, LanPairAckPayload, LanPairGrantPayload,
    PAIR_NOISE_PATTERN, apk_receive_lan_pair_handshake, collect_lan_broadcast_targets,
    compute_pairing_sas, is_lan_ipv4, perform_lan_handshake_pair_to_apk, sniff_wlan_apk_clients,
};
pub use perf::{MemorySnapshot, PhaseReport, PhaseTimer};
pub use resolver::{
    DataSourceMode, DecisionEntry, LocaleRegion, PathKind, PathResolution, RegionInitMode,
    ResolvedPaths,
};
pub use sysmon::{
    IrqEntry, IrqRateRow, IrqSnapshot, ProcessInfo, ProcessSnapshot, read_irq_snapshot,
    read_processes, send_process_signal,
};
pub use web_auth::{
    DEFAULT_ADMIN_USERNAME, LOCAL_IPC_TOKEN_FILE, MIN_ADMIN_PASSWORD_LEN, constant_time_eq,
    generate_random_token_hex, hash_password_argon2id, is_argon2id_hash, read_local_ipc_token,
    validate_web_admin_credentials, verify_argon2id_password, write_local_ipc_token,
};
pub use wire::{KlabArray, KlabDict, KlabList};
