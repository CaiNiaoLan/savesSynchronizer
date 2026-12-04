//! Lightweight LAN discovery using UDP broadcast.
//!
//! The server answers a magic probe with its name, version and TCP port.
//! This avoids external discovery dependencies and works on typical flat LANs.

use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const DEFAULT_DISCOVERY_PORT: u16 = 8788;
const MAGIC: &[u8] = b"SAVESYNC_DISCOVER_V1";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DiscoveredServer {
    pub name: String,
    pub version: String,
    pub port: u16,
    pub address: String,
    pub url: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Reply {
    name: String,
    version: String,
    port: u16,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LanScanResult {
    pub servers: Vec<DiscoveredServer>,
    pub local_addresses: Vec<String>,
}

#[derive(Deserialize)]
struct ServerInfoReply {
    name: String,
    version: String,
}

/// Start answering LAN discovery probes. Returns after the socket is bound.
pub fn start_responder(port: u16, name: String, tcp_port: u16) -> Result<()> {
    let socket = UdpSocket::bind(("0.0.0.0", port))?;
    socket.set_broadcast(true)?;
    let reply = Reply {
        name,
        version: crate::VERSION.to_string(),
        port: tcp_port,
    };
    std::thread::Builder::new()
        .name("savesync-discovery".to_string())
        .spawn(move || {
            let payload = serde_json::to_vec(&reply).unwrap_or_default();
            let mut buf = [0u8; 512];
            loop {
                match socket.recv_from(&mut buf) {
                    Ok((size, source)) if buf[..size].starts_with(MAGIC) => {
                        let _ = socket.send_to(&payload, source);
                    }
                    Ok(_) => {}
                    Err(err) => {
                        tracing::debug!("LAN discovery socket error: {err}");
                    }
                }
            }
        })
        .map_err(Error::Io)?;
    Ok(())
}

/// Broadcast a probe and collect replies until the timeout expires.
pub fn discover(timeout: Duration, port: u16) -> Result<Vec<DiscoveredServer>> {
    let socket = UdpSocket::bind(("0.0.0.0", 0))?;
    socket.set_broadcast(true)?;
    socket.set_read_timeout(Some(Duration::from_millis(200)))?;

    let mut targets: BTreeSet<SocketAddr> = BTreeSet::new();
    targets.insert(SocketAddr::from((Ipv4Addr::LOCALHOST, port)));
    for broadcast in broadcast_addresses() {
        targets.insert(SocketAddr::from((broadcast, port)));
    }
    targets.insert(SocketAddr::from((Ipv4Addr::BROADCAST, port)));
    for target in targets {
        let _ = socket.send_to(MAGIC, target);
    }

    let deadline = Instant::now() + timeout;
    let mut found: BTreeSet<(String, u16)> = BTreeSet::new();
    let mut servers = Vec::new();
    let mut buf = [0u8; 1024];
    while Instant::now() < deadline {
        let Ok((size, source)) = socket.recv_from(&mut buf) else {
            continue;
        };
        let Ok(reply) = serde_json::from_slice::<Reply>(&buf[..size]) else {
            continue;
        };
        let address = source.ip().to_string();
        if !found.insert((address.clone(), reply.port)) {
            continue;
        }
        servers.push(DiscoveredServer {
            name: reply.name,
            version: reply.version,
            port: reply.port,
            url: format!("http://{address}:{}", reply.port),
            address,
        });
    }
    servers.sort_by(|a, b| a.name.cmp(&b.name).then(a.url.cmp(&b.url)));
    Ok(servers)
}

/// UDP discovery plus an HTTP fallback scan of the active /24 subnet.
///
/// Some Windows/Android networks block UDP broadcast but still allow TCP.
/// The fallback probes `/api/v1/info` on port 8787 for the current subnet.
pub fn scan_lan(timeout: Duration, discovery_port: u16) -> Result<LanScanResult> {
    let local_addresses = lan_ipv4_addresses()
        .into_iter()
        .map(|ip| ip.to_string())
        .collect::<Vec<_>>();
    let active = active_ipv4();
    let mut servers =
        discover(timeout.min(Duration::from_millis(1500)), discovery_port).unwrap_or_default();
    let mut found: BTreeSet<(String, u16)> = servers
        .iter()
        .map(|server| (server.address.clone(), server.port))
        .collect();

    let targets = if servers.is_empty() {
        scan_targets(active)
    } else {
        Vec::new()
    };
    if !targets.is_empty() {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_millis(350))
            .build()
            .map_err(Error::Http)?;
        let next = AtomicUsize::new(0);
        let discovered = Mutex::new(Vec::new());
        let workers = targets.len().min(64);
        std::thread::scope(|scope| {
            for _ in 0..workers {
                let client = client.clone();
                let next = &next;
                let discovered = &discovered;
                let targets = &targets;
                scope.spawn(move || loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(ip) = targets.get(index) else {
                        break;
                    };
                    let url = format!("http://{ip}:8787");
                    let Ok(response) = client.get(format!("{url}/api/v1/info")).send() else {
                        continue;
                    };
                    if !response.status().is_success() {
                        continue;
                    }
                    let Ok(info) = response.json::<ServerInfoReply>() else {
                        continue;
                    };
                    if let Ok(mut list) = discovered.lock() {
                        list.push(DiscoveredServer {
                            name: info.name,
                            version: info.version,
                            port: 8787,
                            address: ip.to_string(),
                            url,
                        });
                    }
                });
            }
        });
        for server in discovered.into_inner().unwrap_or_default() {
            if found.insert((server.address.clone(), server.port)) {
                servers.push(server);
            }
        }
    }

    let servers = prefer_reachable_addresses(servers, active);
    Ok(LanScanResult {
        servers,
        local_addresses,
    })
}

fn prefer_reachable_addresses(
    servers: Vec<DiscoveredServer>,
    active: Option<Ipv4Addr>,
) -> Vec<DiscoveredServer> {
    let mut best: HashMap<String, (u8, DiscoveredServer)> = HashMap::new();
    for server in servers {
        let Ok(ip) = server.address.parse::<Ipv4Addr>() else {
            continue;
        };
        let rank = if active.is_some_and(|active| {
            (u32::from(active) & 0xFFFF_FF00) == (u32::from(ip) & 0xFFFF_FF00)
        }) {
            0
        } else if ip.is_loopback() {
            3
        } else if ip.is_link_local() {
            4
        } else {
            1
        };
        let key = format!("{}|{}|{}", server.name, server.version, server.port);
        match best.get(&key) {
            Some((current, _)) if *current <= rank => {}
            _ => {
                best.insert(key, (rank, server));
            }
        }
    }
    let mut servers = best
        .into_values()
        .map(|(_, server)| server)
        .collect::<Vec<_>>();
    servers.sort_by(|a, b| a.name.cmp(&b.name).then(a.url.cmp(&b.url)));
    servers
}

fn scan_targets(active: Option<Ipv4Addr>) -> Vec<Ipv4Addr> {
    let mut networks: Vec<(u8, u32)> = Vec::new();
    if let Some(active) = active {
        networks.push((0, u32::from(active) & 0xFFFF_FF00));
    }
    if let Ok(interfaces) = if_addrs::get_if_addrs() {
        for interface in interfaces {
            let if_addrs::IfAddr::V4(v4) = interface.addr else {
                continue;
            };
            if v4.ip.is_loopback() || v4.ip.is_unspecified() || v4.ip.is_link_local() {
                continue;
            }
            if is_virtual_interface(&interface.name) {
                continue;
            }
            networks.push((1, u32::from(v4.ip) & 0xFFFF_FF00));
        }
    }
    if networks.is_empty() {
        for ip in lan_ipv4_addresses() {
            if !ip.is_link_local() {
                networks.push((1, u32::from(ip) & 0xFFFF_FF00));
            }
        }
    }
    let mut seen = BTreeSet::new();
    let mut targets = Vec::new();
    for (_, network) in networks
        .into_iter()
        .filter(|(_, network)| seen.insert(*network))
        .take(4)
    {
        targets.extend((1..=254).map(|host| Ipv4Addr::from(network | host)));
    }
    targets
}

fn is_virtual_interface(name: &str) -> bool {
    let name = name.to_lowercase();
    [
        "vethernet",
        "virtualbox",
        "vmware",
        "hyper-v",
        "wsl",
        "docker",
        "loopback",
        "tun",
        "tap",
        "tailscale",
        "zerotier",
    ]
    .iter()
    .any(|marker| name.contains(marker))
}

fn active_ipv4() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind(("0.0.0.0", 0)).ok()?;
    socket.connect(("8.8.8.8", 80)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

/// Non-loopback IPv4 addresses, used for startup hints and subnet broadcasts.
pub fn lan_ipv4_addresses() -> Vec<Ipv4Addr> {
    let mut addresses = Vec::new();
    if let Ok(interfaces) = if_addrs::get_if_addrs() {
        for interface in interfaces {
            if let if_addrs::IfAddr::V4(v4) = interface.addr {
                if !v4.ip.is_loopback() && !v4.ip.is_unspecified() {
                    addresses.push(v4.ip);
                }
            }
        }
    }
    addresses.sort();
    addresses.dedup();
    addresses
}

fn broadcast_addresses() -> Vec<Ipv4Addr> {
    let mut out = Vec::new();
    if let Ok(interfaces) = if_addrs::get_if_addrs() {
        for interface in interfaces {
            if let if_addrs::IfAddr::V4(v4) = interface.addr {
                if v4.ip.is_loopback() || v4.ip.is_unspecified() {
                    continue;
                }
                let ip = u32::from(v4.ip);
                let mask = u32::from(v4.netmask);
                let broadcast = Ipv4Addr::from(ip | !mask);
                if !broadcast.is_unspecified() {
                    out.push(broadcast);
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}
