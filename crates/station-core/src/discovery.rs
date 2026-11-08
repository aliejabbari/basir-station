//! Finding boards on the LAN: every host that answers on the SSH port in the station's own
//! subnets, with its SSH banner. Identity (serial, hostname) comes later, from a probe.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use futures::StreamExt;
use serde::Serialize;
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct LocalNet {
    pub iface: String,
    pub addr: Ipv4Addr,
    pub prefix: u8,
}

impl LocalNet {
    /// The hosts to try: the whole subnet up to a /24; a larger subnet is cut to the /24
    /// around the station's own address (nobody waits for 65 000 connects).
    pub fn hosts(&self) -> Vec<Ipv4Addr> {
        let prefix = self.prefix.max(24);
        let mask: u32 = if prefix >= 32 { u32::MAX } else { !(u32::MAX >> prefix) };
        let me = u32::from(self.addr);
        let net = me & mask;
        let bcast = net | !mask;
        if bcast <= net + 1 {
            return vec![];
        }
        ((net + 1)..bcast).filter(|&h| h != me).map(Ipv4Addr::from).collect()
    }
}

fn skip_iface(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["docker", "br-", "veth", "virbr", "tailscale", "zt", "wg", "tun", "vmnet", "vboxnet", "lo"]
        .iter()
        .any(|p| n.starts_with(p))
        || n.contains("loopback")
        || n.contains("virtual")
}

/// The station's IPv4 subnets, without loopback, containers, VPNs and point-to-point links.
pub fn local_networks() -> Vec<LocalNet> {
    let mut out = Vec::new();
    let Ok(ifs) = if_addrs::get_if_addrs() else { return out };
    for i in ifs {
        if i.is_loopback() || skip_iface(&i.name) {
            continue;
        }
        if let if_addrs::IfAddr::V4(v4) = &i.addr {
            let prefix = u32::from(v4.netmask).count_ones() as u8;
            if prefix >= 31 || v4.ip.is_link_local() {
                continue;
            }
            let n = LocalNet { iface: i.name.clone(), addr: v4.ip, prefix };
            if !out.contains(&n) {
                out.push(n);
            }
        }
    }
    out
}

#[derive(Debug, Clone, Serialize)]
pub struct Found {
    pub ip: Ipv4Addr,
    pub port: u16,
    pub banner: Option<String>,
    pub rtt_ms: u64,
    pub via: String,
    /// The banner looks like a Jetson's (Ubuntu OpenSSH); a hint, not a proof.
    pub likely_board: bool,
}

async fn try_host(ip: Ipv4Addr, port: u16, timeout: Duration, via: String) -> Option<Found> {
    let t0 = Instant::now();
    let mut s = tokio::time::timeout(timeout, TcpStream::connect(SocketAddr::from((ip, port)))).await.ok()?.ok()?;
    let rtt_ms = t0.elapsed().as_millis() as u64;
    let mut buf = [0u8; 256];
    let banner = match tokio::time::timeout(Duration::from_millis(1200), s.read(&mut buf)).await {
        Ok(Ok(n)) if n > 0 => {
            let t = String::from_utf8_lossy(&buf[..n]);
            t.lines().next().map(|l| l.trim().to_string()).filter(|l| l.starts_with("SSH-"))
        }
        _ => None,
    };
    let likely_board = banner.as_deref().map(|b| b.contains("Ubuntu")).unwrap_or(false);
    Some(Found { ip, port, banner, rtt_ms, via, likely_board })
}

/// BASIR boards live on 10.0.0.x: this /24 is always scanned, even when no interface of this computer
/// has an address in it (then the connects go out through the default route and simply time out).
pub const BOARD_NET: Ipv4Addr = Ipv4Addr::new(10, 0, 0, 0);

/// Does this computer have an IPv4 address in 10.0.0.0/24 (the boards' subnet) on any interface?
pub fn on_board_net(nets: &[LocalNet]) -> bool {
    nets.iter().any(|n| u32::from(n.addr) & 0xffff_ff00 == u32::from(BOARD_NET))
}

/// The subnets a board search covers: this computer's own, and 10.0.0.0/24 when none of them is it.
pub fn search_nets(mut nets: Vec<LocalNet>) -> Vec<LocalNet> {
    let covers = nets.iter().any(|n| n.hosts().first().map(|h| u32::from(*h) & 0xffff_ff00 == u32::from(BOARD_NET)).unwrap_or(false));
    if !covers {
        nets.push(LocalNet { iface: "10.0.0.0/24".into(), addr: BOARD_NET, prefix: 24 });
    }
    nets
}

/// Scan the given subnets for an open `port`. `progress(done, total)` is called as hosts finish.
pub async fn scan<F>(nets: &[LocalNet], port: u16, timeout: Duration, concurrency: usize, progress: F) -> Vec<Found>
where
    F: Fn(usize, usize) + Send + Sync + 'static,
{
    let (_keep, stop) = tokio::sync::watch::channel(false);
    scan_until(nets, port, timeout, concurrency, progress, stop).await
}

/// `scan`, ended early (with what was found so far) when `stop` turns true. Each address is tried once,
/// at most `concurrency` at a time, so a search never floods the network.
pub async fn scan_until<F>(nets: &[LocalNet], port: u16, timeout: Duration, concurrency: usize, progress: F, mut stop: tokio::sync::watch::Receiver<bool>) -> Vec<Found>
where
    F: Fn(usize, usize) + Send + Sync + 'static,
{
    let mut jobs: Vec<(Ipv4Addr, String)> = Vec::new();
    for n in nets {
        for h in n.hosts() {
            if !jobs.iter().any(|(ip, _)| *ip == h) {
                jobs.push((h, n.iface.clone()));
            }
        }
    }
    let total = jobs.len();
    let done = Arc::new(AtomicUsize::new(0));
    let progress = Arc::new(progress);
    let mut found: Vec<Found> = futures::stream::iter(jobs)
        .map(|(ip, via)| {
            let done = done.clone();
            let progress = progress.clone();
            async move {
                let r = try_host(ip, port, timeout, via).await;
                let d = done.fetch_add(1, Ordering::Relaxed) + 1;
                progress(d, total);
                r
            }
        })
        .buffer_unordered(concurrency.max(1))
        .take_until(async move {
            while !*stop.borrow() {
                if stop.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
        })
        .filter_map(|x| async move { x })
        .collect()
        .await;
    found.sort_by_key(|f| u32::from(f.ip));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_of_a_slash24() {
        let n = LocalNet { iface: "eth0".into(), addr: Ipv4Addr::new(10, 0, 0, 7), prefix: 24 };
        let h = n.hosts();
        assert_eq!(h.len(), 253);
        assert_eq!(h[0], Ipv4Addr::new(10, 0, 0, 1));
        assert!(!h.contains(&Ipv4Addr::new(10, 0, 0, 7)));
        assert_eq!(*h.last().unwrap(), Ipv4Addr::new(10, 0, 0, 254));
    }

    #[test]
    fn big_subnet_is_cut_to_slash24() {
        let n = LocalNet { iface: "eth0".into(), addr: Ipv4Addr::new(172, 16, 5, 9), prefix: 16 };
        let h = n.hosts();
        assert_eq!(h.len(), 253);
        assert!(h.iter().all(|a| a.octets()[2] == 5));
    }

    #[test]
    fn the_board_subnet_is_always_searched() {
        let home = LocalNet { iface: "wlan0".into(), addr: Ipv4Addr::new(192, 168, 1, 20), prefix: 24 };
        assert!(!on_board_net(&[home.clone()]));
        let nets = search_nets(vec![home.clone()]);
        assert_eq!(nets.len(), 2);
        let h = nets[1].hosts();
        assert_eq!((h.len(), h[0], h[253]), (254, Ipv4Addr::new(10, 0, 0, 1), Ipv4Addr::new(10, 0, 0, 254)));
        // a computer already on 10.0.0.0/24 (or on a /16 around it) is not given it twice
        let eth = LocalNet { iface: "eth0".into(), addr: Ipv4Addr::new(10, 0, 0, 1), prefix: 24 };
        assert!(on_board_net(&[eth.clone()]));
        assert_eq!(search_nets(vec![home, eth]).len(), 2);
        let wide = LocalNet { iface: "eth0".into(), addr: Ipv4Addr::new(10, 0, 0, 77), prefix: 16 };
        assert_eq!(search_nets(vec![wide]).len(), 1);
        // an address elsewhere in 10/8 is not on the boards' subnet
        assert!(!on_board_net(&[LocalNet { iface: "eth0".into(), addr: Ipv4Addr::new(10, 0, 1, 5), prefix: 24 }]));
    }

    #[tokio::test]
    async fn a_scan_stops_when_asked() {
        let (tx, rx) = tokio::sync::watch::channel(false);
        // TEST-NET-1 never answers: without the stop this would take 253 × 2 s / 4
        let nets = [LocalNet { iface: "x".into(), addr: Ipv4Addr::new(192, 0, 2, 1), prefix: 24 }];
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let _ = tx.send(true);
        });
        let t0 = Instant::now();
        let found = scan_until(&nets, 22, Duration::from_secs(2), 4, |_, _| {}, rx).await;
        assert!(found.is_empty() && t0.elapsed() < Duration::from_secs(3), "{:?}", t0.elapsed());
    }

    #[tokio::test]
    async fn finds_a_listener() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((mut s, _)) = l.accept().await {
                use tokio::io::AsyncWriteExt;
                let _ = s.write_all(b"SSH-2.0-OpenSSH_8.9p1 Ubuntu-3ubuntu0.13\r\n").await;
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        });
        let f = try_host(Ipv4Addr::LOCALHOST, port, Duration::from_secs(1), "lo".into()).await.unwrap();
        assert_eq!(f.banner.as_deref(), Some("SSH-2.0-OpenSSH_8.9p1 Ubuntu-3ubuntu0.13"));
        assert!(f.likely_board);
    }
}

// ─────────────────────────── one address ───────────────────────────

/// Is anything at this address? For choosing a new board's static IP before it is flashed.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct AddrCheck {
    pub ip: Ipv4Addr,
    /// Something answered: a port accepted, or refused (a refusal is a host saying no).
    pub in_use: bool,
    pub open_ports: Vec<u16>,
    pub ssh_banner: Option<String>,
    /// This computer has an address in the same subnet (otherwise it cannot reach the board later).
    pub reachable_subnet: bool,
    /// The address is this computer's own.
    pub is_self: bool,
}

/// Ports tried: SSH first, then what other LAN devices usually listen on.
pub const CHECK_PORTS: [u16; 5] = [22, 80, 443, 7710, 8080];

/// Try a few TCP ports on `ip`. A connect or an active refusal means a host is there; timeouts and
/// "no route" on every port mean the address is very likely free.
pub async fn check_addr(ip: Ipv4Addr, prefix: u8, timeout: Duration) -> AddrCheck {
    let nets = local_networks();
    let mask = if prefix == 0 { 0 } else { u32::MAX << (32 - u32::from(prefix.min(32))) };
    let reachable_subnet = nets.iter().any(|n| u32::from(n.addr) & mask == u32::from(ip) & mask);
    let is_self = nets.iter().any(|n| n.addr == ip);
    let mut open = Vec::new();
    let mut refused = false;
    let mut banner = None;
    let tries = futures::future::join_all(CHECK_PORTS.iter().map(|&port| async move {
        let r = tokio::time::timeout(timeout, TcpStream::connect(SocketAddr::from((ip, port)))).await;
        (port, r)
    }))
    .await;
    for (port, r) in tries {
        match r {
            Ok(Ok(mut s)) => {
                open.push(port);
                if port == 22 {
                    let mut buf = [0u8; 256];
                    if let Ok(Ok(n)) = tokio::time::timeout(Duration::from_millis(800), s.read(&mut buf)).await {
                        let t = String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or("").trim().to_string();
                        if t.starts_with("SSH-") {
                            banner = Some(t);
                        }
                    }
                }
            }
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => refused = true,
            _ => {}
        }
    }
    AddrCheck { ip, in_use: is_self || refused || !open.is_empty(), open_ports: open, ssh_banner: banner, reachable_subnet, is_self }
}

/// The SSH port answers with an SSH banner (a freshly flashed board is up).
pub async fn ssh_ready(ip: Ipv4Addr, port: u16, timeout: Duration) -> Option<String> {
    let mut s = tokio::time::timeout(timeout, TcpStream::connect(SocketAddr::from((ip, port)))).await.ok()?.ok()?;
    let mut buf = [0u8; 256];
    let n = tokio::time::timeout(timeout, s.read(&mut buf)).await.ok()?.ok()?;
    let t = String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or("").trim().to_string();
    t.starts_with("SSH-").then_some(t)
}

#[cfg(test)]
mod addr_tests {
    use super::*;

    #[tokio::test]
    async fn a_listening_and_a_refusing_host_are_in_use() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                use tokio::io::AsyncWriteExt;
                let _ = s.write_all(b"SSH-2.0-OpenSSH_8.9p1 test\r\n").await;
            }
        });
        assert_eq!(ssh_ready(Ipv4Addr::LOCALHOST, port, Duration::from_secs(2)).await.as_deref(), Some("SSH-2.0-OpenSSH_8.9p1 test"));
        // loopback refuses the closed ports: someone is there
        let c = check_addr(Ipv4Addr::LOCALHOST, 8, Duration::from_millis(500)).await;
        assert!(c.in_use);
        assert!(!c.reachable_subnet || c.ip.is_loopback());
    }
}
