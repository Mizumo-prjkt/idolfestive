use anyhow::{Context, Result};
use idolfestive_core::{
    ControlIdentity, ControlRequest, ControlResponse, PairingBlob,
    send_control_request_sync_with_endpoint,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::path::Path;
use std::time::{Duration, Instant};

const CLIENT_IDENTITY_FILE: &str = "client_control_identity.json";
const LAN_DISCOVERY_PORT: u16 = 18089;
const LAN_MULTICAST_V4: Ipv4Addr = Ipv4Addr::new(239, 255, 77, 88);

#[derive(Debug, Clone, Serialize)]
pub struct ClientIdentityPublicView {
    pub public_key: String,
    pub fingerprint: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ParsedPairingView {
    pub label: String,
    pub host: String,
    pub port: u16,
    pub server_pubkey: String,
    pub server_fingerprint: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiscoveredLanHost {
    pub ip: String,
    pub group_name: String,
    pub http_port: u16,
    pub control_rpc_port: Option<u16>,
    pub region_mode: String,
}

#[derive(Debug, Clone, Deserialize)]
struct LanBeaconWireReply {
    magic: String,
    #[serde(default)]
    nonce: String,
    #[serde(default)]
    group_name: String,
    #[serde(default)]
    http_port: u16,
    #[serde(default)]
    control_rpc_port: Option<u16>,
    #[serde(default)]
    region_mode: String,
}

pub fn get_or_create_client_identity(workspace_root: &Path) -> Result<ClientIdentityPublicView> {
    let path = workspace_root.join(CLIENT_IDENTITY_FILE);
    let id = ControlIdentity::load_or_create(&path)?;
    Ok(ClientIdentityPublicView {
        public_key: id.public_key,
        fingerprint: id.fingerprint,
        created_at: id.created_at,
    })
}

pub fn parse_pairing_blob(raw: &str) -> Result<ParsedPairingView> {
    let blob = PairingBlob::decode(raw)?;
    let fp = blob.server_fingerprint()?;
    Ok(ParsedPairingView {
        label: blob.label,
        host: blob.host,
        port: blob.port,
        server_pubkey: blob.server_pubkey,
        server_fingerprint: fp,
    })
}

pub fn remote_control_call(
    workspace_root: &Path,
    pairing_blob: &str,
    host_override: Option<&str>,
    port_override: Option<u16>,
    request_json: &str,
) -> Result<ControlResponse> {
    let id_path = workspace_root.join(CLIENT_IDENTITY_FILE);
    let client_id = ControlIdentity::load_or_create(&id_path)?;
    let pairing = PairingBlob::decode(pairing_blob)?;
    let req: ControlRequest =
        serde_json::from_str(request_json).context("invalid control RPC request JSON")?;
    send_control_request_sync_with_endpoint(
        &client_id,
        &pairing,
        host_override,
        port_override,
        &req,
        Duration::from_secs(8),
    )
}

/// Scans the local Wi-Fi / WLAN for IdolFestive hosts advertising the LAN-only TTL=1 UDP beacon.
pub fn discover_lan_hosts(
    timeout_ms: u64,
    extra_broadcasts: Vec<String>,
) -> Result<Vec<DiscoveredLanHost>> {
    let sock = UdpSocket::bind("0.0.0.0:0").context("failed binding UDP discovery socket")?;
    let _ = sock.set_broadcast(true);
    let _ = sock.set_ttl(1);
    let _ = sock.set_multicast_ttl_v4(1);
    let _ = sock.set_read_timeout(Some(Duration::from_millis(160)));

    let nonce = format!("m{}", chrono::Utc::now().timestamp_millis());
    let seek = serde_json::json!({
        "magic": "IDOLFESTIVE_SEEK_V1",
        "nonce": nonce,
        "lan_only": true,
    })
    .to_string();

    let mut targets = idolfestive_core::collect_lan_broadcast_targets(
        LAN_DISCOVERY_PORT,
        &extra_broadcasts,
    );
    let beacon_mcast = SocketAddr::from((LAN_MULTICAST_V4, LAN_DISCOVERY_PORT));
    if !targets.contains(&beacon_mcast) {
        targets.push(beacon_mcast);
    }

    let deadline = Instant::now() + Duration::from_millis(timeout_ms.clamp(400, 3500));
    let mut last_send = Instant::now() - Duration::from_secs(10);
    let mut seen_ips = HashSet::new();
    let mut found = Vec::new();
    let mut buf = [0u8; 1024];

    while Instant::now() < deadline {
        if last_send.elapsed() >= Duration::from_millis(350) {
            for target in &targets {
                let _ = sock.send_to(seek.as_bytes(), target);
            }
            last_send = Instant::now();
        }
        match sock.recv_from(&mut buf) {
            Ok((len, src)) => {
                let Ok(reply) = serde_json::from_slice::<LanBeaconWireReply>(&buf[..len]) else {
                    continue;
                };
                if reply.magic != "IDOLFESTIVE_HOST_V1" || reply.nonce != nonce {
                    continue;
                }
                let ip = src.ip().to_string();
                if seen_ips.insert(ip.clone()) {
                    found.push(DiscoveredLanHost {
                        ip,
                        group_name: reply.group_name,
                        http_port: reply.http_port,
                        control_rpc_port: reply.control_rpc_port,
                        region_mode: reply.region_mode,
                    });
                }
            }
            Err(_) => continue,
        }
    }

    Ok(found)
}
