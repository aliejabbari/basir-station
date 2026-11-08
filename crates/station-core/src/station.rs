//! The station as a service: saved boards, live connections, the refresh loop and every
//! operation the UI calls. The desktop app is a thin layer over this; tests drive it with
//! the demo boards or a loopback SSH server.
//!
//! One connection per board. A refresh task probes the board every few seconds (quick
//! sections), runs a full probe on connect, after a reboot and every few minutes, and on
//! a dropped link reconnects by itself with a growing pause, so an operator never has to.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock as StdRwLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::sync::{Mutex, RwLock, watch};

use crate::actions::{self, Action, Outcome, Plan};
use crate::cfg::{self, Compatibility, Diff};
use crate::derive;
use crate::discovery::{self, Found, LocalNet};
use crate::error::{Error, ErrorInfo, Result};
use crate::fleet::{self, AuthKind, KnownBoard, Observation, Profile};
use crate::download;
use crate::live::LiveView;
use crate::model::{ConfigSummary, Coverage, LogTail, ProbeReport, RunAnalysis};
use crate::readiness::{self, Check, State};
use crate::recordings::{self, RecordingRoot};
use crate::probe::{self, Request};
use crate::tilepyramid;
use crate::snapshot::{self, Snapshot};
use crate::ssh::{self, Credential, HostKey, Target};
use crate::warnings;
use crate::demo;

/// The keyring entry holding the passwords that have opened boards here (JSON list).
const FLEET_PASSWORDS: &str = "fleet-passwords";

mod camera_ops;
mod configs_ops;
mod ground_ops;
mod maps_ops;
mod provision_ops;
mod software_ops;
mod wizard_ops;
mod board_ops;
mod field_ops;
pub use board_ops::{BoardFound, BoardScan, Identified, SavedPresence};
pub(crate) use board_ops::{IDENTIFY, key_credentials, parse_identify};
pub use field_ops::{FIELD_KEY, FieldSearch, SwitchOutcome};
pub use provision_ops::{FinalCheck, PathsView};
pub use software_ops::SoftwarePlan;
pub use camera_ops::{CameraOptions, CameraReady, HttpReply};
pub use maps_ops::{Holes, MapCopy, MapScan, MapSide};
pub use ground_ops::ReplaySource;

/// Where the station reports what happens, to the UI.
pub trait Events: Send + Sync + 'static {
    fn snapshot(&self, board_key: &str, snap: &Snapshot);
    fn board_event(&self, ev: &BoardEvent);
    fn scan_progress(&self, done: usize, total: usize);
    fn live(&self, board_key: &str, view: &LiveView);
    fn download(&self, progress: &download::Progress);
    fn map_copy(&self, _progress: &crate::maptransfer::Progress) {}
    /// A folder on this computer is being scanned for the map page.
    fn map_scan(&self, _progress: &maps_ops::MapScan) {}
    /// A root script on this computer (kit preparation, flash) moved on.
    fn root_job(&self, _progress: &crate::rootjob::JobProgress) {}
    /// Step `step` (of `total`) of a running plan started on a board.
    fn action_progress(&self, _board_key: &str, _plan_id: &str, _step: usize, _total: usize) {}
}

/// The OS keyring (or a test double). Passwords never touch the station's files.
pub trait Secrets: Send + Sync + 'static {
    fn get(&self, id: &str) -> Option<String>;
    fn set(&self, id: &str, secret: &str) -> std::result::Result<(), String>;
    fn delete(&self, id: &str);
}

#[derive(Debug, Clone, Serialize)]
pub struct BoardEvent {
    pub board_key: String,
    /// `lost`, `reconnecting`, `connected` or `closed`
    pub state: &'static str,
    pub error: Option<ErrorInfo>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProfileView {
    pub profile: Profile,
    pub has_password: bool,
    pub demo: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConnectResult {
    pub board_key: String,
    pub host_key: Option<HostKey>,
    pub observation: Option<Observation>,
    pub snapshot: Snapshot,
}

#[derive(Debug, Clone, Serialize)]
pub struct FoundView {
    #[serde(flatten)]
    pub found: Found,
    pub known_serial: Option<String>,
    pub known_hostname: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BaseCandidate {
    pub path: String,
    pub name: String,
    pub label: Option<String>,
    /// The live camera is on in it: a flight config, which carries the camera's own calibration.
    pub camera: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct HilPreflight {
    pub service_build: Option<String>,
    pub default_base: Option<String>,
    /// The calibration label of the default base config (TAKI_2026-10-18_HADI1).
    pub label: Option<String>,
    pub candidates: Vec<BaseCandidate>,
    /// Names already taken in the service build's config folder.
    pub config_names: Vec<String>,
    pub tiles_root: Option<String>,
    pub dem_path: Option<String>,
    pub coverage: Option<Coverage>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HilVerification {
    pub ok: bool,
    pub checks: Vec<Check>,
}

/// The part of a HIL preflight that comes from what is already known of the board.
pub fn preflight_base(full: &ProbeReport) -> HilPreflight {
    let active = derive::active_build(full);
    let build = active.as_ref().and_then(|a| a.unit_build.as_deref()).and_then(|n| full.build(n));
    let default_base = actions::pick_base_config(full);
    let mut candidates: Vec<BaseCandidate> = build
        .map(|b| {
            b.configs
                .iter()
                .map(|c| BaseCandidate { path: c.path.clone(), name: c.name.clone(), label: c.label.clone(), camera: c.camera })
                .collect()
        })
        .unwrap_or_default();
    candidates.sort_by_key(|c| (!c.camera, c.label.is_none(), c.name.clone()));
    let base_cfg = default_base.as_deref().and_then(|p| build.and_then(|b| b.configs.iter().find(|c| c.path == p)));
    let kv = warnings::active_config(full, active.as_ref()).and_then(|c| c.kv.as_ref()).or_else(|| base_cfg.and_then(|c| c.kv.as_ref()));
    let tiles_root = kv.and_then(|k| k.get("map.tiles_root").cloned()).or_else(|| full.data.as_ref().and_then(|d| d.tiles.first()).map(|t| t.root.clone()));
    let dem_path = kv.and_then(|k| k.get("map.dem_path").cloned()).or_else(|| full.data.as_ref().and_then(|d| d.dem.first()).map(|d| d.path.clone()));
    HilPreflight {
        service_build: build.map(|b| b.name.clone()),
        label: base_cfg.and_then(|c| c.label.clone()),
        default_base,
        config_names: build.map(|b| b.configs.iter().map(|c| c.name.clone()).collect()).unwrap_or_default(),
        candidates,
        coverage: None,
        tiles_root,
        dem_path,
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub refresh: Duration,
    pub full_every: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing { refresh: Duration::from_secs(3), full_every: Duration::from_secs(300) }
    }
}

enum Link {
    Ssh { session: Arc<ssh::Session>, target: Target, cred: Credential },
    Demo(&'static demo::DemoBoard),
}

#[derive(Default)]
struct BoardData {
    full: Option<ProbeReport>,
    full_at: Option<Instant>,
    merged: Option<ProbeReport>,
    snap: Option<Snapshot>,
}

struct Board {
    key: String,
    link: Mutex<Link>,
    data: Mutex<BoardData>,
    stop: watch::Sender<bool>,
    tick: AtomicU64,
    live: Mutex<Option<watch::Sender<bool>>>,
    sftp: Mutex<Option<Arc<russh_sftp::client::SftpSession>>>,
    plans: Mutex<HashMap<String, Plan>>,
    camera: Mutex<Option<camera_ops::CameraRun>>,
    /// The running BASIR's own tile root (from its run's config), for the ground view's map.
    ground_tiles: std::sync::Mutex<Option<String>>,
    /// Tests: the board's files under this folder; every probe of the board reads there.
    root: Option<String>,
    /// `connected`, `lost` or `reconnecting`: the link as the refresh loop last found it.
    state: std::sync::Mutex<&'static str>,
}

impl Board {
    fn set_state(&self, s: &'static str) {
        *self.state.lock().unwrap_or_else(|p| p.into_inner()) = s;
    }

    fn link_state(&self) -> &'static str {
        *self.state.lock().unwrap_or_else(|p| p.into_inner())
    }
}

pub struct Station {
    data_dir: PathBuf,
    downloads: Mutex<HashMap<String, watch::Sender<bool>>>,
    fleet: Mutex<fleet::Store>,
    boards: RwLock<HashMap<String, Arc<Board>>>,
    timing: StdRwLock<Timing>,
    /// What each recording was found to hold, per board serial and recording signature.
    analyses: Mutex<HashMap<String, BTreeMap<String, RunAnalysis>>>,
    /// Demo boards are listed only when asked for (a tour, a screenshot, the browser demo).
    demo: AtomicBool,
    map_cache: Mutex<maps_ops::MapCache>,
    map_copies: Mutex<HashMap<String, watch::Sender<bool>>>,
    /// Tile folders on this computer the map page has opened, by their `tiles://` id.
    local_tiles: Mutex<HashMap<String, PathBuf>>,
    /// The config the settings form last read, per board and path: re-checking pending changes reuses it
    /// instead of reading the board again on every keystroke.
    settings_read: Mutex<HashMap<(String, String), ConfigSummary>>,
    /// The new-board wizard's records (`wizards.json`).
    wizards: Mutex<crate::wizard::Store>,
    /// Named map areas (`areas.json`).
    areas: Mutex<crate::areas::Store>,
    /// Root scripts on this computer, by id: the last progress of each.
    root_jobs: Mutex<HashMap<String, crate::rootjob::JobProgress>>,
    /// The new-board wizard's set-up plans and jobs on boards (camera plugins, builds, switches).
    provision: Mutex<provision_ops::ProvisionState>,
    events: Arc<dyn Events>,
    secrets: Arc<dyn Secrets>,
    ssh_options: ssh::Options,
    /// Runs being replayed on the ground-control page, by id.
    replays: Mutex<HashMap<String, ground_ops::ReplaySlot>>,
    replay_seq: AtomicU64,
    /// BASIR Station HIL: its addresses and passwords, the board it opened and that board's datasets.
    field: Mutex<field_ops::FieldOps>,
}

fn demo_profile(d: &demo::DemoBoard) -> Profile {
    let full = d.full();
    let id = full.identity.as_ref();
    Profile {
        id: d.id.to_string(),
        name: d.name.to_string(),
        host: d.host.to_string(),
        port: 22,
        user: "vns".into(),
        auth: AuthKind::Password,
        last_serial: id.and_then(|i| i.serial.clone()),
        last_hostname: id.and_then(|i| i.hostname.clone()),
        ..Default::default()
    }
}

fn expand_home(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/") {
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
        if let Some(h) = home {
            return Path::new(&h).join(rest);
        }
    }
    PathBuf::from(p)
}

fn backoff(failures: u32) -> Duration {
    Duration::from_secs(match failures {
        0 | 1 => 2,
        2 => 4,
        3 => 8,
        4 => 15,
        _ => 30,
    })
}

impl Station {
    pub fn new(data_dir: impl Into<PathBuf>, events: Arc<dyn Events>, secrets: Arc<dyn Secrets>) -> Arc<Station> {
        let data_dir = data_dir.into();
        let fleet = fleet::Store::load(data_dir.join("boards.json"));
        let wizards = crate::wizard::Store::load(data_dir.join("wizards.json"));
        let areas = crate::areas::Store::load(data_dir.join("areas.json"));
        Arc::new(Station {
            data_dir,
            downloads: Mutex::new(HashMap::new()),
            fleet: Mutex::new(fleet),
            boards: RwLock::new(HashMap::new()),
            timing: StdRwLock::new(Timing::default()),
            analyses: Mutex::new(HashMap::new()),
            demo: AtomicBool::new(false),
            map_cache: Mutex::new(HashMap::new()),
            map_copies: Mutex::new(HashMap::new()),
            local_tiles: Mutex::new(HashMap::new()),
            settings_read: Mutex::new(HashMap::new()),
            wizards: Mutex::new(wizards),
            areas: Mutex::new(areas),
            root_jobs: Mutex::new(HashMap::new()),
            provision: Mutex::new(Default::default()),
            events,
            secrets,
            ssh_options: ssh::Options::default(),
            replays: Station::replays_new(),
            replay_seq: AtomicU64::new(0),
            field: Mutex::new(Default::default()),
        })
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn set_timing(&self, refresh: Duration, full_every: Duration) {
        if let Ok(mut t) = self.timing.write() {
            t.refresh = refresh.clamp(Duration::from_secs(1), Duration::from_secs(60));
            t.full_every = full_every.clamp(Duration::from_secs(30), Duration::from_secs(3600));
        }
    }

    fn timing(&self) -> Timing {
        self.timing.read().map(|t| *t).unwrap_or_default()
    }

    // ─────────────────────────── profiles ───────────────────────────

    pub async fn list_profiles(&self) -> Vec<ProfileView> {
        let f = self.fleet.lock().await;
        let mut v: Vec<ProfileView> = f
            .data
            .profiles
            .iter()
            .map(|p| ProfileView { profile: p.clone(), has_password: p.password_saved, demo: false })
            .collect();
        if self.demo.load(Ordering::Relaxed) {
            v.extend(demo::BOARDS.iter().map(|d| ProfileView { profile: demo_profile(d), has_password: false, demo: true }));
        }
        v
    }

    /// List the demo boards too (a tour or a screenshot; the installed app does not).
    pub fn set_demo(&self, on: bool) {
        self.demo.store(on, Ordering::Relaxed);
    }

    pub async fn save_profile(&self, mut p: Profile, password: Option<String>) -> Result<Profile> {
        p.host = p.host.trim().to_string();
        p.user = p.user.trim().to_string();
        if p.host.is_empty() || p.user.is_empty() {
            return Err(Error::Other("host and user are required".into()));
        }
        if p.port == 0 {
            p.port = 22;
        }
        if p.name.trim().is_empty() {
            p.name = p.host.clone();
        }
        let mut f = self.fleet.lock().await;
        if p.id.is_empty() {
            p.id = fleet::new_id();
            p.created_unix = probe::now_unix();
        } else if let Some(old) = f.profile(&p.id) {
            p.password_saved = old.password_saved;
            p.created_unix = old.created_unix;
            p.last_serial = old.last_serial.clone();
            p.last_hostname = old.last_hostname.clone();
            p.last_seen_unix = old.last_seen_unix;
        }
        if let Some(pw) = password.filter(|s| !s.is_empty()) {
            self.secrets.set(&p.id, &pw).map_err(Error::Keyring)?;
            p.password_saved = true;
        }
        if p.auth != AuthKind::Password && p.password_saved {
            self.secrets.delete(&p.id);
            p.password_saved = false;
        }
        f.upsert_profile(p.clone());
        f.save()?;
        Ok(p)
    }

    pub async fn delete_profile(self: &Arc<Self>, id: &str) -> Result<()> {
        self.disconnect(id).await;
        let mut f = self.fleet.lock().await;
        if f.remove_profile(id) {
            self.secrets.delete(id);
            f.save()?;
        }
        Ok(())
    }

    pub async fn known_boards(&self) -> Vec<KnownBoard> {
        let f = self.fleet.lock().await;
        let mut v: Vec<KnownBoard> = f.data.boards.values().cloned().collect();
        v.sort_by(|a, b| b.last_seen_unix.total_cmp(&a.last_seen_unix));
        v
    }

    pub async fn accept_host_key(&self, serial: &str, fingerprint: &str) -> Result<()> {
        let mut f = self.fleet.lock().await;
        f.accept_key(serial, fingerprint);
        f.save()?;
        Ok(())
    }

    // ─────────────────────────── discovery ───────────────────────────

    pub fn local_networks(&self) -> Vec<LocalNet> {
        discovery::local_networks()
    }

    /// The search of `scan_boards` (wired Ethernet on 10.0.0.x only), as the older list; a board is named
    /// by its host key, never by the address it answers at.
    pub async fn scan(self: &Arc<Self>, port: u16) -> Vec<FoundView> {
        self.scan_boards(port, false)
            .await
            .found
            .into_iter()
            .map(|b| FoundView { found: b.found, known_serial: b.known_serial, known_hostname: b.known_hostname })
            .collect()
    }

    // ─────────────────────────── connections ───────────────────────────

    /// Every password that has opened a board here: the fleet list plus each saved board's own.
    /// Boards are swapped on the same address and share a few passwords, so when the saved one is
    /// refused (or there is none) the others are tried before the operator is asked.
    fn known_passwords(&self, profiles: &[Profile]) -> Vec<String> {
        let mut v: Vec<String> = self.secrets.get(FLEET_PASSWORDS).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        for p in profiles {
            if let Some(pw) = self.secrets.get(&p.id) {
                v.push(pw);
            }
        }
        let mut seen = std::collections::HashSet::new();
        v.retain(|p| !p.is_empty() && seen.insert(p.clone()));
        v
    }

    /// Add a password the station tries on every board (the operator's own list; kept in the keyring).
    pub fn add_known_password(&self, pw: &str) {
        if !pw.is_empty() {
            self.remember_password(pw);
        }
    }

    fn remember_password(&self, pw: &str) {
        let mut v: Vec<String> = self.secrets.get(FLEET_PASSWORDS).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        v.retain(|p| p != pw);
        v.insert(0, pw.to_string());
        v.truncate(12);
        if let Err(e) = self.secrets.set(FLEET_PASSWORDS, &serde_json::to_string(&v).unwrap_or_default()) {
            tracing::warn!("cannot keep the fleet passwords: {e}");
        }
    }

    /// Log in, trying the known passwords when the given or saved one is refused; the one that
    /// works is saved for this board.
    async fn login(&self, profile: &Profile, target: &Target, password: Option<String>) -> Result<(ssh::Session, Credential)> {
        if profile.auth != AuthKind::Password {
            let cred = self.credential(profile, password).await?;
            let s = ssh::Session::connect(target, &cred, &self.ssh_options).await?;
            return Ok((s, cred));
        }
        let given = password.filter(|s| !s.is_empty());
        let saved = self.secrets.get(&profile.id);
        let profiles: Vec<Profile> = self.fleet.lock().await.data.profiles.clone();
        let mut tries: Vec<String> = given.iter().chain(saved.iter()).cloned().collect();
        for pw in self.known_passwords(&profiles) {
            if !tries.contains(&pw) {
                tries.push(pw);
            }
        }
        if tries.is_empty() {
            return Err(Error::NeedPassword(profile.name.clone()));
        }
        let mut last = Error::NeedPassword(profile.name.clone());
        for (i, pw) in tries.iter().enumerate() {
            let cred = Credential::Password(pw.clone());
            match ssh::Session::connect(target, &cred, &self.ssh_options).await {
                Ok(s) => {
                    if saved.as_deref() != Some(pw.as_str()) {
                        let _ = self.secrets.set(&profile.id, pw);
                        if i > 0 {
                            tracing::info!(board = %profile.name, "logged in with another known password; saved for this board");
                        }
                    }
                    self.remember_password(pw);
                    return Ok((s, cred));
                }
                Err(e @ Error::AuthRejected { .. }) => last = e,
                Err(e) => return Err(e),
            }
        }
        Err(if given.is_none() && saved.is_none() { Error::NeedPassword(profile.name.clone()) } else { last })
    }

    async fn credential(&self, p: &Profile, password: Option<String>) -> Result<Credential> {
        match p.auth {
            AuthKind::Password => {
                let pw = password.filter(|s| !s.is_empty()).or_else(|| self.secrets.get(&p.id));
                pw.map(Credential::Password).ok_or_else(|| Error::NeedPassword(p.name.clone()))
            }
            AuthKind::Key => {
                let path = match p.key_path.as_deref().filter(|s| !s.trim().is_empty()) {
                    Some(k) => expand_home(k.trim()),
                    None => ssh::default_key_files().into_iter().next().ok_or_else(|| Error::Key {
                        path: "~/.ssh".into(),
                        reason: "no private key found".into(),
                    })?,
                };
                Ok(Credential::KeyFile { path, passphrase: password.filter(|s| !s.is_empty()) })
            }
            AuthKind::Agent => Ok(Credential::Agent),
        }
    }

    pub async fn connect(self: &Arc<Self>, profile_id: &str, password: Option<String>) -> Result<ConnectResult> {
        self.disconnect(profile_id).await;
        if let Some(d) = demo::board(profile_id) {
            let full = d.full();
            let snap = snapshot::build(full.clone(), None, probe::now_unix());
            let board = self.insert(profile_id, Link::Demo(d), full, snap.clone()).await;
            self.spawn_refresher(board);
            return Ok(ConnectResult { board_key: profile_id.to_string(), host_key: None, observation: None, snapshot: snap });
        }
        let profile = self.fleet.lock().await.profile(profile_id).cloned().ok_or_else(|| Error::UnknownProfile(profile_id.into()))?;
        let target = Target { host: profile.host.clone(), port: profile.port, user: profile.user.clone() };
        tracing::info!(board = %profile.name, addr = %target.addr(), "connecting");
        let (session, cred) = self.login(&profile, &target, password).await?;
        let session = Arc::new(session);
        let out = match probe::run(&session, &Request::full()).await {
            Ok(o) => o,
            Err(e) => {
                session.close().await;
                return Err(e);
            }
        };
        let id = out.report.identity.clone().unwrap_or_default();
        let observation = {
            let mut f = self.fleet.lock().await;
            let o = f.observe(
                &target.addr(),
                id.serial.as_deref(),
                id.hostname.as_deref(),
                id.model.as_deref(),
                &session.host_key.fingerprint,
                probe::now_unix(),
                Some(profile_id),
            );
            // a board saved by its address gets the name the board gives itself: `vns-03 · 0459`
            if let (Some(host), Some(p)) = (id.hostname.as_deref(), f.profile(profile_id).cloned()) {
                if p.name == p.host || p.name.trim().is_empty() {
                    let tail: String = id.serial.as_deref().map(|s| s.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect()).unwrap_or_default();
                    let mut p2 = p;
                    p2.name = if tail.is_empty() { host.to_string() } else { format!("{host} · {tail}") };
                    f.upsert_profile(p2);
                }
            }
            if let Err(e) = f.save() {
                tracing::warn!("cannot save the fleet: {e}");
            }
            o
        };
        tracing::info!(serial = ?id.serial, hostname = ?id.hostname, probe_ms = out.round_trip_ms, bytes = out.bytes, "connected");
        let snap = snapshot::build(out.report.clone(), None, out.station_mid_unix);
        let host_key = Some(session.host_key.clone());
        // a board without an RTC battery wakes up in 1970: put the clock right by itself, so logs and
        // recordings get real times (the operator would always say yes)
        let reset = id.time_unix.map(|t| t < derive::SANE_CLOCK_UNIX).unwrap_or(false);
        if let (true, Credential::Password(pw)) = (reset, &cred) {
            let cmd = format!("sudo -S -p '' date -u -s @{}", probe::now_unix().round() as i64);
            match session.exec(&cmd, Some(format!("{pw}\n").as_bytes()), Duration::from_secs(20)).await {
                Ok(o) if o.ok() => tracing::info!(board = %profile.name, "board clock was reset (1970); set from this computer"),
                Ok(o) => tracing::warn!(board = %profile.name, err = %o.stderr_text().trim(), "could not set the board clock"),
                Err(e) => tracing::warn!(board = %profile.name, "could not set the board clock: {e}"),
            }
        }
        let board = self.insert(profile_id, Link::Ssh { session, target, cred }, out.report, snap.clone()).await;
        self.spawn_refresher(board);
        Ok(ConnectResult { board_key: profile_id.to_string(), host_key, observation: Some(observation), snapshot: snap })
    }

    async fn insert(&self, key: &str, link: Link, full: ProbeReport, snap: Snapshot) -> Arc<Board> {
        self.insert_board(key, link, full, snap, None).await
    }

    /// `insert`, the board's files under `root` (tests).
    async fn insert_board(&self, key: &str, link: Link, full: ProbeReport, snap: Snapshot, root: Option<String>) -> Arc<Board> {
        let (stop, _) = watch::channel(false);
        let board = Arc::new(Board {
            key: key.to_string(),
            link: Mutex::new(link),
            data: Mutex::new(BoardData { merged: Some(full.clone()), full: Some(full), full_at: Some(Instant::now()), snap: Some(snap) }),
            stop,
            tick: AtomicU64::new(0),
            live: Mutex::new(None),
            sftp: Mutex::new(None),
            plans: Mutex::new(HashMap::new()),
            camera: Mutex::new(None),
            ground_tiles: std::sync::Mutex::new(None),
            root,
            state: std::sync::Mutex::new("connected"),
        });
        self.boards.write().await.insert(key.to_string(), board.clone());
        board
    }

    pub async fn disconnect(&self, key: &str) {
        let b = self.boards.write().await.remove(key);
        if let Some(b) = b {
            let _ = b.stop.send(true);
            if let Some(l) = b.live.lock().await.take() {
                let _ = l.send(true);
            }
            if let Link::Ssh { session, .. } = &*b.link.lock().await {
                session.close().await;
            }
            self.events.board_event(&BoardEvent { board_key: key.to_string(), state: "closed", error: None });
            tracing::info!(board = key, "disconnected");
        }
    }

    pub async fn disconnect_all(&self) {
        let keys: Vec<String> = self.boards.read().await.keys().cloned().collect();
        for k in keys {
            self.disconnect(&k).await;
        }
    }

    async fn board(&self, key: &str) -> Result<Arc<Board>> {
        self.boards.read().await.get(key).cloned().ok_or_else(|| Error::NotConnected(key.into()))
    }

    fn spawn_refresher(self: &Arc<Self>, board: Arc<Board>) {
        let me = self.clone();
        let mut stop = board.stop.subscribe();
        tokio::spawn(async move {
            let mut failures: u32 = 0;
            loop {
                let wait = if failures == 0 { me.timing().refresh } else { backoff(failures) };
                tokio::select! {
                    _ = tokio::time::sleep(wait) => {}
                    _ = stop.changed() => break,
                }
                if *stop.borrow() {
                    break;
                }
                match me.refresh_board(&board, false).await {
                    Ok(snap) => {
                        if failures > 0 {
                            board.set_state("connected");
                            me.events.board_event(&BoardEvent { board_key: board.key.clone(), state: "connected", error: None });
                        }
                        failures = 0;
                        me.events.snapshot(&board.key, &snap);
                    }
                    Err(e) => {
                        failures += 1;
                        tracing::warn!(board = %board.key, failures, "refresh failed: {e}");
                        board.set_state("lost");
                        me.events.board_event(&BoardEvent { board_key: board.key.clone(), state: "lost", error: Some(e.info()) });
                        if failures >= 2 {
                            me.reconnect(&board).await;
                        }
                    }
                }
            }
        });
    }

    async fn reconnect(&self, board: &Board) {
        let (target, cred) = match &*board.link.lock().await {
            Link::Ssh { target, cred, .. } => (target.clone(), cred.clone()),
            Link::Demo(_) => return,
        };
        board.set_state("reconnecting");
        self.events.board_event(&BoardEvent { board_key: board.key.clone(), state: "reconnecting", error: None });
        match ssh::Session::connect(&target, &cred, &self.ssh_options).await {
            Ok(s) => {
                let mut link = board.link.lock().await;
                if let Link::Ssh { session, .. } = &mut *link {
                    let old = std::mem::replace(session, Arc::new(s));
                    old.close().await;
                }
                // a reconnect may follow a reboot or a board swap: take a full look
                board.data.lock().await.full_at = None;
                *board.sftp.lock().await = None;
                tracing::info!(board = %board.key, "reconnected");
            }
            Err(e) => tracing::warn!(board = %board.key, "reconnect failed: {e}"),
        }
    }

    async fn refresh_board(&self, board: &Board, force_full: bool) -> Result<Snapshot> {
        enum L {
            Ssh(Arc<ssh::Session>),
            Demo(&'static demo::DemoBoard),
        }
        let l = match &*board.link.lock().await {
            Link::Ssh { session, .. } => L::Ssh(session.clone()),
            Link::Demo(d) => L::Demo(d),
        };
        let timing = self.timing();
        let (merged, mid) = match l {
            L::Demo(d) => {
                let tick = board.tick.fetch_add(1, Ordering::Relaxed) + 1;
                let full = board.data.lock().await.full.clone().unwrap_or_else(|| d.full());
                (probe::merge(&full, &d.quick(tick)), probe::now_unix())
            }
            L::Ssh(session) => {
                let mut q = Request::quick();
                q.root = board.root.clone();
                let quick = probe::run(&session, &q).await?;
                let (mut full, full_at) = {
                    let d = board.data.lock().await;
                    (d.full.clone(), d.full_at)
                };
                let stale = full_at.map(|t| t.elapsed() >= timing.full_every).unwrap_or(true);
                let reboot = full.as_ref().map(|f| probe::rebooted(f, &quick.report)).unwrap_or(true);
                if force_full || stale || reboot || full.is_none() {
                    let mut fr = Request::full();
                    fr.root = board.root.clone();
                    let f = probe::run(&session, &fr).await?;
                    let mut d = board.data.lock().await;
                    d.full = Some(f.report.clone());
                    d.full_at = Some(Instant::now());
                    full = Some(f.report);
                }
                let full = full.unwrap_or_default();
                (probe::merge(&full, &quick.report), quick.station_mid_unix)
            }
        };
        let mut d = board.data.lock().await;
        let prev = d.merged.replace(merged.clone());
        let snap = snapshot::build(merged, prev.as_ref(), mid);
        d.snap = Some(snap.clone());
        Ok(snap)
    }

    /// Probe now (all sections when `full`), report it to the UI too, and return it.
    pub async fn refresh(&self, key: &str, full: bool) -> Result<Snapshot> {
        let b = self.board(key).await?;
        if let Link::Demo(d) = &*b.link.lock().await {
            if full {
                b.data.lock().await.full = Some(d.full());
            }
        }
        let snap = self.refresh_board(&b, full).await?;
        self.events.snapshot(key, &snap);
        Ok(snap)
    }

    pub async fn snapshot(&self, key: &str) -> Option<Snapshot> {
        let b = self.boards.read().await.get(key).cloned()?;
        let d = b.data.lock().await;
        d.snap.clone()
    }

    // ─────────────────────────── live telemetry ───────────────────────────

    /// Start streaming BASIR's telemetry from the board (idempotent).
    pub async fn start_live(self: &Arc<Self>, key: &str) -> Result<()> {
        let b = self.board(key).await?;
        let mut g = b.live.lock().await;
        if g.as_ref().map(|s| !*s.borrow()).unwrap_or(false) {
            return Ok(());
        }
        let (tx, rx) = watch::channel(false);
        *g = Some(tx);
        let me = self.clone();
        let board = b.clone();
        tokio::spawn(async move { me.live_task(board, rx).await });
        Ok(())
    }

    pub async fn stop_live(&self, key: &str) {
        if let Ok(b) = self.board(key).await {
            if let Some(l) = b.live.lock().await.take() {
                let _ = l.send(true);
            }
        }
    }

    /// A map tile from the board's own tile store (cached on this computer), for the map view. Zoom 16
    /// and 17 tiles of a map that has only zoom 18 are made from their children (`tilepyramid`).
    pub async fn tile(&self, key: &str, z: u32, x: u32, y: u32) -> Result<Option<(Vec<u8>, &'static str)>> {
        if key.starts_with("local-") {
            return Ok(self.local_tile(key, z, x, y).await.map(|b| {
                let ct = tile_type(&b);
                (b, ct)
            }));
        }
        // `<board>~run`: the ground-control page asks for the running BASIR's own tile root
        let (key, run_root) = match key.strip_suffix("~run") {
            Some(k) => (k, true),
            None => (key, false),
        };
        let b = self.board(key).await?;
        let (root, serial, own, zooms) = {
            let d = b.data.lock().await;
            let full = d.full.as_ref().ok_or_else(|| Error::NotConnected(key.into()))?;
            let stores = full.data.as_ref().map(|dd| dd.tiles.clone()).unwrap_or_default();
            let first = stores.iter().find(|t| t.exists).map(|t| t.root.clone());
            let wanted = if run_root { b.ground_tiles.lock().unwrap_or_else(|p| p.into_inner()).clone() } else { None };
            let serial = full.identity.as_ref().and_then(|i| i.serial.clone()).unwrap_or_else(|| key.to_string());
            let (root, own) = match wanted {
                Some(w) if Some(&w) != first.as_ref() => (Some(w), true),
                _ => (first, false),
            };
            // the zooms the board's look found in this root (none known for a root only a run names)
            let zooms: Vec<u32> = root
                .as_ref()
                .and_then(|r| stores.iter().find(|t| &t.root == r))
                .map(|t| t.zooms.keys().filter_map(|k| k.parse().ok()).collect())
                .unwrap_or_default();
            (root, serial, own, zooms)
        };
        let Some(root) = root else { return Ok(None) };
        // another root than the map page's: its own cache folder, so the two never mix
        let mut base = self.data_dir.join("tiles").join(&serial);
        if own {
            base = base.join(format!("r{:08x}", crc32fast::hash(root.as_bytes())));
        }
        if tilepyramid::made_here(z) && !zooms.contains(&z) {
            return self.made_tile(&b, &root, &base, z, x, y).await;
        }
        Ok(self.board_tile(&b, &root, &base, z, x, y).await?.map(|bytes| {
            let ct = tile_type(&bytes);
            (bytes, ct)
        }))
    }

    /// A tile of the board's store as it is there: from this computer's cache, else read once over SFTP.
    async fn board_tile(&self, b: &Arc<Board>, root: &str, base: &Path, z: u32, x: u32, y: u32) -> Result<Option<Vec<u8>>> {
        let cache = base.join(z.to_string()).join(x.to_string());
        let local = cache.join(format!("{y}.img"));
        if let Ok(bytes) = tokio::fs::read(&local).await {
            return Ok(Some(bytes));
        }
        let session = match &*b.link.lock().await {
            Link::Ssh { session, .. } => session.clone(),
            Link::Demo(_) => return Ok(None),
        };
        let sftp = {
            let mut g = b.sftp.lock().await;
            match g.as_ref() {
                Some(s) => s.clone(),
                None => {
                    let s = Arc::new(session.sftp().await?);
                    *g = Some(s.clone());
                    s
                }
            }
        };
        let path = format!("{root}/{z}/{x}/{y}.png");
        match sftp.read(path).await {
            Ok(bytes) => {
                let _ = tokio::fs::create_dir_all(&cache).await;
                let _ = tokio::fs::write(&local, &bytes).await;
                Ok(Some(bytes))
            }
            Err(_) => Ok(None),
        }
    }

    /// A zoom 16 or 17 tile made from the map's zoom 18 children (read like any board tile).
    async fn made_tile(&self, b: &Arc<Board>, root: &str, base: &Path, z: u32, x: u32, y: u32) -> Result<Option<(Vec<u8>, &'static str)>> {
        if matches!(&*b.link.lock().await, Link::Demo(_)) {
            return Ok(None);
        }
        Ok(tilepyramid::made(base, z, x, y, |cx, cy| async move { self.board_tile(b, root, base, tilepyramid::NATIVE_ZOOM, cx, cy).await.ok().flatten() }).await)
    }

    // ─────────────────────────── actions ───────────────────────────

    /// Work out what `action` would change on the board, without changing anything.
    pub async fn plan_action(&self, key: &str, action: Action) -> Result<Plan> {
        if let Action::InstallCameraDriver { carrier } = &action {
            return self.plan_camera_driver(key, carrier).await;
        }
        let b = self.board(key).await?;
        let full = b.data.lock().await.full.clone().ok_or_else(|| Error::NotConnected(key.into()))?;
        if matches!(&*b.link.lock().await, Link::Demo(_)) {
            // a demo board can show the plan; it cannot run it
            let files = demo::files_for(&full, &actions::files_needed(&full, &action));
            return actions::plan(&full, &action, &files, probe::now_unix());
        }
        let need = actions::files_needed(&full, &action);
        let mut req = Request::extras();
        req.files = need.clone();
        if let Action::SetConfigValues { config, .. } = &action {
            req.configs = vec![config.clone()];
        }
        // a serial-HIL config names a recording, a map and a DEM: the board says whether they are there and
        // whether the map and DEM lie under the recording's track
        let mut looked = false;
        if let Action::MakeSerialHil { recording, data_file, images_dir, tiles_root, dem_path, activate } = &action {
            let hr = crate::configs::HilRequest { recording: recording.as_deref(), data_file: data_file.as_deref(), images_dir: images_dir.as_deref(), tiles_root: tiles_root.as_deref(), dem_path: dem_path.as_deref(), activate: *activate };
            let (stats, cov) = crate::configs::make_hil_lookups(&full, &hr);
            req.stats = stats;
            if let Some((target, tiles, dem)) = cov {
                req.coverage = vec![target];
                req.tiles_root = tiles;
                req.dem_path = dem;
                req.budget_s = 60.0;
            }
            looked = true;
        }
        // a deletion is judged on what the board does right now: who writes where, and each folder's size
        let deleting = matches!(action, Action::DeleteRecordings { .. });
        if let Action::DeleteRecordings { paths } = &action {
            req.sizes = paths.clone();
            req.sections = vec!["services".into(), "runtime".into()];
        }
        let r = if need.is_empty() && !deleting && !looked { ProbeReport::default() } else { self.extras(key, req).await? };
        let mut report = full;
        if looked {
            report.stats = r.stats.clone();
            report.coverage = r.coverage.clone();
        }
        if deleting {
            report.sizes = r.sizes.clone();
            report.services = r.services.clone().or(report.services);
            report.runtime = r.runtime.clone().or(report.runtime);
            report.logger = r.logger.clone().or(report.logger);
        }
        if let Some(cs) = r.configs {
            // fresh parsed keys of the config being edited
            for c in cs {
                for bd in report.builds.iter_mut().flat_map(|x| x.builds.iter_mut()) {
                    for old in bd.configs.iter_mut().filter(|o| o.path == c.path) {
                        *old = c.clone();
                    }
                }
            }
        }
        let plan = actions::plan(&report, &action, &r.files.unwrap_or_default(), probe::now_unix())?;
        b.plans.lock().await.insert(plan.id.clone(), plan.clone());
        Ok(plan)
    }

    /// Carry out a plan made by `plan_action`, then take a full look at the board.
    pub async fn run_action(&self, key: &str, plan_id: &str, sudo_password: Option<String>, use_login_password: bool) -> Result<Outcome> {
        let b = self.board(key).await?;
        let plan = b.plans.lock().await.remove(plan_id).ok_or_else(|| Error::NotFound(format!("plan {plan_id}")))?;
        let (session, login_pw) = match &*b.link.lock().await {
            Link::Ssh { session, cred, .. } => (session.clone(), match cred {
                Credential::Password(p) => Some(p.clone()),
                _ => None,
            }),
            Link::Demo(_) => return Err(Error::Other("a demo board cannot be changed".into())),
        };
        let pw = sudo_password.filter(|s| !s.is_empty()).or(if use_login_password { login_pw } else { None });
        if plan.needs_sudo && pw.is_none() {
            return Err(Error::NeedSudo);
        }
        let who = format!("station@{}", std::env::var("HOSTNAME").or_else(|_| std::env::var("COMPUTERNAME")).unwrap_or_else(|_| "pc".into()));
        tracing::info!(board = key, action = ?plan.action, "running action");
        let events = self.events.clone();
        let (k, id) = (key.to_string(), plan.id.clone());
        let opts = actions::RunOptions { progress: Some(actions::StepProgress(Arc::new(move |step, total| events.action_progress(&k, &id, step, total)))), ..Default::default() };
        let out = actions::run(&session, &plan, pw.as_deref(), probe::now_unix(), &who, &opts).await;
        tracing::info!(board = key, ok = out.ok, error = ?out.error, "action finished");
        if out.error.as_deref() == Some("sudo.rejected") {
            return Err(Error::SudoRejected);
        }
        // a board that is shutting down or restarting is not probed again: its link is about to go
        if !matches!(plan.action, Action::Power { .. }) {
            if let Ok(snap) = self.refresh_board(&b, true).await {
                self.events.snapshot(key, &snap);
            }
        }
        Ok(out)
    }

    // ─────────────────────────── downloads ───────────────────────────

    /// Copy recordings or files from the board into `dest`; progress arrives as events. `preset` is
    /// `all`, `no_images` or `mohajer` (see `download::Options::preset`).
    pub async fn start_download(
        self: &Arc<Self>,
        key: &str,
        sources: Vec<String>,
        dest: PathBuf,
        preset: &str,
        max_rate: u64,
    ) -> Result<String> {
        let b = self.board(key).await?;
        let session = match &*b.link.lock().await {
            Link::Ssh { session, .. } => session.clone(),
            Link::Demo(_) => return Err(Error::Other("downloads need a real board; this is a demo board".into())),
        };
        if sources.is_empty() {
            return Err(Error::Other("nothing to download".into()));
        }
        let sftp = Arc::new(session.sftp().await?);
        let id = fleet::new_id();
        let (tx, rx) = watch::channel(false);
        self.downloads.lock().await.insert(id.clone(), tx);
        let me = self.clone();
        let mut opts = download::Options::preset(preset);
        opts.max_rate = max_rate;
        let task_id = id.clone();
        tracing::info!(board = key, id = %id, dest = %dest.display(), files = sources.len(), preset, "download started");
        tokio::spawn(async move {
            let fs: Arc<dyn download::RemoteFs> = Arc::new(download::SftpFs { sftp: sftp.clone(), session: Some(session) });
            let events = me.events.clone();
            let report: download::Reporter = Arc::new(move |p| events.download(p));
            let p = download::run(fs, &task_id, &sources, &dest, &opts, rx, report).await;
            tracing::info!(id = %task_id, state = p.state, bytes = p.bytes_done, verified = ?p.verified, error = ?p.error, "download finished");
            let _ = sftp.close().await;
            me.downloads.lock().await.remove(&task_id);
        });
        Ok(id)
    }

    pub async fn cancel_download(&self, id: &str) {
        if let Some(tx) = self.downloads.lock().await.get(id) {
            let _ = tx.send(true);
        }
    }

    // ─────────────────────────── on demand ───────────────────────────

    async fn extras(&self, key: &str, mut req: Request) -> Result<ProbeReport> {
        let b = self.board(key).await?;
        let session = match &*b.link.lock().await {
            Link::Ssh { session, .. } => session.clone(),
            Link::Demo(d) => return Ok(d.full()),
        };
        if req.root.is_none() {
            req.root = b.root.clone();
        }
        Ok(probe::run(&session, &req).await?.report)
    }

    fn find_config(r: &ProbeReport, path: &str) -> Option<ConfigSummary> {
        r.configs
            .iter()
            .flatten()
            .chain(r.builds().iter().flat_map(|b| b.configs.iter()))
            .find(|c| c.path == path && c.text.is_some())
            .cloned()
    }

    pub async fn read_config(&self, key: &str, path: &str) -> Result<ConfigSummary> {
        let mut req = Request::extras();
        req.configs = vec![path.to_string()];
        let r = self.extras(key, req).await?;
        Self::find_config(&r, path)
            .or_else(|| r.builds().iter().flat_map(|b| b.configs.iter()).find(|c| c.path == path).cloned())
            .ok_or_else(|| Error::NotFound(path.to_string()))
    }

    pub async fn config_compat(&self, key: &str, config_path: &str, build: &str) -> Result<Compatibility> {
        let c = self.read_config(key, config_path).await?;
        let kv = c.kv.ok_or_else(|| Error::NotFound(config_path.to_string()))?;
        let b = self.board(key).await?;
        let d = b.data.lock().await;
        let full = d.full.as_ref().ok_or_else(|| Error::NotConnected(key.into()))?;
        let bin = full
            .build(build)
            .and_then(|b| b.main_binary())
            .filter(|b| b.scanned())
            .ok_or_else(|| Error::NotFound(format!("{build}: binary not scanned")))?;
        Ok(cfg::compatibility(&kv, bin))
    }

    /// The settings form of a config with the checks of the settings as they would be after `changes`.
    /// Without changes the config is read fresh from the board; with them, the last reading is reused (the
    /// plan reads the file again and refuses it if it changed). The map page's scan of this board, when
    /// there is one, adds the tile tree's zooms and extent and the DEM files' boxes.
    pub async fn config_settings(&self, key: &str, config_path: &str, changes: &[actions::KeyChange]) -> Result<crate::cfg_settings::Settings> {
        let slot = (key.to_string(), config_path.to_string());
        let cached = if changes.is_empty() { None } else { self.settings_read.lock().await.get(&slot).cloned() };
        let c = match cached {
            Some(c) => c,
            None => {
                let c = self.read_config(key, config_path).await?;
                self.settings_read.lock().await.insert(slot, c.clone());
                c
            }
        };
        if c.text.is_none() && c.kv.is_none() {
            return Err(Error::NotFound(config_path.to_string()));
        }
        let report = {
            let b = self.board(key).await?;
            let d = b.data.lock().await;
            d.merged.clone().or_else(|| d.full.clone()).ok_or_else(|| Error::NotConnected(key.into()))?
        };
        let inv = self.map_cache.lock().await.get(&MapSide::Board { key: key.to_string() }).map(|m| m.inventory.clone());
        Ok(crate::cfg_settings::evaluate(&report, &c, inv.as_ref(), changes))
    }

    pub async fn config_diff(&self, key: &str, a: &str, b: &str) -> Result<Diff> {
        let mut req = Request::extras();
        req.configs = vec![a.to_string(), b.to_string()];
        let r = self.extras(key, req).await?;
        let ka = Self::find_config(&r, a).and_then(|c| c.kv).ok_or_else(|| Error::NotFound(a.to_string()))?;
        let kb = Self::find_config(&r, b).and_then(|c| c.kv).ok_or_else(|| Error::NotFound(b.to_string()))?;
        Ok(cfg::diff(&ka, &kb))
    }

    pub async fn tail_log(&self, key: &str, path: &str, lines: u32) -> Result<LogTail> {
        let mut req = Request::extras();
        req.logs = vec![path.to_string()];
        req.log_lines = lines.clamp(10, 5000);
        let r = self.extras(key, req).await?;
        r.logs.and_then(|l| l.into_iter().find(|x| x.path == path)).ok_or_else(|| Error::NotFound(path.to_string()))
    }

    // ─────────────────────────── recordings and HIL ───────────────────────────

    async fn serial_of(&self, b: &Board) -> String {
        let d = b.data.lock().await;
        d.merged.as_ref().and_then(|m| m.identity.as_ref()).and_then(|i| i.serial.clone()).unwrap_or_else(|| b.key.clone())
    }

    /// The board's recordings with what is known of each (analysis, verdict), and the one to prefer.
    pub async fn recordings(&self, key: &str) -> Result<Vec<RecordingRoot>> {
        let b = self.board(key).await?;
        let serial = self.serial_of(&b).await;
        let (runs, seeded) = {
            let d = b.data.lock().await;
            let m = d.merged.as_ref().ok_or_else(|| Error::NotConnected(key.into()))?;
            (m.runs.clone().unwrap_or_default(), m.analysis.clone().unwrap_or_default())
        };
        let mut cache = self.analyses.lock().await.get(&serial).cloned().unwrap_or_default();
        // a probe that carried analyses (the demo boards) seeds the cache
        for e in runs.iter().flat_map(|r| r.runs.iter()) {
            if let Some(a) = seeded.iter().find(|a| a.path == e.path) {
                cache.entry(recordings::signature(e)).or_insert_with(|| a.clone());
            }
        }
        Ok(recordings::views(&runs, &cache))
    }

    /// Read one recording's rows on the board (a few seconds) and remember what they say.
    pub async fn analyze_recording(&self, key: &str, path: &str) -> Result<Vec<RecordingRoot>> {
        let b = self.board(key).await?;
        let serial = self.serial_of(&b).await;
        let sig = {
            let d = b.data.lock().await;
            let m = d.merged.as_ref().ok_or_else(|| Error::NotConnected(key.into()))?;
            m.runs.iter().flatten().flat_map(|r| r.runs.iter()).find(|e| e.path == path).map(recordings::signature)
        }
        .ok_or_else(|| Error::NotFound(path.to_string()))?;
        let mut req = Request::extras();
        req.analyze_runs = vec![path.to_string()];
        req.budget_s = 120.0;
        let r = self.extras(key, req).await?;
        let a = r.analysis.unwrap_or_default().into_iter().find(|a| a.path == path).ok_or_else(|| Error::NotFound(path.to_string()))?;
        self.analyses.lock().await.entry(serial).or_default().insert(sig, a);
        self.recordings(key).await
    }

    /// What a HIL on `recording` needs to know first: the configs it can be made from and whether the
    /// board holds the map and DEM under the recording's track.
    pub async fn hil_preflight(&self, key: &str, recording: &str) -> Result<HilPreflight> {
        let b = self.board(key).await?;
        let full = b.data.lock().await.merged.clone().ok_or_else(|| Error::NotConnected(key.into()))?;
        let mut pre = preflight_base(&full);
        if let Some(t) = pre.tiles_root.clone() {
            if matches!(&*b.link.lock().await, Link::Demo(_)) {
                pre.coverage = full.coverage.iter().flatten().find(|c| c.path == recording).cloned();
            } else {
                let mut req = Request::extras();
                req.coverage = vec![recording.to_string()];
                req.tiles_root = t;
                req.dem_path = pre.dem_path.clone().unwrap_or_default();
                req.budget_s = 60.0;
                pre.coverage = self.extras(key, req).await.ok().and_then(|r| r.coverage).and_then(|c| c.into_iter().find(|x| x.path == recording));
            }
        }
        Ok(pre)
    }

    /// After a HIL was prepared: wait for BASIR to come up on the new config and say what it reports.
    pub async fn verify_hil(&self, key: &str, config_path: &str, wait: Duration) -> Result<HilVerification> {
        let b = self.board(key).await?;
        if matches!(&*b.link.lock().await, Link::Demo(_)) {
            let c = |id: &'static str, st: State| readiness::check(id, st, serde_json::json!({}));
            return Ok(HilVerification {
                ok: true,
                checks: vec![c("service_running", State::Ok), c("config_loaded", State::Ok), c("dataset_loaded", State::Ok), c("no_errors", State::Ok), c("mohajer_waiting", State::Warn)],
            });
        }
        let deadline = Instant::now() + wait;
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let snap = self.refresh_board(&b, false).await?;
            self.events.snapshot(key, &snap);
            let r = &snap.report;
            let unit = r.unit(derive::SERVICE);
            let up = unit.map(|u| u.is_active() && u.main_pid > 0).unwrap_or(false);
            let rt = r.runtime.as_ref();
            let loaded = rt.and_then(|x| x.config.as_deref()) == Some(config_path);
            let frames = rt.and_then(|x| x.frames_loaded);
            let errors = rt.map(|x| x.errors).unwrap_or(0);
            let done = up && loaded && frames.is_some();
            if done || errors > 0 || Instant::now() >= deadline {
                let pkts = rt.and_then(|x| x.mohajer_pkts).unwrap_or(0);
                let checks = vec![
                    readiness::check("service_running", if up { State::Ok } else { State::Fail }, serde_json::json!({"restarts": unit.map(|u| u.restarts)})),
                    readiness::check("config_loaded", if loaded { State::Ok } else { State::Fail }, serde_json::json!({"loaded": rt.and_then(|x| x.config.clone()), "wanted": config_path})),
                    readiness::check("dataset_loaded", if frames.is_some() { State::Ok } else { State::Fail }, serde_json::json!({"frames": frames})),
                    readiness::check("no_errors", if errors == 0 { State::Ok } else { State::Fail }, serde_json::json!({"errors": errors, "last": rt.and_then(|x| x.last_error.clone())})),
                    readiness::check("mohajer_waiting", if pkts > 0 { State::Ok } else { State::Warn }, serde_json::json!({"packets": pkts})),
                ];
                let ok = checks.iter().take(4).all(|c| c.state == State::Ok);
                return Ok(HilVerification { ok, checks });
            }
        }
    }

    pub async fn analyze_runs(&self, key: &str, paths: Vec<String>) -> Result<Vec<RunAnalysis>> {
        let mut req = Request::extras();
        req.analyze_runs = paths.clone();
        req.budget_s = 90.0;
        let r = self.extras(key, req).await?;
        let all = r.analysis.unwrap_or_default();
        Ok(paths
            .iter()
            .map(|p| all.iter().find(|a| &a.path == p).cloned().unwrap_or_else(|| RunAnalysis { path: p.clone(), run: p.rsplit('/').next().unwrap_or(p).to_string(), ..Default::default() }))
            .collect())
    }
}

/// The content type of a tile by its first bytes (BASIR names its JPEG tiles `.png`).
fn tile_type(b: &[u8]) -> &'static str {
    if b.starts_with(b"\x89PNG") {
        "image/png"
    } else {
        "image/jpeg"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;

    #[derive(Default)]
    struct Rec {
        snaps: StdMutex<Vec<String>>,
        events: StdMutex<Vec<String>>,
    }
    impl Events for Rec {
        fn snapshot(&self, k: &str, _s: &Snapshot) {
            self.snaps.lock().unwrap().push(k.to_string());
        }
        fn board_event(&self, e: &BoardEvent) {
            self.events.lock().unwrap().push(format!("{}:{}", e.board_key, e.state));
        }
        fn scan_progress(&self, _d: usize, _t: usize) {}
        fn live(&self, k: &str, _v: &LiveView) {
            self.events.lock().unwrap().push(format!("{k}:live"));
        }
        fn download(&self, _p: &download::Progress) {}
    }

    #[derive(Default)]
    struct Vault(StdMutex<HashMap<String, String>>);
    impl Secrets for Vault {
        fn get(&self, id: &str) -> Option<String> {
            self.0.lock().unwrap().get(id).cloned()
        }
        fn set(&self, id: &str, s: &str) -> std::result::Result<(), String> {
            self.0.lock().unwrap().insert(id.into(), s.into());
            Ok(())
        }
        fn delete(&self, id: &str) {
            self.0.lock().unwrap().remove(id);
        }
    }

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("station-svc-{}-{}", std::process::id(), fleet::new_id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[tokio::test]
    async fn demo_board_lifecycle() {
        let rec = Arc::new(Rec::default());
        let st = Station::new(tmp(), rec.clone(), Arc::new(Vault::default()));
        st.set_timing(Duration::from_millis(50), Duration::from_secs(300));
        assert!(st.list_profiles().await.iter().all(|p| !p.demo), "the installed app lists no demo boards");
        st.set_demo(true);
        let profiles = st.list_profiles().await;
        assert!(profiles.iter().any(|p| p.demo && p.profile.id == "demo-vns"));
        let r = st.connect("demo-vns", None).await.unwrap();
        assert_eq!(r.snapshot.report.identity.as_ref().unwrap().hostname.as_deref(), Some("vns"));
        let s = st.refresh("demo-vns", false).await.unwrap();
        assert!(s.health.cpu_pct.is_some(), "CPU % needs two samples");
        let c = st.read_config("demo-vns", "/home/vns/Desktop/moj/Basir_HIL_06314e5/config/serial_hil_imx_flight.cfg").await.unwrap();
        assert!(c.text.is_some() && c.kv.is_some());
        let compat = st
            .config_compat("demo-vns", &c.path, "Basir_HIL_8244240")
            .await
            .unwrap();
        assert_eq!(compat.unknown_keys, vec!["classical.mosaic_source"]);
        // the settings form of the running config, and of it with pending changes; a demo plan of them
        let form = st.config_settings("demo-vns", &c.path, &[]).await.unwrap();
        assert!(form.active && form.changes.is_empty() && form.groups.len() == 5, "{:?}", form.groups.iter().map(|g| g.id).collect::<Vec<_>>());
        assert_eq!(form.mirror_to.as_deref(), Some("serial_hil_dataset.cfg"), "the demo board has its serial HIL config");
        let ch = vec![actions::KeyChange { key: "masih.enabled".into(), value: "off".into() }, actions::KeyChange { key: "map.max_zoom".into(), value: "17".into() }];
        let form = st.config_settings("demo-vns", &c.path, &ch).await.unwrap();
        assert_eq!(form.changes, vec![actions::KeyChange { key: "masih.enabled".into(), value: "false".into() }, ch[1].clone()]);
        assert!(form.checks.iter().any(|k| k.code == "zoom_order"));
        let plan = st.plan_action("demo-vns", Action::SetConfigValues { config: c.path.clone(), changes: form.changes.clone(), restart: Some(false), sync: None }).await.unwrap();
        assert_eq!(plan.steps.len(), 2, "the flight config and its serial HIL config");
        // recordings, with the analyses the demo probe carries
        let roots = st.recordings("demo-vns").await.unwrap();
        let all: Vec<_> = roots.iter().flat_map(|r| r.items.iter()).collect();
        let flew = all.iter().find(|i| i.entry.name == "run_20260907_123456_170").unwrap();
        assert_eq!(flew.verdict.flew, Some(true));
        assert!(flew.verdict.hil_ready && flew.recommended, "the flown run is the one to replay");
        let imgs_only = all.iter().find(|i| i.entry.name.starts_with("16_")).unwrap();
        assert_eq!(imgs_only.verdict.quality, crate::recordings::Quality::ImagesOnly);
        let again = st.analyze_recording("demo-vns", &flew.entry.path).await.unwrap();
        assert!(again.iter().any(|r| r.items.iter().any(|i| i.analysis.is_some())));
        // what a HIL on the logger session needs
        let pre = st.hil_preflight("demo-vns", "/home/vns/Camera_logger/15_2023-11-21_20-57-20").await.unwrap();
        assert_eq!(pre.service_build.as_deref(), Some("Basir_HIL_06314e5"));
        assert!(pre.default_base.is_some() && pre.candidates.iter().any(|c| c.camera), "{:?}", pre.candidates);
        let v = st.verify_hil("demo-vns", "/x.cfg", Duration::from_secs(1)).await.unwrap();
        assert!(v.ok);
        st.start_live("demo-vns").await.unwrap();
        tokio::time::sleep(Duration::from_millis(1600)).await;
        // the refresh loop is running (it applies the demo's own 50 ms clamp-up to 1 s)
        assert!(!rec.snaps.lock().unwrap().is_empty(), "no snapshot pushed");
        assert!(rec.events.lock().unwrap().iter().any(|e| e == "demo-vns:live"), "no live view");
        st.stop_live("demo-vns").await;
        st.disconnect("demo-vns").await;
        assert!(rec.events.lock().unwrap().contains(&"demo-vns:closed".to_string()));
        assert!(st.snapshot("demo-vns").await.is_none());
    }

    /// A recorder that keeps the ground views of each key.
    #[derive(Default)]
    struct Views(StdMutex<Vec<(String, Option<crate::ground::GroundView>)>>);
    impl Events for Views {
        fn snapshot(&self, _k: &str, _s: &Snapshot) {}
        fn board_event(&self, _e: &BoardEvent) {}
        fn scan_progress(&self, _d: usize, _t: usize) {}
        fn live(&self, k: &str, v: &LiveView) {
            self.0.lock().unwrap().push((k.to_string(), v.ground.clone()));
        }
        fn download(&self, _p: &download::Progress) {}
    }

    #[tokio::test]
    async fn a_run_folder_on_this_computer_plays_and_stops() {
        let rec = Arc::new(Views::default());
        let st = Station::new(tmp(), rec.clone(), Arc::new(Vault::default()));
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ground/poori_desktop");
        let dir = tmp().join("run_20261108_061545");
        std::fs::create_dir_all(&dir).unwrap();
        for e in std::fs::read_dir(&src).unwrap().flatten() {
            std::fs::copy(e.path(), dir.join(e.file_name())).unwrap();
        }
        // an empty folder is refused, with a reason
        let empty = tmp();
        assert!(st.replay_open(ReplaySource::Local { path: empty.display().to_string() }).await.is_err());
        let info = st.replay_open(ReplaySource::Local { path: dir.display().to_string() }).await.unwrap();
        assert_eq!(info.name, "run_20261108_061545");
        assert!(info.frames > 500 && info.sent > 100, "{info:?}");
        let key = format!("replay:{}", info.id);
        tokio::time::sleep(Duration::from_millis(450)).await;
        st.replay_control(&info.id, crate::ground::replay::ReplayCmd::Pause).await.unwrap();
        st.replay_control(&info.id, crate::ground::replay::ReplayCmd::Seek { t: info.t0 + 60.0 }).await.unwrap();
        tokio::time::sleep(Duration::from_millis(350)).await;
        {
            let v = rec.0.lock().unwrap();
            let mine: Vec<&crate::ground::GroundView> = v.iter().filter(|x| x.0 == key).filter_map(|x| x.1.as_ref()).collect();
            assert!(mine.len() >= 3, "{} views", mine.len());
            assert!(mine[0].reset, "the first view starts the trails");
            let last = mine.last().unwrap();
            let r = last.replay.as_ref().unwrap();
            assert!(!r.playing && (r.t - (info.t0 + 60.0)).abs() < 1e-6, "{r:?}");
            assert!(last.frame.as_ref().map(|f| f.t <= r.t).unwrap_or(false));
            assert!(mine.iter().any(|g| g.reset && g.trail.len() > 100), "the seek brought the history");
        }
        st.replay_close(&info.id).await;
        tokio::time::sleep(Duration::from_millis(250)).await;
        let n = rec.0.lock().unwrap().len();
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(rec.0.lock().unwrap().len(), n, "a closed replay sends nothing more");
        assert!(st.replay_control(&info.id, crate::ground::replay::ReplayCmd::Play).await.is_err());
    }

    #[tokio::test]
    async fn profiles_keep_passwords_in_the_vault() {
        let vault = Arc::new(Vault::default());
        let dir = tmp();
        let st = Station::new(&dir, Arc::new(Rec::default()), vault.clone());
        st.set_demo(false);
        let p = st
            .save_profile(Profile { host: " 10.0.0.3 ".into(), user: "vns".into(), ..Default::default() }, Some("pw".into()))
            .await
            .unwrap();
        assert!(p.password_saved && !p.id.is_empty());
        assert_eq!(p.name, "10.0.0.3");
        assert_eq!(vault.get(&p.id).as_deref(), Some("pw"));
        let raw = std::fs::read_to_string(dir.join("boards.json")).unwrap();
        assert!(!raw.contains("\"pw\""), "a password reached the file");
        // editing without a password keeps the stored one
        let p2 = st.save_profile(Profile { name: "vns".into(), ..p.clone() }, None).await.unwrap();
        assert!(p2.password_saved);
        // no password anywhere: the UI is asked for one
        vault.delete(&p.id);
        let e = st.connect(&p.id, None).await.err().unwrap();
        assert_eq!(e.code(), "auth.need_password");
        st.delete_profile(&p.id).await.unwrap();
        assert!(st.list_profiles().await.iter().all(|v| v.profile.id != p.id));
    }
}
