use anyhow::{Context, Result};
use idolfestive_core::{
    APK_PAIR_ANNOUNCE_MAGIC, APK_PAIR_DISCOVER_MAGIC, APK_PAIR_MULTICAST_V4,
    APK_PAIR_UDP_ANNOUNCE_PORT, APK_PAIR_UDP_DISCOVER_PORT, ApkPairAnnouncement,
    ApkPairDiscoverPacket, ControlIdentity, LanPairAckPayload, apk_receive_lan_pair_handshake,
    collect_lan_broadcast_targets, is_lan_ipv4, write_noise_payload_sync,
};
use parking_lot::Mutex;
use rand::RngCore as _;
use serde::Serialize;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, UdpSocket};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

const CLIENT_IDENTITY_FILE: &str = "client_control_identity.json";
const PAIR_SESSION_TTL_SECS: u64 = 90;
const USER_DECISION_TIMEOUT_SECS: u64 = 45;

#[derive(Debug, Clone, Serialize)]
pub struct PendingPairOfferView {
    pub peer_ip: String,
    pub server_label: String,
    pub server_pubkey: String,
    pub server_fingerprint: String,
    pub server_host: String,
    pub control_port: u16,
    pub scope: String,
    pub sas_code: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct LanPairListenerStatus {
    pub listening: bool,
    pub device_name: String,
    pub tcp_port: u16,
    pub seconds_remaining: u64,
    pub pending_offer: Option<PendingPairOfferView>,
    pub accepted_pairing_blob: Option<String>,
    pub last_error: Option<String>,
}

struct ActivePairShared {
    device_name: String,
    tcp_port: u16,
    expires_at: Instant,
    stop: AtomicBool,
    pending_offer: Mutex<Option<PendingPairOfferView>>,
    decision_tx: Mutex<Option<Sender<bool>>>,
    accepted_pairing_blob: Mutex<Option<String>>,
    last_error: Mutex<Option<String>>,
}

static PAIR_SESSION: OnceLock<Mutex<Option<Arc<ActivePairShared>>>> = OnceLock::new();

fn session_cell() -> &'static Mutex<Option<Arc<ActivePairShared>>> {
    PAIR_SESSION.get_or_init(|| Mutex::new(None))
}

pub fn get_lan_pair_status() -> LanPairListenerStatus {
    let guard = session_cell().lock();
    let Some(s) = guard.as_ref() else {
        return LanPairListenerStatus {
            listening: false,
            device_name: String::new(),
            tcp_port: 0,
            seconds_remaining: 0,
            pending_offer: None,
            accepted_pairing_blob: None,
            last_error: None,
        };
    };
    let now = Instant::now();
    let remaining = if s.stop.load(Ordering::Relaxed) || now >= s.expires_at {
        0
    } else {
        s.expires_at.duration_since(now).as_secs()
    };
    let listening = !s.stop.load(Ordering::Relaxed) && remaining > 0;
    LanPairListenerStatus {
        listening,
        device_name: s.device_name.clone(),
        tcp_port: s.tcp_port,
        seconds_remaining: remaining,
        pending_offer: s.pending_offer.lock().clone(),
        accepted_pairing_blob: s.accepted_pairing_blob.lock().clone(),
        last_error: s.last_error.lock().clone(),
    }
}

pub fn stop_lan_pair_listener() -> LanPairListenerStatus {
    let prev = session_cell().lock().take();
    if let Some(s) = prev {
        s.stop.store(true, Ordering::Relaxed);
        if let Some(tx) = s.decision_tx.lock().take() {
            let _ = tx.send(false);
        }
    }
    get_lan_pair_status()
}

pub fn respond_lan_pair(accept: bool) -> Result<LanPairListenerStatus> {
    let session = session_cell()
        .lock()
        .clone()
        .ok_or_else(|| anyhow::anyhow!("no active pairing session"))?;
    let tx = session
        .decision_tx
        .lock()
        .take()
        .ok_or_else(|| anyhow::anyhow!("no pending incoming handshake to respond to"))?;
    let _ = tx.send(accept);
    if !accept {
        *session.pending_offer.lock() = None;
    }
    // Give the TCP worker a brief moment to commit the accepted blob & send ACK.
    std::thread::sleep(Duration::from_millis(80));
    Ok(get_lan_pair_status())
}

pub fn start_lan_pair_listener(
    workspace_root: &Path,
    device_name: &str,
    extra_broadcasts: Vec<String>,
) -> Result<LanPairListenerStatus> {
    let _ = stop_lan_pair_listener();

    let id_path = workspace_root.join(CLIENT_IDENTITY_FILE);
    let apk_id = ControlIdentity::load_or_create(&id_path)?;

    let tcp_listener = TcpListener::bind(SocketAddr::from((
        Ipv4Addr::UNSPECIFIED,
        APK_PAIR_UDP_DISCOVER_PORT,
    )))
    .or_else(|_| TcpListener::bind("0.0.0.0:0"))
    .context("failed binding TCP pairing listener")?;
    let tcp_port = tcp_listener.local_addr()?.port();
    let _ = tcp_listener.set_nonblocking(true);

    let clean_name = if device_name.trim().is_empty() {
        "Android Device".to_string()
    } else {
        device_name.trim().chars().take(48).collect()
    };

    let shared = Arc::new(ActivePairShared {
        device_name: clean_name.clone(),
        tcp_port,
        expires_at: Instant::now() + Duration::from_secs(PAIR_SESSION_TTL_SECS),
        stop: AtomicBool::new(false),
        pending_offer: Mutex::new(None),
        decision_tx: Mutex::new(None),
        accepted_pairing_blob: Mutex::new(None),
        last_error: Mutex::new(None),
    });
    *session_cell().lock() = Some(shared.clone());

    let mut nonce_bytes = [0u8; 6];
    rand::thread_rng().fill_bytes(&mut nonce_bytes);
    let announcement = ApkPairAnnouncement {
        magic: APK_PAIR_ANNOUNCE_MAGIC.to_string(),
        device_name: clean_name,
        public_key: apk_id.public_key.clone(),
        fingerprint: apk_id.fingerprint.clone(),
        pair_tcp_port: tcp_port,
        nonce: hex::encode(nonce_bytes),
    };
    let ann_bytes = serde_json::to_vec(&announcement)?;

    // Thread 1: UDP announcer + probe responder
    let shared_udp = shared.clone();
    std::thread::Builder::new()
        .name("idolfestive-apk-pair-udp".to_string())
        .spawn(move || {
            let udp = UdpSocket::bind(SocketAddr::from((
                Ipv4Addr::UNSPECIFIED,
                APK_PAIR_UDP_DISCOVER_PORT,
            )))
            .or_else(|_| UdpSocket::bind("0.0.0.0:0"));
            let Ok(sock) = udp else {
                return;
            };
            let _ = sock.set_broadcast(true);
            let _ = sock.set_ttl(1);
            let _ = sock.set_multicast_ttl_v4(1);
            let _ = sock.set_read_timeout(Some(Duration::from_millis(200)));
            let _ = sock.join_multicast_v4(&APK_PAIR_MULTICAST_V4, &Ipv4Addr::UNSPECIFIED);

            let announce_targets =
                collect_lan_broadcast_targets(APK_PAIR_UDP_ANNOUNCE_PORT, &extra_broadcasts);
            let mut last_bcast = Instant::now() - Duration::from_secs(10);
            let mut buf = [0u8; 1024];

            while !shared_udp.stop.load(Ordering::Relaxed) && Instant::now() < shared_udp.expires_at
            {
                if last_bcast.elapsed() >= Duration::from_millis(700) {
                    for target in &announce_targets {
                        let _ = sock.send_to(&ann_bytes, target);
                    }
                    last_bcast = Instant::now();
                }

                if let Ok((len, src)) = sock.recv_from(&mut buf)
                    && let IpAddr::V4(src_v4) = src.ip()
                    && is_lan_ipv4(src_v4)
                    && let Ok(pkt) = serde_json::from_slice::<ApkPairDiscoverPacket>(&buf[..len])
                    && pkt.magic == APK_PAIR_DISCOVER_MAGIC
                {
                    let _ = sock.send_to(&ann_bytes, src);
                }
            }
        })?;

    // Thread 2: TCP Noise_IK pairing receiver
    let shared_tcp = shared.clone();
    std::thread::Builder::new()
        .name("idolfestive-apk-pair-tcp".to_string())
        .spawn(move || {
            while !shared_tcp.stop.load(Ordering::Relaxed) && Instant::now() < shared_tcp.expires_at
            {
                let (mut stream, peer) = match tcp_listener.accept() {
                    Ok(v) => v,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(120));
                        continue;
                    }
                    Err(_) => break,
                };
                let IpAddr::V4(peer_v4) = peer.ip() else {
                    continue;
                };
                if !is_lan_ipv4(peer_v4) {
                    continue;
                }
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(8)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(8)));

                let (mut transport, grant) = match apk_receive_lan_pair_handshake(&apk_id, &mut stream) {
                    Ok(v) => v,
                    Err(err) => {
                        *shared_tcp.last_error.lock() =
                            Some(format!("Rejected pairing attempt from {}: {}", peer_v4, err));
                        continue;
                    }
                };

                let offer_view = PendingPairOfferView {
                    peer_ip: peer_v4.to_string(),
                    server_label: grant.server_label.clone(),
                    server_pubkey: grant.server_pubkey.clone(),
                    server_fingerprint: grant.server_fingerprint.clone(),
                    server_host: grant.server_host.clone(),
                    control_port: grant.control_port,
                    scope: grant.scope.as_str().to_string(),
                    sas_code: grant.sas_code.clone(),
                };

                let (tx, rx) = std::sync::mpsc::channel::<bool>();
                *shared_tcp.pending_offer.lock() = Some(offer_view);
                *shared_tcp.decision_tx.lock() = Some(tx);

                let accepted = rx
                    .recv_timeout(Duration::from_secs(USER_DECISION_TIMEOUT_SECS))
                    .unwrap_or(false);

                if accepted {
                    match grant.to_pairing_blob().and_then(|b| b.encode()) {
                        Ok(encoded_blob) => {
                            let ack = LanPairAckPayload {
                                accepted: true,
                                sas_code: grant.sas_code.clone(),
                                message: "Trusted and saved by Android APK".to_string(),
                            };
                            if let Ok(bytes) = serde_json::to_vec(&ack) {
                                let _ = write_noise_payload_sync(&mut stream, &mut transport, &bytes);
                            }
                            *shared_tcp.accepted_pairing_blob.lock() = Some(encoded_blob);
                            *shared_tcp.pending_offer.lock() = None;
                            shared_tcp.stop.store(true, Ordering::Relaxed);
                            break;
                        }
                        Err(err) => {
                            *shared_tcp.last_error.lock() = Some(err.to_string());
                        }
                    }
                } else {
                    let ack = LanPairAckPayload {
                        accepted: false,
                        sas_code: grant.sas_code.clone(),
                        message: "Rejected by user on Android phone".to_string(),
                    };
                    if let Ok(bytes) = serde_json::to_vec(&ack) {
                        let _ = write_noise_payload_sync(&mut stream, &mut transport, &bytes);
                    }
                    *shared_tcp.pending_offer.lock() = None;
                }
            }
            shared_tcp.stop.store(true, Ordering::Relaxed);
        })?;

    Ok(get_lan_pair_status())
}
