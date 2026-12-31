use crate::state::AppState;
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use tokio::net::UdpSocket;
use tokio::sync::Notify;
use tracing::{info, warn};

pub const DEFAULT_LAN_DISCOVERY_PORT: u16 = 18089;
pub const LAN_DISCOVERY_MULTICAST_V4: Ipv4Addr = Ipv4Addr::new(239, 255, 77, 88);
pub const SEEK_MAGIC: &str = "IDOLFESTIVE_SEEK_V1";
pub const HOST_MAGIC: &str = "IDOLFESTIVE_HOST_V1";

#[derive(Debug, Clone, Deserialize)]
struct SeekPacket {
    magic: String,
    #[serde(default)]
    nonce: String,
    #[serde(default)]
    lan_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostBeaconReply {
    pub magic: String,
    pub nonce: String,
    pub service: String,
    pub group_name: String,
    pub http_port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_rpc_port: Option<u16>,
    pub region_mode: String,
    pub lan_only: bool,
}

/// Strictly allows private RFC 1918 LAN, link-local, and loopback IPv4 addresses.
/// Rejects public internet, multicast, unspecified, and broadcast source addresses.
pub fn is_lan_only_ipv4(ip: Ipv4Addr) -> bool {
    if ip.is_unspecified() || ip.is_broadcast() || ip.is_multicast() {
        return false;
    }
    ip.is_private() || ip.is_link_local() || ip.is_loopback()
}

pub fn resolve_lan_discovery_port() -> u16 {
    std::env::var("IDOLFESTIVE_LAN_DISCOVERY_PORT")
        .ok()
        .and_then(|v| v.trim().parse::<u16>().ok())
        .filter(|&p| p >= 1024)
        .unwrap_or(DEFAULT_LAN_DISCOVERY_PORT)
}

/// Spawns the strictly LAN-only UDP discovery beacon (IP TTL = 1) alongside `idolfestive-server`.
/// Replies only to private LAN/loopback peers so discovery traffic never escapes to the internet.
pub fn spawn_lan_discovery_beacon(
    state: Arc<AppState>,
    http_bind_addr: SocketAddr,
    shutdown: Arc<Notify>,
) -> Option<tokio::task::JoinHandle<()>> {
    if http_bind_addr.ip().is_loopback() {
        info!(
            "LAN discovery beacon disabled because HTTP listener {} is loopback-only",
            http_bind_addr
        );
        return None;
    }

    let discovery_port = resolve_lan_discovery_port();
    let http_port = http_bind_addr.port();

    Some(tokio::spawn(async move {
        let bind_addr = SocketAddr::from((Ipv4Addr::UNSPECIFIED, discovery_port));
        let socket = match UdpSocket::bind(bind_addr).await {
            Ok(sock) => sock,
            Err(err) => {
                warn!(
                    port = discovery_port,
                    error = %err,
                    "Could not bind LAN discovery UDP beacon (HTTP server continues normally)"
                );
                return;
            }
        };

        // Enforce hop limit = 1 at the IP header so replies cannot be routed beyond the local LAN.
        let _ = socket.set_ttl(1);
        let _ = socket.set_multicast_ttl_v4(1);
        let _ = socket.set_broadcast(true);
        let _ = socket.join_multicast_v4(LAN_DISCOVERY_MULTICAST_V4, Ipv4Addr::UNSPECIFIED);

        info!(
            udp_port = discovery_port,
            multicast = %LAN_DISCOVERY_MULTICAST_V4,
            http_port = http_port,
            "LAN-only discovery beacon active (TTL=1, private LAN peers only)"
        );

        run_beacon_loop(socket, state, http_port, shutdown).await;
    }))
}

async fn run_beacon_loop(
    socket: UdpSocket,
    state: Arc<AppState>,
    http_port: u16,
    shutdown: Arc<Notify>,
) {
    let mut buf = [0u8; 1024];
    loop {
        let recv = tokio::select! {
            _ = shutdown.notified() => break,
            r = socket.recv_from(&mut buf) => r,
        };
        let Ok((len, src)) = recv else {
            continue;
        };
        let IpAddr::V4(src_v4) = src.ip() else {
            continue;
        };
        if !is_lan_only_ipv4(src_v4) {
            continue;
        }
        let Ok(seek) = serde_json::from_slice::<SeekPacket>(&buf[..len]) else {
            continue;
        };
        if seek.magic != SEEK_MAGIC || !seek.lan_only {
            continue;
        }
        let nonce: String = seek.nonce.chars().take(64).collect();
        let group_name = state
            .userdata
            .get_notice_profile()
            .map(|p| p.effective_group_name().to_string())
            .unwrap_or_else(|_| "IdolFestive Private Server".to_string());

        let control_rpc_port = {
            let cfg = state.config.read();
            if cfg.control_rpc_enabled {
                cfg.control_rpc_address
                    .trim()
                    .parse::<SocketAddr>()
                    .ok()
                    .filter(|a| !a.ip().is_loopback())
                    .map(|a| a.port())
            } else {
                None
            }
        };

        let reply = HostBeaconReply {
            magic: HOST_MAGIC.to_string(),
            nonce,
            service: "idolfestive".to_string(),
            group_name,
            http_port,
            control_rpc_port,
            region_mode: state.region_init_mode.to_string(),
            lan_only: true,
        };
        if let Ok(payload) = serde_json::to_vec(&reply) {
            let _ = socket.send_to(&payload, src).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lan_only_ipv4_filter_blocks_public_internet_addresses() {
        assert!(is_lan_only_ipv4(Ipv4Addr::new(192, 168, 1, 50)));
        assert!(is_lan_only_ipv4(Ipv4Addr::new(10, 0, 0, 5)));
        assert!(is_lan_only_ipv4(Ipv4Addr::new(172, 16, 10, 2)));
        assert!(is_lan_only_ipv4(Ipv4Addr::new(172, 31, 255, 1)));
        assert!(is_lan_only_ipv4(Ipv4Addr::new(169, 254, 10, 20)));
        assert!(is_lan_only_ipv4(Ipv4Addr::new(127, 0, 0, 1)));

        assert!(!is_lan_only_ipv4(Ipv4Addr::new(1, 1, 1, 1)));
        assert!(!is_lan_only_ipv4(Ipv4Addr::new(8, 8, 8, 8)));
        assert!(!is_lan_only_ipv4(Ipv4Addr::new(172, 32, 0, 1)));
        assert!(!is_lan_only_ipv4(Ipv4Addr::new(100, 64, 0, 5)));
        assert!(!is_lan_only_ipv4(Ipv4Addr::new(239, 255, 77, 88)));
        assert!(!is_lan_only_ipv4(Ipv4Addr::new(255, 255, 255, 255)));
        assert!(!is_lan_only_ipv4(Ipv4Addr::new(0, 0, 0, 0)));
    }
}
