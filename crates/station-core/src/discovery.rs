//! Finding boards on the LAN. BASIR boards live on 10.0.0.0/24 and are wired to this computer's
//! Ethernet port, so a search tries those 254 addresses only, and only out through a wired Ethernet
//! interface of this computer that has an address there: never Wi-Fi, a bridge, a container, a VPN or a
//! USB gadget link on another subnet. Without such an interface there is no search at all. Who answers
//! (host key, serial) is worked out afterwards, in `station::board_ops`.

use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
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

fn skip_iface(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["docker", "br-", "veth", "virbr", "tailscale", "zt", "wg", "tun", "vmnet", "vboxnet", "lo"]
        .iter()
        .any(|p| n.starts_with(p))
        || n.contains("loopback")
        || n.contains("virtual")
}

/// The station's IPv4 subnets, without loopback, containers, VPNs and point-to-point links (for checking
/// a new board's address; a board search uses `board_net` instead).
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

// ─────────────────────────── the wired Ethernet links to the boards ───────────────────────────

/// The boards' subnet, 10.0.0.0/24.
pub const BOARD_NET: Ipv4Addr = Ipv4Addr::new(10, 0, 0, 0);

/// A host address in 10.0.0.0/24 (10.0.0.1 to 10.0.0.254).
pub fn in_board_net(ip: Ipv4Addr) -> bool {
    u32::from(ip) & 0xffff_ff00 == u32::from(BOARD_NET) && !matches!(ip.octets()[3], 0 | 255)
}

/// An interface of this computer and its IPv4 addresses, judged.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Iface {
    pub name: String,
    /// Its IPv4 addresses, `10.0.0.1/24`.
    pub addrs: Vec<String>,
    /// Wired Ethernet: the only kind a board search goes out through.
    pub wired: bool,
    /// Why it is not: `wireless`, `virtual`, `not_ethernet`, `loopback`, `down`, `unknown`.
    pub why_not: Option<&'static str>,
}

/// The interfaces a board search may use.
#[derive(Debug, Clone, Serialize, Default, PartialEq, Eq)]
pub struct BoardNet {
    /// Wired Ethernet interfaces, up, with an IPv4 address in 10.0.0.0/24: a search goes out through these only.
    pub links: Vec<LocalNet>,
    /// Every interface of this computer that has an address (loopback left out), judged.
    pub ifaces: Vec<Iface>,
}

/// Linux: is `name` wired Ethernet, judged from sysfs under `sys` (`/sys`)? ARPHRD_ETHER (`type` 1), no
/// `wireless` and no `phy80211`, and a real device: not under `devices/virtual` (docker0, br-*, veth*,
/// tailscale0, lo live there).
pub fn linux_wired(sys: &Path, name: &str) -> Result<(), &'static str> {
    if name.is_empty() || name.contains('/') || name == "." || name == ".." {
        return Err("unknown");
    }
    let dev = sys.join("class").join("net").join(name);
    let ty = std::fs::read_to_string(dev.join("type")).map_err(|_| "unknown")?;
    match ty.trim() {
        "1" => {}
        "772" => return Err("loopback"),
        _ => return Err("not_ethernet"),
    }
    // (a symlink is enough: phy80211 points at the radio)
    if std::fs::symlink_metadata(dev.join("wireless")).is_ok() || std::fs::symlink_metadata(dev.join("phy80211")).is_ok() {
        return Err("wireless");
    }
    let real = std::fs::canonicalize(&dev).map_err(|_| "unknown")?;
    let virt = std::fs::canonicalize(sys.join("devices").join("virtual")).unwrap_or_else(|_| sys.join("devices").join("virtual"));
    if real.starts_with(&virt) {
        return Err("virtual");
    }
    Ok(())
}

/// A Windows network adapter as GetAdaptersAddresses describes it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WinAdapter {
    pub index: u32,
    /// IF_TYPE: 6 Ethernet, 71 IEEE 802.11 (Wi-Fi), 24 loopback, 53 virtual, 131 tunnel …
    pub if_type: u32,
    pub up: bool,
    pub name: String,
    pub description: String,
}

/// What a virtual, VPN or tunnel adapter says about itself (Ethernet type or not).
const WIN_VIRTUAL: &[&str] = &[
    "virtual", "hyper-v", "vethernet", "vmware", "virtualbox", "wsl", "docker", "tap-windows", "tap adapter", "tap-", "wintun", "wireguard", "tailscale",
    "zerotier", "openvpn", "vpn", "fortinet", "anyconnect", "pangp", "globalprotect", "npcap", "loopback", "bluetooth", "wan miniport", "teredo", "isatap",
    "6to4", "tunnel", "kernel debug",
];

/// Windows: wired Ethernet is IF_TYPE 6, up, and not a virtual, VPN, TAP or Bluetooth adapter (judged by
/// its description and name, which is as good as Windows makes it).
pub fn windows_wired(a: &WinAdapter) -> Result<(), &'static str> {
    match a.if_type {
        6 => {}
        71 => return Err("wireless"),
        24 => return Err("loopback"),
        53 | 131 => return Err("virtual"),
        _ => return Err("not_ethernet"),
    }
    let said = format!("{} {}", a.description, a.name).to_ascii_lowercase();
    if WIN_VIRTUAL.iter().any(|w| said.contains(w)) {
        return Err("virtual");
    }
    if !a.up {
        return Err("down");
    }
    Ok(())
}

/// One address of an interface, as the OS lists it (`addr` is `None` for an IPv6 one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IfAddrV4 {
    pub name: String,
    pub index: Option<u32>,
    pub up: bool,
    pub addr: Option<(Ipv4Addr, u8)>,
}

/// Judge each interface once (`judge(name, index)`), and keep as links the wired ones that are up and
/// have an address in 10.0.0.0/24.
pub fn board_net_from(list: &[IfAddrV4], judge: impl Fn(&str, Option<u32>) -> Result<(), &'static str>) -> BoardNet {
    let mut out = BoardNet::default();
    let mut names: Vec<&str> = Vec::new();
    for a in list {
        if !names.contains(&a.name.as_str()) {
            names.push(&a.name);
        }
    }
    names.sort();
    for name in names {
        let mine: Vec<&IfAddrV4> = list.iter().filter(|a| a.name == name).collect();
        let up = mine.iter().any(|a| a.up);
        // (the index of an IPv4 entry: Windows numbers the IPv6 side of an adapter apart)
        let index = mine.iter().filter(|a| a.addr.is_some()).find_map(|a| a.index).or_else(|| mine.iter().find_map(|a| a.index));
        let verdict = judge(name, index).and_then(|_| if up { Ok(()) } else { Err("down") });
        let v4: Vec<(Ipv4Addr, u8)> = mine.iter().filter_map(|a| a.addr).collect();
        if verdict.is_ok() {
            for (ip, prefix) in &v4 {
                if in_board_net(*ip) {
                    out.links.push(LocalNet { iface: name.to_string(), addr: *ip, prefix: *prefix });
                }
            }
        }
        out.ifaces.push(Iface { name: name.to_string(), addrs: v4.iter().map(|(ip, p)| format!("{ip}/{p}")).collect(), wired: verdict.is_ok(), why_not: verdict.err() });
    }
    out
}

#[cfg(windows)]
fn windows_adapters() -> Vec<WinAdapter> {
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS};
    use windows_sys::Win32::NetworkManagement::IpHelper::{GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, IP_ADAPTER_ADDRESSES_LH};
    fn wide(p: *const u16) -> String {
        if p.is_null() {
            return String::new();
        }
        let mut n = 0usize;
        // SAFETY: a NUL-terminated UTF-16 string from GetAdaptersAddresses, alive with its buffer
        unsafe {
            while *p.add(n) != 0 {
                n += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
        }
    }
    let mut size: u32 = 32 * 1024;
    for _ in 0..4 {
        // u64 words: the buffer is aligned for the structures written into it
        let mut buf: Vec<u64> = vec![0; (size as usize).div_ceil(8)];
        let head = buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH;
        // SAFETY: `head` points to `size` writable bytes; family 2 is AF_INET
        let rc = unsafe { GetAdaptersAddresses(2, GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER, std::ptr::null(), head, &mut size) };
        if rc == ERROR_BUFFER_OVERFLOW {
            continue;
        }
        if rc != ERROR_SUCCESS {
            return vec![];
        }
        let mut out = Vec::new();
        let mut cur = head as *const IP_ADAPTER_ADDRESSES_LH;
        while !cur.is_null() {
            // SAFETY: a list GetAdaptersAddresses wrote into `buf`, which outlives this loop
            let a = unsafe { &*cur };
            out.push(WinAdapter {
                index: unsafe { a.Anonymous1.Anonymous.IfIndex },
                if_type: a.IfType,
                up: a.OperStatus == 1,
                name: wide(a.FriendlyName),
                description: wide(a.Description),
            });
            cur = a.Next as *const IP_ADAPTER_ADDRESSES_LH;
        }
        return out;
    }
    vec![]
}

/// This computer's interfaces, judged, and its wired Ethernet links on 10.0.0.0/24.
pub fn board_net() -> BoardNet {
    let Ok(ifs) = if_addrs::get_if_addrs() else { return BoardNet::default() };
    let list: Vec<IfAddrV4> = ifs
        .iter()
        .filter(|i| !i.is_loopback())
        .map(|i| IfAddrV4 {
            name: i.name.clone(),
            index: i.index,
            up: i.is_oper_up(),
            addr: match &i.addr {
                if_addrs::IfAddr::V4(v4) => Some((v4.ip, u32::from(v4.netmask).count_ones() as u8)),
                _ => None,
            },
        })
        .collect();
    #[cfg(target_os = "linux")]
    return board_net_from(&list, |name, _| linux_wired(Path::new("/sys"), name));
    #[cfg(windows)]
    {
        let adapters = windows_adapters();
        return board_net_from(&list, |_, index| match adapters.iter().find(|a| Some(a.index) == index) {
            Some(a) => windows_wired(a),
            None => Err("unknown"),
        });
    }
    // elsewhere the station cannot tell wired from wireless: it does not search
    #[cfg(not(any(target_os = "linux", windows)))]
    board_net_from(&list, |_, _| Err("unknown"))
}

// ─────────────────────────── the search ───────────────────────────

#[derive(Debug, Clone, Serialize)]
pub struct Found {
    pub ip: Ipv4Addr,
    pub port: u16,
    /// The SSH identification line (`SSH-2.0-OpenSSH_9.6p1 Ubuntu-3ubuntu13`): an SSH server, nothing more.
    pub banner: Option<String>,
    pub rtt_ms: u64,
    /// The interface it was reached through.
    pub via: String,
}

/// A TCP connection that leaves through `via`: bound to its address (Windows sends from the interface that
/// holds the source address) and, on Linux, to the device itself (SO_BINDTODEVICE needs no privilege since
/// Linux 5.7; on an older kernel the source address alone decides).
pub async fn connect_from(via: Option<&LocalNet>, dst: SocketAddr, timeout: Duration) -> Option<TcpStream> {
    let sock = tokio::net::TcpSocket::new_v4().ok()?;
    if let Some(l) = via {
        #[cfg(target_os = "linux")]
        let _ = sock.bind_device(Some(l.iface.as_bytes()));
        sock.bind(SocketAddr::from((l.addr, 0))).ok()?;
    }
    tokio::time::timeout(timeout, sock.connect(dst)).await.ok()?.ok()
}

async fn try_host(ip: Ipv4Addr, port: u16, timeout: Duration, via: Option<&LocalNet>) -> Option<Found> {
    let t0 = Instant::now();
    let mut s = connect_from(via, SocketAddr::from((ip, port)), timeout).await?;
    let rtt_ms = t0.elapsed().as_millis() as u64;
    let mut buf = [0u8; 256];
    let banner = match tokio::time::timeout(Duration::from_millis(1200), s.read(&mut buf)).await {
        Ok(Ok(n)) if n > 0 => {
            let t = String::from_utf8_lossy(&buf[..n]);
            t.lines().next().map(|l| l.trim().to_string()).filter(|l| l.starts_with("SSH-"))
        }
        _ => None,
    };
    Some(Found { ip, port, banner, rtt_ms, via: via.map(|l| l.iface.clone()).unwrap_or_default() })
}

/// What a board search tries: 10.0.0.1 to 10.0.0.254, never one of this computer's own addresses, through
/// the first link (two wired ports on 10.0.0.x would be two networks with the same addresses).
pub fn board_targets(links: &[LocalNet]) -> Vec<(Ipv4Addr, LocalNet)> {
    let Some(first) = links.first() else { return vec![] };
    (1..=254u8).map(|h| Ipv4Addr::new(10, 0, 0, h)).filter(|ip| !links.iter().any(|l| l.addr == *ip)).map(|ip| (ip, first.clone())).collect()
}

/// Search 10.0.0.0/24 for an open `port` through the wired links; nothing at all without one. Each address
/// is tried once, at most `concurrency` at a time, so a search never floods the network; it ends early (with
/// what was found so far) when `stop` turns true. `progress(done, total)` is called as addresses finish.
pub async fn scan_links<F>(links: &[LocalNet], port: u16, timeout: Duration, concurrency: usize, progress: F, stop: tokio::sync::watch::Receiver<bool>) -> Vec<Found>
where
    F: Fn(usize, usize) + Send + Sync + 'static,
{
    let jobs = board_targets(links).into_iter().map(|(ip, l)| (ip, Some(l))).collect();
    scan_targets(jobs, port, timeout, concurrency, progress, stop).await
}

/// Try `port` on each address (through its link, when it has one).
pub async fn scan_targets<F>(jobs: Vec<(Ipv4Addr, Option<LocalNet>)>, port: u16, timeout: Duration, concurrency: usize, progress: F, mut stop: tokio::sync::watch::Receiver<bool>) -> Vec<Found>
where
    F: Fn(usize, usize) + Send + Sync + 'static,
{
    let total = jobs.len();
    let done = Arc::new(AtomicUsize::new(0));
    let progress = Arc::new(progress);
    let mut found: Vec<Found> = futures::stream::iter(jobs)
        .map(|(ip, via)| {
            let done = done.clone();
            let progress = progress.clone();
            async move {
                let r = try_host(ip, port, timeout, via.as_ref()).await;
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

    /// A sysfs tree as Linux lays it out: `class/net/<if>` links into `devices/...`, with `type`, and
    /// `wireless` / `phy80211` for a radio (`_` stands for the `:` of real bus addresses, which the test
    /// drive's file system may not take).
    #[cfg(unix)]
    fn fake_sys() -> std::path::PathBuf {
        use std::os::unix::fs::symlink;
        let root = std::env::temp_dir().join(format!("station-sysfs-{}-{}", std::process::id(), crate::fleet::new_id()));
        let sys = root.join("sys");
        std::fs::create_dir_all(sys.join("class/net")).unwrap();
        let dev = |name: &str, path: &str, ty: &str| {
            let d = sys.join("devices").join(path).join("net").join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("type"), format!("{ty}\n")).unwrap();
            let depth = 2; // class/net/<if> -> ../../devices/<path>/net/<if>
            let up = "../".repeat(depth);
            symlink(format!("{up}devices/{path}/net/{name}"), sys.join("class/net").join(name)).unwrap();
            d
        };
        // the PC's own Ethernet port (PCI), a USB-Ethernet adapter, and the Jetson's USB gadget link
        dev("enp0s31f6", "pci0000_00/0000_00_1f.6", "1");
        dev("enx00e04c680001", "pci0000_00/0000_00_14.0/usb2/2-1/2-1_1.0", "1");
        dev("enx4ab08b2d5e66", "pci0000_00/0000_00_14.0/usb1/1-3/1-3_1.0", "1");
        // Wi-Fi: a `wireless` directory, and a radio known only by its phy80211 link
        let w = dev("wlo1", "pci0000_00/0000_00_14.3", "1");
        std::fs::create_dir_all(w.join("wireless")).unwrap();
        std::fs::create_dir_all(sys.join("devices/pci0000_00/0000_00_14.3/ieee80211/phy0")).unwrap();
        let w2 = dev("wlx001122334455", "pci0000_00/0000_00_14.0/usb1/1-4/1-4_1.0", "1");
        symlink("../../../../ieee80211/phy1", w2.join("phy80211")).unwrap();
        // virtual: containers, bridges, veth pairs, the VPN, loopback
        let d = dev("docker0", "virtual", "1");
        std::fs::create_dir_all(d.join("bridge")).unwrap();
        dev("br-3f2a9c1d0e7b", "virtual", "1");
        dev("veth8d1c2e4", "virtual", "1");
        dev("tailscale0", "virtual", "65534");
        dev("lo", "virtual", "772");
        sys
    }

    #[cfg(unix)]
    #[test]
    fn only_wired_ethernet_is_wired() {
        let sys = fake_sys();
        let j = |n: &str| linux_wired(&sys, n);
        assert_eq!(j("enp0s31f6"), Ok(()));
        assert_eq!(j("enx00e04c680001"), Ok(()), "a USB-Ethernet adapter is wired Ethernet");
        assert_eq!(j("enx4ab08b2d5e66"), Ok(()), "the USB gadget link is too; its 192.168.55.x address keeps it out");
        assert_eq!(j("wlo1"), Err("wireless"));
        assert_eq!(j("wlx001122334455"), Err("wireless"), "a dangling phy80211 link is enough");
        assert_eq!(j("docker0"), Err("virtual"));
        assert_eq!(j("br-3f2a9c1d0e7b"), Err("virtual"));
        assert_eq!(j("veth8d1c2e4"), Err("virtual"));
        assert_eq!(j("tailscale0"), Err("not_ethernet"));
        assert_eq!(j("lo"), Err("loopback"));
        assert_eq!(j("eth9"), Err("unknown"));
        assert_eq!(j("../../etc"), Err("unknown"));
        let _ = std::fs::remove_dir_all(sys.parent().unwrap());
    }

    fn a(name: &str, ip: [u8; 4], prefix: u8) -> IfAddrV4 {
        IfAddrV4 { name: name.into(), index: None, up: true, addr: Some((Ipv4Addr::from(ip), prefix)) }
    }

    #[cfg(unix)]
    #[test]
    fn only_a_wired_port_on_10_0_0_x_is_searched_through() {
        let sys = fake_sys();
        let list = vec![
            // the Wi-Fi network of the screenshot, and a Wi-Fi network that is itself 10.0.0.x
            a("wlo1", [192, 168, 100, 20], 24),
            a("wlx001122334455", [10, 0, 0, 50], 24),
            a("docker0", [172, 17, 0, 1], 16),
            a("br-3f2a9c1d0e7b", [10, 0, 0, 77], 24),
            a("veth8d1c2e4", [10, 0, 0, 78], 24),
            a("tailscale0", [100, 101, 1, 2], 32),
            a("enx4ab08b2d5e66", [192, 168, 55, 100], 24),
            a("enx00e04c680001", [10, 0, 1, 5], 24),
            a("enp0s31f6", [10, 0, 0, 1], 24),
            IfAddrV4 { name: "enp0s31f6".into(), index: None, up: true, addr: None },
        ];
        let net = board_net_from(&list, |n, _| linux_wired(&sys, n));
        assert_eq!(net.links, vec![LocalNet { iface: "enp0s31f6".into(), addr: Ipv4Addr::new(10, 0, 0, 1), prefix: 24 }]);
        let why = |n: &str| net.ifaces.iter().find(|i| i.name == n).unwrap().why_not;
        assert_eq!((why("wlo1"), why("wlx001122334455"), why("br-3f2a9c1d0e7b"), why("tailscale0")), (Some("wireless"), Some("wireless"), Some("virtual"), Some("not_ethernet")));
        assert!(net.ifaces.iter().find(|i| i.name == "enx4ab08b2d5e66").unwrap().wired, "wired, but not on the boards' subnet");
        // the search: 10.0.0.1–254 through that port, never this computer's own address
        let t = board_targets(&net.links);
        assert_eq!(t.len(), 253);
        assert!(t.iter().all(|(ip, l)| in_board_net(*ip) && *ip != Ipv4Addr::new(10, 0, 0, 1) && l.iface == "enp0s31f6"));
        // the same computer with its Ethernet cable out: nothing to search through
        let mut down = list.clone();
        for x in down.iter_mut().filter(|x| x.name == "enp0s31f6") {
            x.up = false;
        }
        let net = board_net_from(&down, |n, _| linux_wired(&sys, n));
        assert!(net.links.is_empty() && board_targets(&net.links).is_empty());
        assert_eq!(net.ifaces.iter().find(|i| i.name == "enp0s31f6").unwrap().why_not, Some("down"));
        // and with no wired port on 10.0.0.x at all (Wi-Fi only)
        let wifi_only = vec![a("wlo1", [192, 168, 100, 20], 24)];
        assert!(board_net_from(&wifi_only, |n, _| linux_wired(&sys, n)).links.is_empty());
        let _ = std::fs::remove_dir_all(sys.parent().unwrap());
    }

    #[test]
    fn windows_wired_is_ethernet_and_not_virtual() {
        let ad = |if_type: u32, name: &str, description: &str| WinAdapter { index: 7, if_type, up: true, name: name.into(), description: description.into() };
        assert_eq!(windows_wired(&ad(6, "Ethernet", "Intel(R) Ethernet Connection (7) I219-V")), Ok(()));
        assert_eq!(windows_wired(&ad(6, "Ethernet 3", "Realtek USB GbE Family Controller")), Ok(()));
        assert_eq!(windows_wired(&ad(71, "Wi-Fi", "Intel(R) Wi-Fi 6 AX201 160MHz")), Err("wireless"));
        assert_eq!(windows_wired(&ad(6, "vEthernet (WSL)", "Hyper-V Virtual Ethernet Adapter")), Err("virtual"));
        assert_eq!(windows_wired(&ad(6, "Ethernet 2", "TAP-Windows Adapter V9")), Err("virtual"));
        assert_eq!(windows_wired(&ad(6, "VirtualBox Host-Only Network", "VirtualBox Host-Only Ethernet Adapter")), Err("virtual"));
        assert_eq!(windows_wired(&ad(6, "Bluetooth Network Connection", "Bluetooth Device (Personal Area Network)")), Err("virtual"));
        assert_eq!(windows_wired(&ad(53, "Tailscale", "Tailscale Tunnel")), Err("virtual"));
        assert_eq!(windows_wired(&ad(24, "Loopback Pseudo-Interface 1", "Software Loopback Interface 1")), Err("loopback"));
        let mut off = ad(6, "Ethernet", "Intel(R) Ethernet Connection (7) I219-V");
        off.up = false;
        assert_eq!(windows_wired(&off), Err("down"));
        // matched to the addresses by interface index
        let adapters = [ad(6, "Ethernet", "Intel(R) Ethernet Connection (7) I219-V"), WinAdapter { index: 9, ..ad(71, "Wi-Fi", "Intel(R) Wi-Fi 6 AX201") }];
        let list = vec![
            IfAddrV4 { name: "Ethernet".into(), index: Some(7), up: true, addr: Some((Ipv4Addr::new(10, 0, 0, 1), 24)) },
            IfAddrV4 { name: "Wi-Fi".into(), index: Some(9), up: true, addr: Some((Ipv4Addr::new(10, 0, 0, 60), 24)) },
        ];
        let net = board_net_from(&list, |_, i| adapters.iter().find(|x| Some(x.index) == i).map(windows_wired).unwrap_or(Err("unknown")));
        assert_eq!(net.links.iter().map(|l| l.iface.as_str()).collect::<Vec<_>>(), vec!["Ethernet"]);
    }

    #[test]
    fn the_board_subnet() {
        assert!(in_board_net(Ipv4Addr::new(10, 0, 0, 3)));
        assert!(!in_board_net(Ipv4Addr::new(10, 0, 0, 255)) && !in_board_net(Ipv4Addr::new(10, 0, 0, 0)));
        assert!(!in_board_net(Ipv4Addr::new(10, 0, 1, 3)) && !in_board_net(Ipv4Addr::new(192, 168, 100, 8)));
    }

    #[tokio::test]
    async fn a_scan_stops_when_asked() {
        let (tx, rx) = tokio::sync::watch::channel(false);
        // TEST-NET-1 never answers: without the stop this would take 253 × 2 s / 4
        let jobs = (1..=253u8).map(|h| (Ipv4Addr::new(192, 0, 2, h), None)).collect();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let _ = tx.send(true);
        });
        let t0 = Instant::now();
        let found = scan_targets(jobs, 22, Duration::from_secs(2), 4, |_, _| {}, rx).await;
        assert!(found.is_empty() && t0.elapsed() < Duration::from_secs(3), "{:?}", t0.elapsed());
        // no link, no search
        let (_k, rx) = tokio::sync::watch::channel(false);
        assert!(scan_links(&[], 22, Duration::from_secs(2), 4, |_, _| {}, rx).await.is_empty());
    }

    #[tokio::test]
    async fn finds_a_listener_through_a_bound_source() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((mut s, peer)) = l.accept().await {
                use tokio::io::AsyncWriteExt;
                assert_eq!(peer.ip(), std::net::IpAddr::V4(Ipv4Addr::LOCALHOST));
                let _ = s.write_all(b"SSH-2.0-OpenSSH_8.9p1 Ubuntu-3ubuntu0.13\r\n").await;
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        });
        let lo = LocalNet { iface: "lo".into(), addr: Ipv4Addr::LOCALHOST, prefix: 8 };
        let f = try_host(Ipv4Addr::LOCALHOST, port, Duration::from_secs(1), Some(&lo)).await.unwrap();
        assert_eq!(f.banner.as_deref(), Some("SSH-2.0-OpenSSH_8.9p1 Ubuntu-3ubuntu0.13"));
        assert_eq!(f.via, "lo");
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
