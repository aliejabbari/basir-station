//! Finding boards on the network and naming them without a password, and measuring recordings before
//! they are deleted.
//!
//! A search tries port 22 on 10.0.0.1–10.0.0.254 only, out through a wired Ethernet port of this computer
//! that has a 10.0.0.x address (`discovery::board_net`; none: no search), a few dozen at a time with short
//! timeouts, and stops when asked. An address, a hostname or an OpenSSH banner never says which board
//! answers: boards are swapped on 10.0.0.3. So each SSH server is named, most certain first, by a key login
//! with this computer's agent or key files (never a password; only when allowed), which reads the board's
//! own serial and model from its device tree, or by its host key (the key exchange alone, nothing sent)
//! against the boards this station has opened. Each saved board is then said to be at its address only when
//! the board there is that board.

use std::net::Ipv4Addr;
use std::sync::OnceLock;

use futures::StreamExt;

use super::*;
use crate::fleet::FleetData;
use crate::model::DirSize;

/// What a key login read from a board.
#[derive(Debug, Clone, Serialize, Default)]
pub struct Identified {
    pub user: String,
    /// `agent` or `key`
    pub auth: String,
    /// The key file that opened it (a `key` login): what a saved board for it should use.
    pub key_path: Option<String>,
    pub hostname: Option<String>,
    pub serial: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BoardFound {
    #[serde(flatten)]
    pub found: Found,
    pub fingerprint: Option<String>,
    /// Which board it is, when that is certain (see `known_by`).
    pub known_serial: Option<String>,
    pub known_hostname: Option<String>,
    /// How it is known: `login` (its serial, read by a key login) or `host_key` (the current key of exactly
    /// one board this station has opened); none: not known.
    pub known_by: Option<&'static str>,
    /// Its host key is the current key of several known boards (an image cloned with its keys): the key
    /// cannot tell which.
    pub shared_key: bool,
    /// The saved board it is (by serial): connecting is one click.
    pub profile_id: Option<String>,
    pub identity: Option<Identified>,
    /// A Jetson for sure: a board this station has opened, or a key login that read a Jetson's device tree.
    /// An SSH banner is never taken for one.
    pub jetson: bool,
}

/// Where a saved board is, after a search.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SavedPresence {
    pub profile_id: String,
    /// `here` (the board at its address is this board: its host key or its serial), `other_board` (another
    /// known board answers there), `unknown_device` (an SSH server this station has not opened answers
    /// there), `unconfirmed` (something answers, but nothing ties it to this board: never opened here, or
    /// its key could not be read), `shared_key` (the key answering belongs to several boards), `absent`
    /// (nothing answers there), `not_searched` (its address is not one the search covered).
    pub state: &'static str,
    /// Who answers at its address instead.
    pub other_serial: Option<String>,
    pub other_hostname: Option<String>,
    pub other_profile_id: Option<String>,
    /// Where this board answered, when that is not its own address.
    pub seen_at: Option<String>,
}

/// What a board search found.
#[derive(Debug, Clone, Serialize, Default)]
pub struct BoardScan {
    /// The wired Ethernet links on 10.0.0.0/24 it went out through; empty: no search was made.
    pub links: Vec<LocalNet>,
    /// This computer's interfaces, judged (why there was no search).
    pub ifaces: Vec<discovery::Iface>,
    pub found: Vec<BoardFound>,
    /// Every saved board, with where it is.
    pub saved: Vec<SavedPresence>,
    pub searched: bool,
}

/// Name one SSH server from its host key and what a key login read (pure: the fleet as it is known).
pub fn identify(fleet: &FleetData, found: Found, fingerprint: Option<String>, login: Option<Identified>) -> BoardFound {
    let by_key: Vec<&KnownBoard> = match fingerprint.as_deref() {
        Some(fp) => fleet.boards.values().filter(|b| b.fingerprints.last().map(|f| f == fp).unwrap_or(false)).collect(),
        None => vec![],
    };
    let shared_key = by_key.len() > 1;
    let (mut serial, mut hostname, mut known_by) = match by_key.as_slice() {
        [b] => (Some(b.serial.clone()), b.hostname.clone(), Some("host_key")),
        _ => (None, None, None),
    };
    // a Jetson's device tree, read by a key login (a PC has none; another board's model says what it is)
    let device_tree = login.as_ref().is_some_and(|l| l.model.as_deref().map(|m| m.contains("Jetson") || m.contains("NVIDIA")).unwrap_or(l.serial.is_some()));
    if let Some(s) = login.as_ref().and_then(|l| l.serial.clone()) {
        // the board's own serial wins over a key (keys are copied with cloned images)
        hostname = login.as_ref().and_then(|l| l.hostname.clone()).or_else(|| fleet.boards.get(&s).and_then(|b| b.hostname.clone()));
        serial = Some(s);
        known_by = Some("login");
    } else if let Some(h) = login.as_ref().and_then(|l| l.hostname.clone()) {
        hostname = hostname.or(Some(h));
    }
    let profile_id = serial.as_deref().and_then(|s| fleet.profiles.iter().find(|p| p.expected_serial.as_deref() == Some(s) || p.last_serial.as_deref() == Some(s))).map(|p| p.id.clone());
    let jetson = known_by == Some("host_key") || device_tree;
    BoardFound { found, fingerprint, known_serial: serial, known_hostname: hostname, known_by, shared_key, profile_id, identity: login, jetson }
}

/// Where each saved board is, from what a search found at `searched` (pure).
pub fn presence(fleet: &FleetData, found: &[BoardFound], searched: &[(Ipv4Addr, u16)]) -> Vec<SavedPresence> {
    fleet
        .profiles
        .iter()
        .map(|p| {
            let mine = p.expected_serial.clone().or_else(|| p.last_serial.clone());
            let port = if p.port == 0 { 22 } else { p.port };
            let addr = p.host.trim().parse::<Ipv4Addr>().ok().map(|ip| (ip, port));
            let seen_at = mine
                .as_ref()
                .and_then(|s| found.iter().find(|d| d.known_serial.as_ref() == Some(s) && Some((d.found.ip, d.found.port)) != addr))
                .map(|d| d.found.ip.to_string());
            let mut out = SavedPresence { profile_id: p.id.clone(), state: "not_searched", other_serial: None, other_hostname: None, other_profile_id: None, seen_at };
            let Some(a) = addr.filter(|a| searched.contains(a)) else { return out };
            let Some(d) = found.iter().find(|d| (d.found.ip, d.found.port) == a) else {
                out.state = "absent";
                return out;
            };
            out.state = match (&mine, &d.known_serial) {
                (Some(m), Some(t)) if m == t => "here",
                (Some(_), Some(_)) => "other_board",
                (None, Some(_)) => "unconfirmed",
                (_, None) if d.shared_key => "shared_key",
                (Some(_), None) if d.fingerprint.is_some() => "unknown_device",
                _ => "unconfirmed",
            };
            if out.state == "here" {
                out.seen_at = None;
            }
            if out.state != "here" && d.known_serial.is_some() {
                out.other_serial = d.known_serial.clone();
                out.other_hostname = d.known_hostname.clone();
                out.other_profile_id = d.profile_id.clone();
            }
            out
        })
        .collect()
}

/// The search running now: its number and its stop switch.
fn scan_stop() -> &'static Mutex<Option<(u64, watch::Sender<bool>)>> {
    static STOP: OnceLock<Mutex<Option<(u64, watch::Sender<bool>)>>> = OnceLock::new();
    STOP.get_or_init(|| Mutex::new(None))
}

static SCAN_ID: AtomicU64 = AtomicU64::new(0);

/// The users a key login tries: the saved boards' users, then `vns` (at most three).
fn key_users(profiles: &[Profile]) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for u in profiles.iter().map(|p| p.user.clone()).chain(["vns".to_string()]) {
        if !u.is_empty() && u.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b)) && !v.contains(&u) {
            v.push(u);
        }
    }
    v.truncate(3);
    v
}

/// This computer's agent and its usual key files (first two): what a key login may use.
pub(crate) fn key_credentials() -> Vec<Credential> {
    let mut v = Vec::new();
    if cfg!(windows) || std::env::var_os("SSH_AUTH_SOCK").is_some() {
        v.push(Credential::Agent);
    }
    for k in ssh::default_key_files().into_iter().take(2) {
        v.push(Credential::KeyFile { path: k, passphrase: None });
    }
    v
}

/// The board's model and serial (its device tree) and hostname, one per line: read without sudo.
pub(crate) const IDENTIFY: &str = "tr -d '\\000' < /proc/device-tree/model 2>/dev/null; echo; hostname; tr -d '\\000' < /proc/device-tree/serial-number 2>/dev/null; echo";

/// `IDENTIFY`'s answer: (model, hostname, serial), each none when empty.
pub(crate) fn parse_identify(text: &str) -> (Option<String>, Option<String>, Option<String>) {
    let mut lines = text.lines().map(|l| l.trim().to_string());
    let nz = |s: Option<String>| s.filter(|x| !x.is_empty());
    (nz(lines.next()), nz(lines.next()), nz(lines.next()))
}

async fn key_login(ip: Ipv4Addr, port: u16, users: &[String], creds: &[Credential], via: Option<&LocalNet>) -> Option<Identified> {
    let opts = ssh::Options { connect_timeout: Duration::from_secs(3), auth_timeout: Duration::from_secs(4), keepalive: Duration::from_secs(5) };
    for user in users {
        for cred in creds {
            let target = Target { host: ip.to_string(), port, user: user.clone() };
            let session = match via {
                Some(l) => match discovery::connect_from(Some(l), std::net::SocketAddr::from((ip, port)), Duration::from_secs(3)).await {
                    Some(stream) => ssh::Session::connect_on(stream, &target, cred, &opts).await,
                    None => continue,
                },
                None => ssh::Session::connect(&target, cred, &opts).await,
            };
            let Ok(s) = session else { continue };
            let out = s.exec(IDENTIFY, None, Duration::from_secs(5)).await;
            s.close().await;
            let text = out.map(|o| o.stdout_text()).unwrap_or_default();
            let (model, hostname, serial) = parse_identify(&text);
            return Some(Identified {
                user: user.clone(),
                auth: if matches!(cred, Credential::Agent) { "agent".into() } else { "key".into() },
                key_path: match cred {
                    Credential::KeyFile { path, .. } => Some(path.display().to_string()),
                    _ => None,
                },
                model,
                hostname,
                serial,
            });
        }
    }
    None
}

async fn read_host_key(ip: Ipv4Addr, port: u16, via: Option<&LocalNet>) -> Option<String> {
    let target = Target { host: ip.to_string(), port, user: String::new() };
    let t = Duration::from_secs(3);
    let key = match via {
        Some(l) => ssh::Session::host_key_on(discovery::connect_from(Some(l), std::net::SocketAddr::from((ip, port)), t).await?, &target, t).await,
        None => ssh::Session::host_key(&target, t).await,
    };
    key.ok().map(|k| k.fingerprint)
}

impl Station {
    /// Search the boards' network (see the module comment). `try_keys`: also log in with this computer's
    /// SSH keys to name what the host keys do not. A search already running is stopped.
    pub async fn scan_boards(self: &Arc<Self>, port: u16, try_keys: bool) -> BoardScan {
        let port = if port == 0 { 22 } else { port };
        let (tx, rx) = watch::channel(false);
        let id = SCAN_ID.fetch_add(1, Ordering::Relaxed) + 1;
        if let Some((_, old)) = scan_stop().lock().await.replace((id, tx)) {
            let _ = old.send(true);
        }
        let net = discovery::board_net();
        let mut out = BoardScan { links: net.links.clone(), ifaces: net.ifaces.clone(), ..Default::default() };
        if net.links.is_empty() {
            // no wired Ethernet port on 10.0.0.x: nothing is searched, through Wi-Fi or anything else
            out.saved = presence(&self.fleet.lock().await.data, &[], &[]);
        } else {
            let me = self.clone();
            let found = discovery::scan_links(&net.links, port, Duration::from_millis(700), 48, move |d, t| me.events.scan_progress(d, t), rx.clone()).await;
            let searched: Vec<(Ipv4Addr, u16)> = discovery::board_targets(&net.links).into_iter().map(|(ip, _)| (ip, port)).collect();
            let (found, saved) = self.identify_found(found, try_keys, &searched, net.links.first(), &rx).await;
            out.found = found;
            out.saved = saved;
            out.searched = true;
        }
        let mut g = scan_stop().lock().await;
        if g.as_ref().map(|(n, _)| *n == id).unwrap_or(false) {
            *g = None;
        }
        out
    }

    /// Name the SSH servers at these addresses and say where each saved board is (the second half of a
    /// search, also for tests: no link, nothing stopped).
    pub async fn identify_hosts(&self, found: Vec<Found>, try_keys: bool, searched: &[(Ipv4Addr, u16)]) -> (Vec<BoardFound>, Vec<SavedPresence>) {
        let (_keep, rx) = watch::channel(false);
        self.identify_found(found, try_keys, searched, None, &rx).await
    }

    async fn identify_found(&self, found: Vec<Found>, try_keys: bool, searched: &[(Ipv4Addr, u16)], via: Option<&LocalNet>, stop: &watch::Receiver<bool>) -> (Vec<BoardFound>, Vec<SavedPresence>) {
        let fleet = self.fleet.lock().await.data.clone();
        let users = key_users(&fleet.profiles);
        let creds = if try_keys { key_credentials() } else { vec![] };
        let stopped = || *stop.borrow();
        let jobs = found.into_iter().filter(|x| x.banner.is_some()).map(|x| {
            let (fleet, users, creds) = (&fleet, &users, &creds);
            async move {
                let (ip, port) = (x.ip, x.port);
                let fp = if stopped() { None } else { read_host_key(ip, port, via).await };
                let first = identify(fleet, x.clone(), fp.clone(), None);
                // a key login only for what its host key does not name, and never after a stop
                if creds.is_empty() || first.known_by.is_some() || stopped() {
                    return first;
                }
                match key_login(ip, port, users, creds, via).await {
                    Some(login) => identify(fleet, x, fp, Some(login)),
                    None => first,
                }
            }
        });
        let mut out: Vec<BoardFound> = futures::stream::iter(jobs).buffer_unordered(8).collect().await;
        out.sort_by_key(|b| (!b.jetson, b.profile_id.is_none(), u32::from(b.found.ip)));
        let saved = presence(&fleet, &out, searched);
        (out, saved)
    }

    /// Stop the search that is running, if any (it returns what it found so far).
    pub async fn cancel_scan(&self) {
        if let Some((_, tx)) = scan_stop().lock().await.take() {
            let _ = tx.send(true);
        }
    }

    /// What deleting each of these recordings would free, and when each was last written. A demo board
    /// answers from its listing (the key files only).
    pub async fn recording_sizes(&self, key: &str, paths: Vec<String>) -> Result<Vec<DirSize>> {
        let b = self.board(key).await?;
        let listed: Vec<crate::model::RunEntry> = {
            let d = b.data.lock().await;
            d.merged.as_ref().map(|m| m.runs.iter().flatten().flat_map(|r| r.runs.iter().cloned()).collect()).unwrap_or_default()
        };
        // only recordings the board listed are measured
        let paths: Vec<String> = paths.into_iter().filter(|p| listed.iter().any(|e| &e.path == p)).take(400).collect();
        if matches!(&*b.link.lock().await, Link::Demo(_)) {
            return Ok(paths
                .iter()
                .filter_map(|p| listed.iter().find(|e| &e.path == p))
                .map(|e| DirSize { path: e.path.clone(), exists: true, bytes: e.total_file_bytes(), files: e.files.len() as u64 + e.images, images: e.images + e.ir_images, newest_age_s: Some(1e6), complete: false })
                .collect());
        }
        if paths.is_empty() {
            return Ok(vec![]);
        }
        let mut req = Request::extras();
        req.sizes = paths;
        req.budget_s = 60.0;
        Ok(self.extras(key, req).await?.sizes.unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UBUNTU: &str = "SSH-2.0-OpenSSH_9.6p1 Ubuntu-3ubuntu13.5";

    fn at(ip: [u8; 4]) -> Found {
        Found { ip: Ipv4Addr::from(ip), port: 22, banner: Some(UBUNTU.into()), rtt_ms: 1, via: "enp0s31f6".into() }
    }

    fn board(serial: &str, hostname: &str, keys: &[&str]) -> (String, KnownBoard) {
        (serial.into(), KnownBoard { serial: serial.into(), hostname: Some(hostname.into()), fingerprints: keys.iter().map(|k| k.to_string()).collect(), ..Default::default() })
    }

    fn saved(id: &str, name: &str, host: &str, serial: Option<&str>) -> Profile {
        Profile { id: id.into(), name: name.into(), host: host.into(), port: 22, user: "vns".into(), last_serial: serial.map(String::from), ..Default::default() }
    }

    /// The fleet of the screenshot: vns-03 (…0225) and vns-04 (…4304) both saved on the 10.0.0.3 slot, a
    /// board saved but never opened, and two boards flashed from one image with its host keys.
    fn fleet() -> FleetData {
        FleetData {
            boards: [
                board("1423125010225", "vns-03", &["SHA256:K3"]),
                board("1423125014304", "vns-04", &["SHA256:old4", "SHA256:K4"]),
                board("1423125000001", "clone-a", &["SHA256:KC"]),
                board("1423125000002", "clone-b", &["SHA256:KC"]),
            ]
            .into(),
            profiles: vec![
                saved("p03", "vns-03 · 0459", "10.0.0.3", Some("1423125010225")),
                saved("p04", "vns-04", "10.0.0.3", Some("1423125014304")),
                saved("pnew", "10.0.0.9", "10.0.0.9", None),
                saved("pca", "clone-a", "10.0.0.20", Some("1423125000001")),
                saved("pname", "vns.local", "vns.local", Some("1423125010225")),
            ],
            ..Default::default()
        }
    }

    fn slots() -> Vec<(Ipv4Addr, u16)> {
        (1..=254u8).map(|h| (Ipv4Addr::new(10, 0, 0, h), 22)).collect()
    }

    fn state<'a>(p: &'a [SavedPresence], id: &str) -> &'a SavedPresence {
        p.iter().find(|x| x.profile_id == id).unwrap()
    }

    #[test]
    fn another_board_in_the_slot_is_named_and_the_saved_one_is_not_here() {
        let f = fleet();
        // vns-04 answers on 10.0.0.3, the address vns-03 was saved with
        let d = identify(&f, at([10, 0, 0, 3]), Some("SHA256:K4".into()), None);
        assert_eq!((d.known_serial.as_deref(), d.known_hostname.as_deref(), d.known_by), (Some("1423125014304"), Some("vns-04"), Some("host_key")));
        assert_eq!(d.profile_id.as_deref(), Some("p04"), "shown as the saved vns-04");
        assert!(d.jetson && !d.shared_key);
        let p = presence(&f, &[d], &slots());
        let v03 = state(&p, "p03");
        assert_eq!((v03.state, v03.other_hostname.as_deref(), v03.other_profile_id.as_deref()), ("other_board", Some("vns-04"), Some("p04")));
        assert_eq!(state(&p, "p04").state, "here");
        assert_eq!(state(&p, "pnew").state, "absent");
        assert_eq!(state(&p, "pname").state, "not_searched", "a board saved by name is not on the searched addresses");
        // its own key: here, and vns-04 is the one not here
        let p = presence(&f, &[identify(&f, at([10, 0, 0, 3]), Some("SHA256:K3".into()), None)], &slots());
        assert_eq!((state(&p, "p03").state, state(&p, "p04").state), ("here", "other_board"));
    }

    #[test]
    fn an_unknown_key_is_an_unknown_device_and_no_jetson() {
        let f = fleet();
        for fp in ["SHA256:zzz", "SHA256:old4"] {
            // a key never seen, or one vns-04 had before it was reflashed: nobody is confirmed
            let d = identify(&f, at([10, 0, 0, 3]), Some(fp.into()), None);
            assert!(d.known_serial.is_none() && d.profile_id.is_none() && d.known_by.is_none() && !d.jetson, "{fp}");
            let p = presence(&f, &[d], &slots());
            assert_eq!((state(&p, "p03").state, state(&p, "p04").state), ("unknown_device", "unknown_device"), "{fp}");
        }
        // the Ubuntu PC of the screenshot, even with an OpenSSH Ubuntu banner, is an SSH device
        let pc = identify(&f, at([10, 0, 0, 50]), Some("SHA256:pc".into()), None);
        assert!(!pc.jetson);
        // a key that could not be read ties nothing to the board saved there
        let p = presence(&f, &[identify(&f, at([10, 0, 0, 3]), None, None)], &slots());
        assert_eq!(state(&p, "p03").state, "unconfirmed");
    }

    #[test]
    fn a_key_login_names_the_board_by_its_own_serial() {
        let f = fleet();
        let jetson = |serial: Option<&str>, model: Option<&str>| Identified {
            user: "vns".into(),
            auth: "agent".into(),
            hostname: Some("vns-03".into()),
            serial: serial.map(String::from),
            model: model.map(String::from),
            ..Default::default()
        };
        // reflashed: a new key, but the serial says it is vns-03
        let d = identify(&f, at([10, 0, 0, 3]), Some("SHA256:new3".into()), Some(jetson(Some("1423125010225"), Some("NVIDIA Jetson Orin Nano Engineering Reference Developer Kit Super"))));
        assert_eq!((d.known_by, d.profile_id.as_deref(), d.jetson), (Some("login"), Some("p03"), true));
        assert_eq!(state(&presence(&f, &[d], &slots()), "p03").state, "here");
        // a PC (no device tree) is not a Jetson; another board's model says what it is
        let pc = identify(&f, at([10, 0, 0, 50]), None, Some(Identified { hostname: Some("ubuntu-pc".into()), ..jetson(None, None) }));
        assert!(!pc.jetson && pc.known_by.is_none());
        assert_eq!(pc.known_hostname.as_deref(), Some("ubuntu-pc"));
        let pi = identify(&f, at([10, 0, 0, 51]), None, Some(jetson(Some("10000000abcd"), Some("Raspberry Pi 4 Model B Rev 1.4"))));
        assert!(!pi.jetson && pi.profile_id.is_none());
    }

    #[test]
    fn a_key_copied_onto_two_boards_names_neither() {
        let f = fleet();
        let d = identify(&f, at([10, 0, 0, 20]), Some("SHA256:KC".into()), None);
        assert!(d.shared_key && d.known_serial.is_none() && !d.jetson);
        assert_eq!(state(&presence(&f, &[d], &slots()), "pca").state, "shared_key");
    }

    #[test]
    fn a_board_seen_elsewhere_and_one_never_opened() {
        let f = fleet();
        let found = vec![
            identify(&f, at([10, 0, 0, 3]), Some("SHA256:K4".into()), None),
            identify(&f, at([10, 0, 0, 5]), Some("SHA256:K3".into()), None),
            identify(&f, at([10, 0, 0, 9]), Some("SHA256:K4".into()), None),
        ];
        let p = presence(&f, &found, &slots());
        let v03 = state(&p, "p03");
        assert_eq!((v03.state, v03.seen_at.as_deref()), ("other_board", Some("10.0.0.5")), "not at 10.0.0.3, but answering at 10.0.0.5");
        // never opened here: whatever answers cannot be confirmed, but is named when it is known
        let n = state(&p, "pnew");
        assert_eq!((n.state, n.other_hostname.as_deref()), ("unconfirmed", Some("vns-04")));
        // nothing searched (no wired link): every saved board is "not searched"
        assert!(presence(&f, &[], &[]).iter().all(|x| x.state == "not_searched"));
    }
}
