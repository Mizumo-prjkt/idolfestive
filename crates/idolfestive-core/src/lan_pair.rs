use crate::control_rpc::{
    ControlIdentity, ControlScope, PairingBlob, decode_public_key, detect_local_lan_ipv4,
    encode_public_key, public_key_fingerprint, read_noise_payload_sync, write_noise_payload_sync,
};
use anyhow::{Context, Result, bail};
use rand::RngCore as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::time::{Duration, Instant};

/// UDP port where Android APKs listen for PC discovery probes (and default TCP pairing port).
pub const APK_PAIR_UDP_DISCOVER_PORT: u16 = 18090;
/// UDP port where Desktop PCs sniff periodic Android APK pairing announcements.
pub const APK_PAIR_UDP_ANNOUNCE_PORT: u16 = 18091;
/// Strictly LAN-only IPv4 multicast group (TTL=1) for APK pairing discovery.
pub const APK_PAIR_MULTICAST_V4: Ipv4Addr = Ipv4Addr::new(239, 255, 77, 89);

pub const APK_PAIR_ANNOUNCE_MAGIC: &str = "IDOLFESTIVE_APK_PAIR_V1";
pub const APK_PAIR_DISCOVER_MAGIC: &str = "IDOLFESTIVE_APK_DISCOVER_V1";
pub const PAIR_NOISE_PATTERN: &str = "Noise_IK_25519_ChaChaPoly_BLAKE2s";
const MAX_PAIR_HANDSHAKE_LEN: usize = 256;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApkPairDiscoverPacket {
    pub magic: String,
    pub nonce: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApkPairAnnouncement {
    pub magic: String,
    pub device_name: String,
    pub public_key: String,
    pub fingerprint: String,
    pub pair_tcp_port: u16,
    #[serde(default)]
    pub nonce: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredApkClient {
    pub ip: String,
    pub device_name: String,
    pub public_key: String,
    pub fingerprint: String,
    pub pair_tcp_port: u16,
    pub nonce: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LanPairGrantPayload {
    pub server_label: String,
    pub server_pubkey: String,
    pub server_fingerprint: String,
    pub server_host: String,
    pub control_port: u16,
    pub psk_b64: String,
    pub scope: ControlScope,
    pub sas_code: String,
}

impl LanPairGrantPayload {
    pub fn to_pairing_blob(&self) -> Result<PairingBlob> {
        PairingBlob::new(
            self.server_label.clone(),
            self.server_host.clone(),
            self.control_port,
            &self.server_pubkey,
            &self.psk_b64,
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LanPairAckPayload {
    pub accepted: bool,
    pub sas_code: String,
    pub message: String,
}

/// Strictly accepts RFC 1918 private LAN, link-local, and loopback IPv4 peers.
pub fn is_lan_ipv4(ip: Ipv4Addr) -> bool {
    if ip.is_unspecified() || ip.is_broadcast() || ip.is_multicast() {
        return false;
    }
    ip.is_private() || ip.is_link_local() || ip.is_loopback()
}

/// Derives a deterministic 6-digit Short Authentication String (SAS, formatted `123-456`)
/// from both static Curve25519 public keys and the per-client PSK.
pub fn compute_pairing_sas(server_pub: &[u8; 32], client_pub: &[u8; 32], psk: &[u8; 32]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"IDOLFESTIVE-SAS-V1");
    hasher.update(server_pub);
    hasher.update(client_pub);
    hasher.update(psk);
    let digest = hasher.finalize();
    let num = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) % 1_000_000;
    format!("{:03}-{:03}", num / 1000, num % 1000)
}

/// Computes local directed /24 broadcast + limited broadcast + multicast targets for UDP discovery.
pub fn collect_lan_broadcast_targets(port: u16, extra_broadcasts: &[String]) -> Vec<SocketAddr> {
    let mut targets = Vec::new();
    let mut push_unique = |addr: SocketAddr| {
        if !targets.contains(&addr) {
            targets.push(addr);
        }
    };

    for raw in extra_broadcasts {
        if let Ok(ip) = raw.trim().parse::<Ipv4Addr>() {
            push_unique(SocketAddr::from((ip, port)));
        }
    }

    if let Some(local_str) = detect_local_lan_ipv4()
        && let Ok(local_v4) = local_str.parse::<Ipv4Addr>()
    {
        let oct = local_v4.octets();
        let directed = Ipv4Addr::new(oct[0], oct[1], oct[2], 255);
        push_unique(SocketAddr::from((directed, port)));
    }

    push_unique(SocketAddr::from((Ipv4Addr::BROADCAST, port)));
    push_unique(SocketAddr::from((APK_PAIR_MULTICAST_V4, port)));
    targets
}

/// Desktop-side WLAN sniffer: simultaneously listens for periodic Android APK pairing broadcasts
/// on UDP `18091` AND actively probes `18090` (directed subnet broadcast + 255.255.255.255 + multicast).
pub fn sniff_wlan_apk_clients(timeout: Duration) -> Result<Vec<DiscoveredApkClient>> {
    let probe_sock = UdpSocket::bind("0.0.0.0:0").context("failed binding UDP probe socket")?;
    let _ = probe_sock.set_broadcast(true);
    let _ = probe_sock.set_ttl(1);
    let _ = probe_sock.set_multicast_ttl_v4(1);
    let _ = probe_sock.set_read_timeout(Some(Duration::from_millis(120)));

    // Optional passive listener on 18091 to catch periodic APK broadcasts even if PC->phone broadcast is blocked.
    let passive_sock = UdpSocket::bind(SocketAddr::from((
        Ipv4Addr::UNSPECIFIED,
        APK_PAIR_UDP_ANNOUNCE_PORT,
    )))
    .ok();
    if let Some(ref ps) = passive_sock {
        let _ = ps.set_read_timeout(Some(Duration::from_millis(120)));
        let _ = ps.join_multicast_v4(&APK_PAIR_MULTICAST_V4, &Ipv4Addr::UNSPECIFIED);
    }

    let mut nonce_bytes = [0u8; 6];
    rand::thread_rng().fill_bytes(&mut nonce_bytes);
    let probe_pkt = serde_json::to_vec(&ApkPairDiscoverPacket {
        magic: APK_PAIR_DISCOVER_MAGIC.to_string(),
        nonce: hex::encode(nonce_bytes),
    })?;
    let targets = collect_lan_broadcast_targets(APK_PAIR_UDP_DISCOVER_PORT, &[]);

    let deadline = Instant::now() + timeout.clamp(Duration::from_millis(400), Duration::from_secs(5));
    let mut last_probe = Instant::now() - Duration::from_secs(10);
    let mut found: HashMap<String, DiscoveredApkClient> = HashMap::new();
    let mut buf = [0u8; 2048];

    while Instant::now() < deadline {
        if last_probe.elapsed() >= Duration::from_millis(400) {
            for target in &targets {
                let _ = probe_sock.send_to(&probe_pkt, target);
            }
            last_probe = Instant::now();
        }

        // Drain probe replies
        if let Ok((len, src)) = probe_sock.recv_from(&mut buf) {
            ingest_apk_announcement(&buf[..len], src, &mut found);
        }

        // Drain passive announcements
        if let Some(ref ps) = passive_sock
            && let Ok((len, src)) = ps.recv_from(&mut buf)
        {
            ingest_apk_announcement(&buf[..len], src, &mut found);
        }
    }

    let mut list: Vec<DiscoveredApkClient> = found.into_values().collect();
    list.sort_by(|a, b| a.device_name.cmp(&b.device_name).then(a.ip.cmp(&b.ip)));
    Ok(list)
}

fn ingest_apk_announcement(
    raw: &[u8],
    src: SocketAddr,
    found: &mut HashMap<String, DiscoveredApkClient>,
) {
    let IpAddr::V4(src_v4) = src.ip() else {
        return;
    };
    if !is_lan_ipv4(src_v4) {
        return;
    }
    let Ok(ann) = serde_json::from_slice::<ApkPairAnnouncement>(raw) else {
        return;
    };
    if ann.magic != APK_PAIR_ANNOUNCE_MAGIC || ann.pair_tcp_port == 0 {
        return;
    }
    let Ok(pub_bytes) = decode_public_key(&ann.public_key) else {
        return;
    };
    let normalized_pub = encode_public_key(&pub_bytes);
    let expected_fp = public_key_fingerprint(&pub_bytes);
    if !ann.fingerprint.trim().is_empty() && ann.fingerprint.trim() != expected_fp {
        return;
    }
    let name = if ann.device_name.trim().is_empty() {
        "Android Device".to_string()
    } else {
        ann.device_name.trim().chars().take(64).collect()
    };

    found.insert(
        normalized_pub.clone(),
        DiscoveredApkClient {
            ip: src_v4.to_string(),
            device_name: name,
            public_key: normalized_pub,
            fingerprint: expected_fp,
            pair_tcp_port: ann.pair_tcp_port,
            nonce: ann.nonce,
        },
    );
}

/// Desktop-side encrypted Noise_IK handshake pushing the server's trusted Curve25519 key +
/// fresh 256-bit PSK directly to a discovered Android APK over LAN (zero plaintext secrets).
pub fn perform_lan_handshake_pair_to_apk(
    server_identity: &ControlIdentity,
    target_apk: &DiscoveredApkClient,
    grant: &LanPairGrantPayload,
    connect_timeout: Duration,
    approval_timeout: Duration,
) -> Result<LanPairAckPayload> {
    let ip: Ipv4Addr = target_apk
        .ip
        .trim()
        .parse()
        .context("invalid APK IPv4 address")?;
    if !is_lan_ipv4(ip) {
        bail!("refusing to run LAN handshake pair against non-LAN IP {}", ip);
    }
    let addr = SocketAddr::from((ip, target_apk.pair_tcp_port));
    let mut stream = TcpStream::connect_timeout(&addr, connect_timeout).with_context(|| {
        format!(
            "could not connect to Android APK pairing listener at {} (ensure 'Ready to Pair on WLAN' is active on the phone)",
            addr
        )
    })?;
    let _ = stream.set_nodelay(true);
    let _ = stream.set_write_timeout(Some(connect_timeout));
    let _ = stream.set_read_timeout(Some(approval_timeout));

    let server_priv = server_identity.private_key_bytes()?;
    let apk_pub = decode_public_key(&target_apk.public_key)?;

    let params: snow::params::NoiseParams = PAIR_NOISE_PATTERN.parse()?;
    let mut initiator = snow::Builder::new(params)
        .local_private_key(&server_priv)
        .remote_public_key(&apk_pub)
        .build_initiator()?;

    let mut msg1 = vec![0u8; MAX_PAIR_HANDSHAKE_LEN];
    let msg1_len = initiator.write_message(b"ELCH-PAIR-V1", &mut msg1)?;
    msg1.truncate(msg1_len);
    stream.write_all(&(msg1.len() as u16).to_be_bytes())?;
    stream.write_all(&msg1)?;
    stream.flush()?;

    let mut hdr = [0u8; 2];
    stream
        .read_exact(&mut hdr)
        .context("Android APK closed pairing handshake before responding")?;
    let msg2_len = u16::from_be_bytes(hdr) as usize;
    if msg2_len == 0 || msg2_len > MAX_PAIR_HANDSHAKE_LEN {
        bail!("invalid Noise_IK pairing msg2 length");
    }
    let mut msg2 = vec![0u8; msg2_len];
    stream.read_exact(&mut msg2)?;

    let mut ack_buf = [0u8; 64];
    initiator
        .read_message(&msg2, &mut ack_buf)
        .context("Android APK Noise_IK authentication failed")?;

    let mut transport = initiator.into_transport_mode()?;

    let grant_bytes = serde_json::to_vec(grant)?;
    write_noise_payload_sync(&mut stream, &mut transport, &grant_bytes)?;

    let ack_bytes = read_noise_payload_sync(&mut stream, &mut transport)
        .context("timed out waiting for you to tap 'Trust & Accept' on the Android phone")?;
    let ack: LanPairAckPayload =
        serde_json::from_slice(&ack_bytes).context("invalid pairing ack JSON from Android APK")?;
    Ok(ack)
}

/// Android-side Noise_IK responder helper: authenticates the incoming PC handshake, decrypts the
/// pairing grant, cryptographically verifies `remote_static == grant.server_pubkey`, and returns
/// the verified grant + transport channel ready to send the user's Accept/Reject decision.
pub fn apk_receive_lan_pair_handshake(
    apk_identity: &ControlIdentity,
    stream: &mut TcpStream,
) -> Result<(snow::TransportState, LanPairGrantPayload)> {
    let mut hdr = [0u8; 2];
    stream.read_exact(&mut hdr)?;
    let msg1_len = u16::from_be_bytes(hdr) as usize;
    if msg1_len == 0 || msg1_len > MAX_PAIR_HANDSHAKE_LEN {
        bail!("invalid pairing msg1 length");
    }
    let mut msg1 = vec![0u8; msg1_len];
    stream.read_exact(&mut msg1)?;

    let apk_priv = apk_identity.private_key_bytes()?;
    let params: snow::params::NoiseParams = PAIR_NOISE_PATTERN.parse()?;
    let mut responder = snow::Builder::new(params)
        .local_private_key(&apk_priv)
        .build_responder()?;

    let mut hello = [0u8; 64];
    let hello_len = responder
        .read_message(&msg1, &mut hello)
        .context("Noise_IK pairing msg1 failed")?;
    if &hello[..hello_len] != b"ELCH-PAIR-V1" {
        bail!("unexpected pairing hello payload");
    }

    let remote_static = responder
        .get_remote_static()
        .ok_or_else(|| anyhow::anyhow!("missing PC static public key"))?
        .to_vec();

    let mut msg2 = vec![0u8; MAX_PAIR_HANDSHAKE_LEN];
    let msg2_len = responder.write_message(b"ELCH-PAIR-ACK", &mut msg2)?;
    msg2.truncate(msg2_len);
    stream.write_all(&(msg2.len() as u16).to_be_bytes())?;
    stream.write_all(&msg2)?;
    stream.flush()?;

    let mut transport = responder.into_transport_mode()?;
    let grant_bytes = read_noise_payload_sync(stream, &mut transport)?;
    let mut grant: LanPairGrantPayload =
        serde_json::from_slice(&grant_bytes).context("invalid pairing grant JSON")?;

    // Cryptographically prove the PC holds the private key matching grant.server_pubkey!
    let declared_pub = decode_public_key(&grant.server_pubkey)?;
    if remote_static.as_slice() != declared_pub.as_slice() {
        bail!("pairing spoof rejected: Noise static key does not match declared server_pubkey");
    }

    let psk_blob = grant.to_pairing_blob()?;
    let psk_bytes = psk_blob.psk_bytes()?;
    let apk_pub = apk_identity.public_key_bytes()?;
    grant.server_fingerprint = public_key_fingerprint(&declared_pub);
    grant.sas_code = compute_pairing_sas(&declared_pub, &apk_pub, &psk_bytes);

    Ok((transport, grant))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control_rpc::{
        AuthorizedClientsStore, ControlRequest, ControlResponse, ReplayCache,
        send_control_request_sync_with_endpoint, server_process_noise_msg1,
    };
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn wireless_lan_pair_handshake_establishes_key_pinned_trust_surviving_ip_change() {
        let server_id = ControlIdentity::generate().unwrap();
        let apk_id = ControlIdentity::generate().unwrap();

        let mut store = AuthorizedClientsStore::default();
        let entry = store
            .authorize_client("Test Android Phone", &apk_id.public_key, ControlScope::Admin)
            .unwrap();

        let pair_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let pair_port = pair_listener.local_addr().unwrap().port();

        let apk_id_bg = apk_id.clone();
        let (blob_tx, blob_rx) = std::sync::mpsc::channel::<PairingBlob>();

        // Phone side awaits encrypted Noise_IK pairing grant and accepts it
        let apk_thread = thread::spawn(move || {
            let (mut sock, _) = pair_listener.accept().unwrap();
            let (mut transport, grant) = apk_receive_lan_pair_handshake(&apk_id_bg, &mut sock).unwrap();
            let ack = LanPairAckPayload {
                accepted: true,
                sas_code: grant.sas_code.clone(),
                message: "Trusted".to_string(),
            };
            let ack_bytes = serde_json::to_vec(&ack).unwrap();
            write_noise_payload_sync(&mut sock, &mut transport, &ack_bytes).unwrap();
            blob_tx.send(grant.to_pairing_blob().unwrap()).unwrap();
        });

        let sas = compute_pairing_sas(
            &server_id.public_key_bytes().unwrap(),
            &apk_id.public_key_bytes().unwrap(),
            &entry.psk_bytes().unwrap(),
        );
        let target_apk = DiscoveredApkClient {
            ip: "127.0.0.1".to_string(),
            device_name: "Test Android Phone".to_string(),
            public_key: apk_id.public_key.clone(),
            fingerprint: apk_id.fingerprint.clone(),
            pair_tcp_port: pair_port,
            nonce: "test".to_string(),
        };
        // Notice: grant initially advertises an old/stale IP (192.0.2.71:9999)
        let grant = LanPairGrantPayload {
            server_label: "Linux Server".to_string(),
            server_pubkey: server_id.public_key.clone(),
            server_fingerprint: server_id.fingerprint.clone(),
            server_host: "192.0.2.71".to_string(),
            control_port: 9999,
            psk_b64: entry.psk_b64.clone(),
            scope: ControlScope::Admin,
            sas_code: sas.clone(),
        };

        let ack = perform_lan_handshake_pair_to_apk(
            &server_id,
            &target_apk,
            &grant,
            Duration::from_secs(2),
            Duration::from_secs(5),
        )
        .unwrap();
        assert!(ack.accepted);
        assert_eq!(ack.sas_code, sas);
        apk_thread.join().unwrap();

        let saved_blob = blob_rx.recv().unwrap();

        // Later, router changes IP / exposed tunnel runs on a brand new port -> trust STILL works by key!
        let rpc_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let new_tunnel_port = rpc_listener.local_addr().unwrap().port();
        let srv_priv = server_id.private_key_bytes().unwrap();
        let store_bg = store.clone();
        let rpc_srv = thread::spawn(move || {
            let (mut sock, _) = rpc_listener.accept().unwrap();
            let mut hdr = [0u8; 2];
            sock.read_exact(&mut hdr).unwrap();
            let mut msg1 = vec![0u8; u16::from_be_bytes(hdr) as usize];
            sock.read_exact(&mut msg1).unwrap();
            let replay = ReplayCache::new();
            let (mut transport, _cli, msg2) =
                server_process_noise_msg1(&srv_priv, &store_bg, &replay, &msg1).unwrap();
            sock.write_all(&(msg2.len() as u16).to_be_bytes()).unwrap();
            sock.write_all(&msg2).unwrap();
            let req_bytes = read_noise_payload_sync(&mut sock, &mut transport).unwrap();
            let req: ControlRequest = serde_json::from_slice(&req_bytes).unwrap();
            let resp = ControlResponse::ok(req.method_name(), serde_json::json!({"ok": true}));
            write_noise_payload_sync(&mut sock, &mut transport, &serde_json::to_vec(&resp).unwrap())
                .unwrap();
        });

        let resp = send_control_request_sync_with_endpoint(
            &apk_id,
            &saved_blob,
            Some("127.0.0.1"),
            Some(new_tunnel_port),
            &ControlRequest::Ping,
            Duration::from_secs(2),
        )
        .unwrap();
        assert!(resp.ok);
        rpc_srv.join().unwrap();
    }
}
