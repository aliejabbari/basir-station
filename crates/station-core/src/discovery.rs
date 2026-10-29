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

/// Scan the given subnets for an open `port`. `progress(done, total)` is called as hosts finish.
pub async fn scan<F>(nets: &[LocalNet], port: u16, timeout: Duration, concurrency: usize, progress: F) -> Vec<Found>
where
    F: Fn(usize, usize) + Send + Sync + 'static,
{
    let jobs: Vec<(Ipv4Addr, String)> =
        nets.iter().flat_map(|n| n.hosts().into_iter().map(move |h| (h, n.iface.clone()))).collect();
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
