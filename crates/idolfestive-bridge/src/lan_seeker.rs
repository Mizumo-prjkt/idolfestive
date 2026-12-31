use crate::config::UpstreamEndpoint;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket as StdUdpSocket};
use std::time::{Duration, Instant};
use tokio::net::{TcpStream, UdpSocket};
use tokio::task::JoinSet;

pub const DEFAULT_LAN_DISCOVERY_PORT: u16 = 18089;
pub const LAN_DISCOVERY_MULTICAST_V4: Ipv4Addr = Ipv4Addr::new(239, 255, 77, 88);
pub const SEEK_MAGIC: &str = "IDOLFESTIVE_SEEK_V1";
pub const HOST_MAGIC: &str = "IDOLFESTIVE_HOST_V1";
const DEFAULT_IDOLFESTIVE_HTTP_PORT: u16 = 8080;

#[derive(Debug, Clone, Serialize)]
struct SeekPacket {
    magic: &'static str,
    nonce: String,
    lan_only: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct HostBeaconReply {
    magic: String,
    #[serde(default)]
    nonce: String,
    #[serde(default)]
    service: String,
    #[serde(default)]
    group_name: String,
    #[serde(default)]
    http_port: u16,
    #[serde(default)]
    region_mode: String,
    #[serde(default)]
    lan_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DiscoveredLanHost {
    pub ip: String,
    pub port: u16,
    pub url: String,
    pub group_name: String,
    pub region_mode: String,
    pub latency_ms: f64,
    pub via: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LanSeekStatus {
    Found,
    RouterIsolated,
    NotFound,
    NonLanNetwork,
    Disabled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LanSeekReport {
    pub status: LanSeekStatus,
    pub lan_only_enforced: bool,
    pub local_ip: Option<String>,
    pub gateway_ip: Option<String>,
    pub gateway_reachable: bool,
    pub subnet_broadcast: Option<String>,
    pub udp_replies: usize,
    pub peer_rst_responses: usize,
    pub arp_peer_count: Option<usize>,
    pub router_isolation_suspected: bool,
    pub discovered: Vec<DiscoveredLanHost>,
    pub headline: String,
    pub guidance: String,
}

#[derive(Debug, Clone, Default)]
pub struct LocalLanInfo {
    pub iface: Option<String>,
    pub local_ip: Option<Ipv4Addr>,
    pub gateway_ip: Option<Ipv4Addr>,
    pub subnet_mask: Option<Ipv4Addr>,
    pub subnet_broadcast: Option<Ipv4Addr>,
}

/// Strictly allows RFC 1918 private LAN, link-local, and loopback IPv4 addresses.
/// Public internet addresses are always rejected so the seeker can never escape to the internet.
pub fn is_lan_only_ipv4(ip: Ipv4Addr) -> bool {
    if ip.is_unspecified() || ip.is_broadcast() || ip.is_multicast() {
        return false;
    }
    ip.is_private() || ip.is_link_local() || ip.is_loopback()
}

/// Strictly allows non-loopback private LAN or link-local IPv4 addresses (Wi-Fi / Ethernet LAN).
pub fn is_private_lan_ipv4(ip: Ipv4Addr) -> bool {
    if ip.is_unspecified() || ip.is_broadcast() || ip.is_multicast() || ip.is_loopback() {
        return false;
    }
    ip.is_private() || ip.is_link_local()
}

/// Parses a little-endian 8-hex-digit IPv4 field from Linux/Android `/proc/net/route`.
fn parse_proc_hex_ipv4(hex_str: &str) -> Option<Ipv4Addr> {
    let raw = u32::from_str_radix(hex_str.trim(), 16).ok()?;
    Some(Ipv4Addr::from(raw.to_le_bytes()))
}

/// Inspects `/proc/net/route` and the kernel routing table (via zero-packet UDP connect)
/// to determine the active private LAN IPv4, default gateway, and subnet broadcast address.
pub fn inspect_local_lan_network() -> LocalLanInfo {
    let mut info = LocalLanInfo::default();

    if let Ok(content) = std::fs::read_to_string("/proc/net/route") {
        let mut subnet_candidates: Vec<(String, Ipv4Addr, Ipv4Addr)> = Vec::new();
        for line in content.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() < 8 {
                continue;
            }
            let iface = cols[0];
            let dest = match parse_proc_hex_ipv4(cols[1]) {
                Some(ip) => ip,
                None => continue,
            };
            let gw = match parse_proc_hex_ipv4(cols[2]) {
                Some(ip) => ip,
                None => continue,
            };
            let flags = u32::from_str_radix(cols[3], 16).unwrap_or(0);
            let mask = match parse_proc_hex_ipv4(cols[7]) {
                Some(ip) => ip,
                None => continue,
            };
            // RTF_UP (0x1)
            if (flags & 0x1) == 0 {
                continue;
            }
            // Default route (Destination == 0.0.0.0, RTF_GATEWAY 0x2)
            if dest == Ipv4Addr::UNSPECIFIED && (flags & 0x2) != 0 && is_private_lan_ipv4(gw) {
                if info.gateway_ip.is_none() {
                    info.gateway_ip = Some(gw);
                    info.iface = Some(iface.to_string());
                }
            } else if gw == Ipv4Addr::UNSPECIFIED
                && dest != Ipv4Addr::UNSPECIFIED
                && mask != Ipv4Addr::UNSPECIFIED
                && is_private_lan_ipv4(dest)
            {
                subnet_candidates.push((iface.to_string(), dest, mask));
            }
        }

        if let Some(ref gw_iface) = info.iface {
            if let Some((_, net, mask)) = subnet_candidates
                .iter()
                .find(|(iface, _, _)| iface == gw_iface)
            {
                info.subnet_mask = Some(*mask);
                let bcast_u32 = u32::from(*net) | !u32::from(*mask);
                info.subnet_broadcast = Some(Ipv4Addr::from(bcast_u32));
            }
        } else if let Some((iface, net, mask)) = subnet_candidates.first() {
            info.iface = Some(iface.clone());
            info.subnet_mask = Some(*mask);
            let bcast_u32 = u32::from(*net) | !u32::from(*mask);
            info.subnet_broadcast = Some(Ipv4Addr::from(bcast_u32));
        }
    }

    // Ask the OS routing table for our local private LAN IP without sending any packet.
    let probe_targets: Vec<Ipv4Addr> = [
        info.gateway_ip,
        Some(Ipv4Addr::new(192, 168, 255, 254)),
        Some(Ipv4Addr::new(10, 255, 255, 254)),
        Some(Ipv4Addr::new(172, 16, 255, 254)),
    ]
    .into_iter()
    .flatten()
    .collect();

    for target in probe_targets {
        if let Ok(sock) = StdUdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
            && sock.connect(SocketAddr::from((target, 9))).is_ok()
            && let Ok(SocketAddr::V4(local)) = sock.local_addr()
            && is_private_lan_ipv4(*local.ip())
        {
            info.local_ip = Some(*local.ip());
            break;
        }
    }

    // If we know the local IP and mask (or default /24), derive directed broadcast if missing.
    if info.subnet_broadcast.is_none()
        && let Some(local) = info.local_ip
    {
        let mask = info.subnet_mask.unwrap_or(Ipv4Addr::new(255, 255, 255, 0));
        let bcast_u32 = (u32::from(local) & u32::from(mask)) | !u32::from(mask);
        info.subnet_broadcast = Some(Ipv4Addr::from(bcast_u32));
    }

    info
}

/// Reads visible non-gateway LAN IPv4 peers from `/proc/net/arp` (best-effort; Android 10+ may restrict).
fn read_arp_lan_peers(local_ip: Option<Ipv4Addr>, gateway_ip: Option<Ipv4Addr>) -> Option<Vec<Ipv4Addr>> {
    let raw = std::fs::read_to_string("/proc/net/arp").ok()?;
    let mut peers = Vec::new();
    for line in raw.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 4 {
            continue;
        }
        let Ok(ip) = cols[0].parse::<Ipv4Addr>() else {
            continue;
        };
        let flags = u32::from_str_radix(cols[2].trim_start_matches("0x"), 16).unwrap_or(0);
        let mac = cols[3];
        if flags == 0 || mac == "00:00:00:00:00:00" {
            continue;
        }
        if Some(ip) == local_ip || Some(ip) == gateway_ip || !is_private_lan_ipv4(ip) {
            continue;
        }
        if !peers.contains(&ip) {
            peers.push(ip);
        }
    }
    Some(peers)
}

fn generate_seek_nonce() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(1);
    format!("{:016x}{:08x}", nanos as u64, std::process::id())
}

async fn verify_idolfestive_healthz(
    client: &reqwest::Client,
    ip: Ipv4Addr,
    port: u16,
    fallback_group: Option<String>,
    fallback_region: Option<String>,
    via: &str,
) -> Option<DiscoveredLanHost> {
    if !is_lan_only_ipv4(ip) || port == 0 {
        return None;
    }
    let base_url = format!("http://{}:{}", ip, port);
    let health_url = format!("{}/healthz", base_url);
    let started = Instant::now();
    let resp = client.get(&health_url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let latency_ms = started.elapsed().as_secs_f64() * 1000.0;
    let body = resp.bytes().await.ok()?;
    let json_val: serde_json::Value = serde_json::from_slice(&body).ok()?;
    if json_val.get("service").and_then(|v| v.as_str()) != Some("idolfestive") {
        return None;
    }
    let region_mode = json_val
        .get("region_mode")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned)
        .or(fallback_region)
        .unwrap_or_else(|| "en".to_string());
    let group_name = fallback_group
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("IdolFestive LAN ({})", ip));

    Some(DiscoveredLanHost {
        ip: ip.to_string(),
        port,
        url: base_url,
        group_name,
        region_mode,
        latency_ms,
        via: via.to_string(),
    })
}

async fn probe_gateway_reachable(gateway: Ipv4Addr) -> bool {
    if !is_private_lan_ipv4(gateway) {
        return false;
    }
    let mut set: JoinSet<bool> = JoinSet::new();
    for port in [80u16, 443, 53] {
        set.spawn(async move {
            let addr = SocketAddr::from((gateway, port));
            match tokio::time::timeout(Duration::from_millis(350), TcpStream::connect(addr)).await {
                Ok(Ok(_)) => true,
                // TCP RST from the router itself proves the router is reachable on LAN!
                Ok(Err(err)) if err.kind() == ErrorKind::ConnectionRefused => true,
                _ => false,
            }
        });
    }
    while let Some(res) = set.join_next().await {
        if matches!(res, Ok(true)) {
            set.abort_all();
            return true;
        }
    }
    false
}

fn extract_private_lan_host_port(url: &str) -> Option<(Ipv4Addr, u16)> {
    let rest = url
        .trim()
        .strip_prefix("http://")
        .or_else(|| url.trim().strip_prefix("https://"))?;
    let authority = rest.split('/').next()?;
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().ok()?),
        None => (authority, DEFAULT_IDOLFESTIVE_HTTP_PORT),
    };
    let ip: Ipv4Addr = host.parse().ok()?;
    if is_private_lan_ipv4(ip) {
        Some((ip, port))
    } else {
        None
    }
}

fn build_lan_peer_sample(
    lan_info: &LocalLanInfo,
    arp_peers: Option<&[Ipv4Addr]>,
    existing_endpoints: &[UpstreamEndpoint],
) -> Vec<(Ipv4Addr, u16)> {
    let mut seen: HashSet<(Ipv4Addr, u16)> = HashSet::new();
    let mut targets: Vec<(Ipv4Addr, u16)> = Vec::new();
    let mut push = |ip: Ipv4Addr, port: u16| {
        if !is_private_lan_ipv4(ip)
            || Some(ip) == lan_info.local_ip
            || Some(ip) == lan_info.gateway_ip
        {
            return;
        }
        if seen.insert((ip, port)) && targets.len() < 16 {
            targets.push((ip, port));
        }
    };

    // 1. Previously configured LAN endpoints (highest priority)
    for ep in existing_endpoints {
        if let Some((ip, port)) = extract_private_lan_host_port(&ep.normalized_url()) {
            push(ip, port);
        }
    }

    // 2. ARP-visible neighbors on the same LAN
    if let Some(peers) = arp_peers {
        for &ip in peers {
            push(ip, DEFAULT_IDOLFESTIVE_HTTP_PORT);
        }
    }

    // 3. Gentle deterministic sample of nearby / common host IDs in our own /24 LAN
    if let Some(local) = lan_info.local_ip {
        let [a, b, c, d] = local.octets();
        let neighbors = [
            d.saturating_sub(1),
            d.saturating_add(1),
            d.saturating_sub(2),
            d.saturating_add(2),
            2,
            10,
            20,
            50,
            100,
            101,
            150,
            200,
        ];
        for last in neighbors {
            if last == 0 || last == 255 || last == d {
                continue;
            }
            push(Ipv4Addr::new(a, b, c, last), DEFAULT_IDOLFESTIVE_HTTP_PORT);
        }
    }

    targets
}

/// Runs the strictly LAN-only Host Seeker (UDP TTL=1 broadcast/multicast + local subnet peer/isolation check).
/// Never probes or escapes to the public internet.
pub async fn seek_lan_hosts(
    discovery_port: u16,
    listen_addr: &str,
    existing_endpoints: &[UpstreamEndpoint],
    include_loopback: bool,
) -> LanSeekReport {
    let lan_info = inspect_local_lan_network();
    let local_ip_str = lan_info.local_ip.map(|ip| ip.to_string());
    let gateway_ip_str = lan_info.gateway_ip.map(|ip| ip.to_string());
    let broadcast_str = lan_info.subnet_broadcast.map(|ip| ip.to_string());

    let health_client = reqwest::Client::builder()
        .timeout(Duration::from_millis(900))
        .connect_timeout(Duration::from_millis(600))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    // Step 1: Strictly LAN-only UDP discovery (TTL = 1, private LAN + optional loopback).
    let nonce = generate_seek_nonce();
    let mut udp_candidates: Vec<(Ipv4Addr, u16, String, String)> = Vec::new();
    let mut seen_candidates: HashSet<(Ipv4Addr, u16)> = HashSet::new();

    if let Ok(socket) = UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))).await {
        let _ = socket.set_broadcast(true);
        let _ = socket.set_ttl(1);
        let _ = socket.set_multicast_ttl_v4(1);

        let seek_bytes = serde_json::to_vec(&SeekPacket {
            magic: SEEK_MAGIC,
            nonce: nonce.clone(),
            lan_only: true,
        })
        .unwrap_or_default();

        let mut dests: Vec<SocketAddr> = Vec::new();
        if let Some(bcast) = lan_info.subnet_broadcast {
            dests.push(SocketAddr::from((bcast, discovery_port)));
        }
        dests.push(SocketAddr::from((Ipv4Addr::BROADCAST, discovery_port)));
        dests.push(SocketAddr::from((LAN_DISCOVERY_MULTICAST_V4, discovery_port)));
        if include_loopback {
            dests.push(SocketAddr::from((Ipv4Addr::LOCALHOST, discovery_port)));
        }

        // Send two quick bursts to overcome Wi-Fi broadcast jitter while staying under ~650 ms.
        for burst in 0..2 {
            for &dest in &dests {
                let _ = socket.send_to(&seek_bytes, dest).await;
            }
            let listen_window = if burst == 0 {
                Duration::from_millis(240)
            } else {
                Duration::from_millis(380)
            };
            let deadline = Instant::now() + listen_window;
            let mut buf = [0u8; 1024];
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                match tokio::time::timeout(remaining, socket.recv_from(&mut buf)).await {
                    Ok(Ok((len, src))) => {
                        let IpAddr::V4(src_v4) = src.ip() else {
                            continue;
                        };
                        if !is_lan_only_ipv4(src_v4) {
                            continue;
                        }
                        if !include_loopback && src_v4.is_loopback() {
                            continue;
                        }
                        let Ok(reply) = serde_json::from_slice::<HostBeaconReply>(&buf[..len])
                        else {
                            continue;
                        };
                        if reply.magic != HOST_MAGIC
                            || reply.nonce != nonce
                            || reply.service != "idolfestive"
                            || !reply.lan_only
                            || reply.http_port == 0
                        {
                            continue;
                        }
                        if seen_candidates.insert((src_v4, reply.http_port)) {
                            udp_candidates.push((
                                src_v4,
                                reply.http_port,
                                reply.group_name,
                                reply.region_mode,
                            ));
                        }
                    }
                    _ => break,
                }
            }
            if !udp_candidates.is_empty() {
                break;
            }
        }
    }

    let udp_replies = udp_candidates.len();
    let mut discovered: Vec<DiscoveredLanHost> = Vec::new();
    if !udp_candidates.is_empty() {
        let mut verify_set: JoinSet<Option<DiscoveredLanHost>> = JoinSet::new();
        for (ip, port, group_name, region_mode) in udp_candidates {
            let client = health_client.clone();
            verify_set.spawn(async move {
                verify_idolfestive_healthz(
                    &client,
                    ip,
                    port,
                    Some(group_name),
                    Some(region_mode),
                    "udp_lan_beacon",
                )
                .await
            });
        }
        while let Some(joined) = verify_set.join_next().await {
            if let Ok(Some(host)) = joined {
                discovered.push(host);
            }
        }
    }

    if !discovered.is_empty() {
        discovered.sort_by(|a, b| {
            a.latency_ms
                .partial_cmp(&b.latency_ms)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let first = &discovered[0];
        return LanSeekReport {
            status: LanSeekStatus::Found,
            lan_only_enforced: true,
            local_ip: local_ip_str,
            gateway_ip: gateway_ip_str,
            gateway_reachable: true,
            subnet_broadcast: broadcast_str,
            udp_replies,
            peer_rst_responses: 0,
            arp_peer_count: None,
            router_isolation_suspected: false,
            headline: format!("Found LAN server: {} ({})", first.group_name, first.url),
            guidance: "Connected strictly over your local LAN (TTL=1, never escapes to the public internet). Keep your private server local to your Wi-Fi / LAN.".to_string(),
            discovered,
        };
    }

    // If the phone does not have a private LAN IPv4 (e.g., mobile data / WAN-only), stop here.
    if lan_info.local_ip.is_none() {
        return LanSeekReport {
            status: LanSeekStatus::NonLanNetwork,
            lan_only_enforced: true,
            local_ip: None,
            gateway_ip: gateway_ip_str,
            gateway_reachable: false,
            subnet_broadcast: None,
            udp_replies,
            peer_rst_responses: 0,
            arp_peer_count: None,
            router_isolation_suspected: false,
            discovered: Vec::new(),
            headline: "Not on a private Wi-Fi / LAN network".to_string(),
            guidance: format!(
                "LAN Host Seeker stays strictly on your local LAN and will NOT scan or escape to the public internet. Connect to the same Wi-Fi network as your server, or open http://{}/_bridge/ to enter a server URL manually. DO NOT close the game while opening the browser!",
                listen_addr
            ),
        };
    }

    // Step 2: Check router gateway + bounded LAN peer probe to detect Router AP / Client Isolation
    // (and catch servers where UDP broadcast is blocked but TCP 8080 is reachable).
    let gateway_reachable = match lan_info.gateway_ip {
        Some(gw) => probe_gateway_reachable(gw).await,
        None => false,
    };
    let arp_peers = read_arp_lan_peers(lan_info.local_ip, lan_info.gateway_ip);
    let arp_peer_count = arp_peers.as_ref().map(|v| v.len());
    let sample_peers = build_lan_peer_sample(&lan_info, arp_peers.as_deref(), existing_endpoints);

    let mut peer_set: JoinSet<(Ipv4Addr, u16, bool, bool)> = JoinSet::new();
    for (ip, port) in sample_peers {
        peer_set.spawn(async move {
            let addr = SocketAddr::from((ip, port));
            match tokio::time::timeout(Duration::from_millis(320), TcpStream::connect(addr)).await {
                Ok(Ok(_)) => (ip, port, true, false),
                Ok(Err(err)) if err.kind() == ErrorKind::ConnectionRefused => {
                    (ip, port, false, true)
                }
                _ => (ip, port, false, false),
            }
        });
    }

    let mut tcp_open_peers: Vec<(Ipv4Addr, u16)> = Vec::new();
    let mut peer_rst_responses = 0usize;
    while let Some(joined) = peer_set.join_next().await {
        if let Ok((ip, port, is_open, is_rst)) = joined {
            if is_open {
                tcp_open_peers.push((ip, port));
            } else if is_rst {
                peer_rst_responses += 1;
            }
        }
    }

    // Verify any open TCP LAN peer on /healthz!
    for (ip, port) in tcp_open_peers {
        if let Some(host) = verify_idolfestive_healthz(
            &health_client,
            ip,
            port,
            None,
            None,
            "lan_tcp_probe",
        )
        .await
        {
            discovered.push(host);
        }
    }

    if !discovered.is_empty() {
        discovered.sort_by(|a, b| {
            a.latency_ms
                .partial_cmp(&b.latency_ms)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let first = &discovered[0];
        return LanSeekReport {
            status: LanSeekStatus::Found,
            lan_only_enforced: true,
            local_ip: local_ip_str,
            gateway_ip: gateway_ip_str,
            gateway_reachable,
            subnet_broadcast: broadcast_str,
            udp_replies,
            peer_rst_responses,
            arp_peer_count,
            router_isolation_suspected: false,
            headline: format!("Found LAN server: {} ({})", first.group_name, first.url),
            guidance: "Connected strictly over your local LAN (UDP broadcast was filtered, found via LAN-only probe). Keep your private server local and do not expose it to the public internet.".to_string(),
            discovered,
        };
    }

    // Router AP / Client Isolation check:
    // The router gateway responds on Wi-Fi, yet zero UDP LAN replies, zero ARP non-gateway peers
    // (when ARP is readable), and zero peer TCP RSTs came back from the subnet.
    let arp_shows_no_peers = arp_peer_count.unwrap_or(0) == 0;
    let router_isolation_suspected =
        gateway_reachable && udp_replies == 0 && peer_rst_responses == 0 && arp_shows_no_peers;

    if router_isolation_suspected {
        LanSeekReport {
            status: LanSeekStatus::RouterIsolated,
            lan_only_enforced: true,
            local_ip: local_ip_str,
            gateway_ip: gateway_ip_str,
            gateway_reachable,
            subnet_broadcast: broadcast_str,
            udp_replies,
            peer_rst_responses,
            arp_peer_count,
            router_isolation_suspected: true,
            discovered: Vec::new(),
            headline: "Router Client / AP Isolation detected on this Wi-Fi".to_string(),
            guidance: format!(
                "Your Wi-Fi router appears to isolate devices from each other, so automatic LAN discovery cannot see your server (and LAN Seeker will never escape to the public internet). Keep the game open in the background (DO NOT close the app), open http://{}/_bridge/ in your browser, and enter your server IP:port manually (or disable AP Isolation / use USB ADB).",
                listen_addr
            ),
        }
    } else {
        LanSeekReport {
            status: LanSeekStatus::NotFound,
            lan_only_enforced: true,
            local_ip: local_ip_str,
            gateway_ip: gateway_ip_str,
            gateway_reachable,
            subnet_broadcast: broadcast_str,
            udp_replies,
            peer_rst_responses,
            arp_peer_count,
            router_isolation_suspected: false,
            discovered: Vec::new(),
            headline: "No IdolFestive server found on this LAN".to_string(),
            guidance: format!(
                "Scanned local LAN only (TTL=1, never escapes to the internet). Make sure idolfestive is running on your PC/Termux and firewall allows TCP 8080 + UDP {}, or keep the game open in the background (DO NOT close the app) and open http://{}/_bridge/ to enter the server IP:port manually.",
                discovery_port, listen_addr
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::get;
    use tokio::net::TcpListener;

    #[test]
    fn lan_only_guard_never_allows_public_internet_ips() {
        assert!(is_lan_only_ipv4(Ipv4Addr::new(192, 168, 0, 10)));
        assert!(is_lan_only_ipv4(Ipv4Addr::new(10, 1, 2, 3)));
        assert!(is_lan_only_ipv4(Ipv4Addr::new(172, 20, 10, 4)));
        assert!(is_lan_only_ipv4(Ipv4Addr::new(127, 0, 0, 1)));
        assert!(!is_private_lan_ipv4(Ipv4Addr::new(127, 0, 0, 1)));

        assert!(!is_lan_only_ipv4(Ipv4Addr::new(8, 8, 8, 8)));
        assert!(!is_lan_only_ipv4(Ipv4Addr::new(1, 1, 1, 1)));
        assert!(!is_lan_only_ipv4(Ipv4Addr::new(104, 16, 132, 229)));
        assert!(!is_lan_only_ipv4(Ipv4Addr::new(255, 255, 255, 255)));
    }

    #[tokio::test]
    async fn lan_seeker_discovers_local_beacon_and_verifies_healthz() {
        // 1. Spawn mock HTTP /healthz identifying as idolfestive
        let http_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let http_port = http_listener.local_addr().unwrap().port();
        let app = axum::Router::new().route(
            "/healthz",
            get(|| async {
                axum::Json(serde_json::json!({
                    "status": "ok",
                    "service": "idolfestive",
                    "region_mode": "en"
                }))
            }),
        );
        let http_task = tokio::spawn(async move {
            let _ = axum::serve(http_listener, app).await;
        });

        // 2. Spawn mock UDP LAN beacon on ephemeral port
        let beacon_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let beacon_port = beacon_sock.local_addr().unwrap().port();
        let beacon_task = tokio::spawn(async move {
            let mut buf = [0u8; 512];
            if let Ok((len, src)) = beacon_sock.recv_from(&mut buf).await
                && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&buf[..len])
                && val["magic"] == SEEK_MAGIC
                && val["lan_only"] == true
            {
                let reply = serde_json::json!({
                    "magic": HOST_MAGIC,
                    "nonce": val["nonce"],
                    "service": "idolfestive",
                    "group_name": "Otonokizaka LAN",
                    "http_port": http_port,
                    "region_mode": "en",
                    "lan_only": true
                });
                let _ = beacon_sock
                    .send_to(&serde_json::to_vec(&reply).unwrap(), src)
                    .await;
            }
        });

        let report = seek_lan_hosts(beacon_port, "127.0.0.1:18088", &[], true).await;
        assert_eq!(report.status, LanSeekStatus::Found);
        assert!(report.lan_only_enforced);
        assert_eq!(report.discovered.len(), 1);
        assert_eq!(report.discovered[0].group_name, "Otonokizaka LAN");
        assert_eq!(
            report.discovered[0].url,
            format!("http://127.0.0.1:{}", http_port)
        );

        beacon_task.abort();
        http_task.abort();
    }
}
