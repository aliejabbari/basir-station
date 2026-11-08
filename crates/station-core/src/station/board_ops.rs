//! Finding boards on the network and naming them without a password, and measuring recordings before
//! they are deleted.
//!
//! A search tries port 22 on every address of this computer's subnets and of 10.0.0.0/24 (where BASIR
//! boards live), a few dozen at a time with short timeouts, and stops when asked. Each SSH server found is
//! then identified, most certain first: its host key (from the key exchange alone, nothing is sent) against
//! the boards this station has opened before; a saved board at that address; and, when allowed, a login
//! with this computer's SSH keys or agent (never a password), which reads the board's model, hostname and
//! serial.

use std::sync::OnceLock;

use futures::StreamExt;

use super::*;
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
    pub known_serial: Option<String>,
    pub known_hostname: Option<String>,
    /// How it was recognised: `host_key` (a board this station opened before), `address` (the last
    /// board seen at this address; boards get swapped, so a hint), or none.
    pub known_by: Option<&'static str>,
    /// A saved board for this address or this serial: connecting is one click.
    pub profile_id: Option<String>,
    pub identity: Option<Identified>,
    /// A Jetson for sure: a known board, or a model string that says so.
    pub jetson: bool,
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
fn key_credentials() -> Vec<Credential> {
    let mut v = Vec::new();
    if cfg!(windows) || std::env::var_os("SSH_AUTH_SOCK").is_some() {
        v.push(Credential::Agent);
    }
    for k in ssh::default_key_files().into_iter().take(2) {
        v.push(Credential::KeyFile { path: k, passphrase: None });
    }
    v
}

const IDENTIFY: &str = "tr -d '\\000' < /proc/device-tree/model 2>/dev/null; echo; hostname; tr -d '\\000' < /proc/device-tree/serial-number 2>/dev/null; echo";

async fn key_login(ip: &str, port: u16, users: &[String], creds: &[Credential]) -> Option<Identified> {
    let opts = ssh::Options { connect_timeout: Duration::from_secs(3), auth_timeout: Duration::from_secs(4), keepalive: Duration::from_secs(5) };
    for user in users {
        for cred in creds {
            let target = Target { host: ip.to_string(), port, user: user.clone() };
            let Ok(s) = ssh::Session::connect(&target, cred, &opts).await else { continue };
            let out = s.exec(IDENTIFY, None, Duration::from_secs(5)).await;
            s.close().await;
            let text = out.map(|o| o.stdout_text()).unwrap_or_default();
            let mut lines = text.lines().map(|l| l.trim().to_string());
            let nz = |s: Option<String>| s.filter(|x| !x.is_empty());
            return Some(Identified {
                user: user.clone(),
                auth: if matches!(cred, Credential::Agent) { "agent".into() } else { "key".into() },
                key_path: match cred {
                    Credential::KeyFile { path, .. } => Some(path.display().to_string()),
                    _ => None,
                },
                model: nz(lines.next()),
                hostname: nz(lines.next()),
                serial: nz(lines.next()),
            });
        }
    }
    None
}

impl Station {
    /// Search the network for boards (see the module comment). `try_keys`: also log in with this
    /// computer's SSH keys to name the boards nothing else names. A search already running is stopped.
    pub async fn scan_boards(self: &Arc<Self>, port: u16, try_keys: bool) -> Vec<BoardFound> {
        let port = if port == 0 { 22 } else { port };
        let (tx, rx) = watch::channel(false);
        let id = SCAN_ID.fetch_add(1, Ordering::Relaxed) + 1;
        if let Some((_, old)) = scan_stop().lock().await.replace((id, tx)) {
            let _ = old.send(true);
        }
        let nets = discovery::search_nets(discovery::local_networks());
        let me = self.clone();
        let found = discovery::scan_until(&nets, port, Duration::from_millis(700), 48, move |d, t| me.events.scan_progress(d, t), rx.clone()).await;
        let (profiles, fleet_boards, addresses) = {
            let f = self.fleet.lock().await;
            (f.data.profiles.clone(), f.data.boards.clone(), f.data.addresses.clone())
        };
        let users = key_users(&profiles);
        let creds = if try_keys { key_credentials() } else { vec![] };
        let stopped = || *rx.borrow();
        let jobs = found.into_iter().filter(|x| x.banner.is_some()).map(|x| {
            let (profiles, fleet_boards, addresses, users, creds) = (&profiles, &fleet_boards, &addresses, &users, &creds);
            async move {
                let ip = x.ip.to_string();
                let target = Target { host: ip.clone(), port: x.port, user: String::new() };
                let fp = if stopped() { None } else { ssh::Session::host_key(&target, Duration::from_secs(3)).await.ok().map(|k| k.fingerprint) };
                let by_key = fp.as_deref().and_then(|fp| fleet_boards.values().find(|b| b.fingerprints.last().map(|f| f == fp).unwrap_or(false)));
                let (mut serial, mut hostname, mut known_by) = match by_key {
                    Some(b) => (Some(b.serial.clone()), b.hostname.clone(), Some("host_key")),
                    None => match addresses.get(&format!("{ip}:{}", x.port)) {
                        Some(s) => (Some(s.clone()), fleet_boards.get(s).and_then(|b| b.hostname.clone()), Some("address")),
                        None => (None, None, None),
                    },
                };
                let at_addr = profiles.iter().find(|p| p.host == ip && p.port == x.port);
                let by_serial = serial.as_deref().and_then(|s| profiles.iter().find(|p| p.last_serial.as_deref() == Some(s) || p.expected_serial.as_deref() == Some(s)));
                let mut profile_id = at_addr.or(by_serial).map(|p| p.id.clone());
                // a key login only for what is not recognised yet, and never after a stop
                let identity = if !creds.is_empty() && known_by != Some("host_key") && !stopped() { key_login(&ip, x.port, users, creds).await } else { None };
                if let Some(id) = &identity {
                    if id.serial.is_some() {
                        serial = id.serial.clone();
                        known_by = known_by.or(Some("login"));
                        if profile_id.is_none() {
                            profile_id = profiles.iter().find(|p| p.last_serial == id.serial).map(|p| p.id.clone());
                        }
                    }
                    hostname = id.hostname.clone().or(hostname);
                }
                let model_says = identity.as_ref().and_then(|i| i.model.as_deref()).map(|m| m.contains("Jetson") || m.contains("NVIDIA")).unwrap_or(false);
                let jetson = known_by == Some("host_key") || model_says || serial.as_deref().is_some_and(|s| fleet_boards.contains_key(s));
                BoardFound { found: x, fingerprint: fp, known_serial: serial, known_hostname: hostname, known_by, profile_id, identity, jetson }
            }
        });
        let mut out: Vec<BoardFound> = futures::stream::iter(jobs).buffer_unordered(8).collect().await;
        out.sort_by_key(|b| (!b.jetson, !b.found.likely_board, u32::from(b.found.ip)));
        let mut g = scan_stop().lock().await;
        if g.as_ref().map(|(n, _)| *n == id).unwrap_or(false) {
            *g = None;
        }
        out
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
