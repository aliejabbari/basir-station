//! BASIR Station HIL, the field edition: the one thing an operator in the field does with a board.
//!
//! # What it does
//! It finds the board and logs in by itself, shows which dataset the board's serial-HIL config replays and whether
//! BASIR runs it, lists the datasets on the board that config can replay, and switches the config to another of
//! them and restarts BASIR. Nothing else: no other key of any config is written, no file is copied or deleted, the
//! board is never powered off, no software is installed and the board is never moved between flight and HIL.
//!
//! # Finding the board
//! The boards sit on 10.0.0.2, 10.0.0.3 or 10.0.0.4 and are cabled to this computer. Only those three addresses are
//! tried, and only out through a wired Ethernet port of this computer that has an address in 10.0.0.0/24
//! (`discovery::board_net`; never Wi-Fi). The login is `vns`: this computer's SSH agent and key files first, then
//! each candidate password. The field build carries the passwords; this crate never does (`FieldConfig`).
//!
//! # A dataset
//! A frame table with BASIR's `camera_unix` column and the images beside it, on the board (probe section
//! `hil_datasets`): a folder under `<moj>/data` with `timestamps.txt` and its images, a dataset a config names, a
//! logger session, or a BASIR run a HIL was made from (`timestamps_hil.txt` and `frames/`). It can be replayed when
//! its images are beside it and the board has a map and a DEM. The coverage of its track is shown and warned about
//! (`Dataset::warnings`), not enforced: MOHAJER replays its own navigation in a serial HIL, and a recording without
//! positions (Hadi's logger sessions) or with garbled ones must still be replayable. The map and DEM written with it
//! are the most covering (under `configs::COVER_REFUSE_PCT` of the track is warned about), else the serial-HIL
//! config's own, else the board's first. Its area
//! (Kashan, Abyek, Varamin, Hadi …) is read from its folder names.
//!
//! # The switch
//! Only the serial-HIL config is written, and in it only `SWITCH_KEYS` (`data.file`, `data.images_dir`,
//! `data.format`, `data.min_frame_index`, `data.serial_full_file`, `map.tiles_root`, `map.dem_path`): the edit is
//! refused if the file changed since it was read (md5), the old text is kept in the config archive, the board's
//! audit log gets its line (`actions::run`), and BASIR restarts with sudo (the login password, else the candidate
//! sudo takes), so a running serial HIL picks the new dataset up.
//!
//! # A board on its flight config
//! When BASIR's run script starts the flight config, or any config but the serial-HIL config, or the board is in
//! logger mode, the board is shown read-only (`FieldView::read_only`): the field edition never switches a board
//! between flight and HIL, and never edits the flight config.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::actions::{self, Action, FileText, Plan};
use crate::cfg;
use crate::configs::{self, COVER_REFUSE_PCT, DataSource};
use crate::derive::{self, SERVICE};
use crate::discovery::{self, LocalNet};
use crate::error::{Error, ErrorInfo, Result};
use crate::model::{CoverHit, HilDatasetInfo, HilDatasets, ProbeReport};
use crate::probe::Request;
use crate::ssh::{self, Credential, Target};

/// The only addresses a field board has.
pub const HOSTS: [Ipv4Addr; 3] = [Ipv4Addr::new(10, 0, 0, 2), Ipv4Addr::new(10, 0, 0, 3), Ipv4Addr::new(10, 0, 0, 4)];
/// The login user of every field board.
pub const USER: &str = "vns";
/// The keys a switch writes, all in the serial-HIL config, and no other (`configs::DATA_SOURCE_KEYS` but the live
/// camera switch, which stays off).
pub const SWITCH_KEYS: [&str; 7] = ["data.file", "data.images_dir", "data.format", "data.min_frame_index", "data.serial_full_file", "map.tiles_root", "map.dem_path"];

/// What the field edition may try: the board addresses and the passwords for them. The field build makes it with
/// `FieldConfig::field`; the rest is for tests on a loopback board.
#[derive(Clone)]
pub struct FieldConfig {
    pub hosts: Vec<Ipv4Addr>,
    pub port: u16,
    /// The candidate passwords, tried in order after the SSH keys.
    pub passwords: Vec<String>,
    /// Search and log in only out through a wired Ethernet port on 10.0.0.x (always, but in tests).
    pub wired_only: bool,
    /// The SSH keys tried first; none: this computer's agent and key files.
    pub keys: Option<Vec<Credential>>,
    /// Tests: the board's files under this folder (the probe's `--root`).
    pub root: Option<String>,
    /// Tests: sudo commands are recorded, not run.
    pub dry_sudo: bool,
}

impl FieldConfig {
    /// The field edition: 10.0.0.2–4 on port 22 through a wired 10.0.0.x port, these passwords.
    pub fn field(passwords: Vec<String>) -> FieldConfig {
        let mut seen = Vec::new();
        for p in passwords {
            if !p.is_empty() && !seen.contains(&p) {
                seen.push(p);
            }
        }
        FieldConfig { hosts: HOSTS.to_vec(), port: 22, passwords: seen, wired_only: true, keys: None, root: None, dry_sudo: false }
    }

    pub fn keys(&self) -> Vec<Credential> {
        self.keys.clone().unwrap_or_else(crate::station::key_credentials)
    }
}

impl std::fmt::Debug for FieldConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FieldConfig")
            .field("hosts", &self.hosts)
            .field("port", &self.port)
            .field("passwords", &self.passwords.len())
            .field("wired_only", &self.wired_only)
            .field("root", &self.root)
            .field("dry_sudo", &self.dry_sudo)
            .finish()
    }
}

// ─────────────────────────── finding and opening the board ───────────────────────────

/// What a search tries: the field addresses that are in 10.0.0.0/24 and not this computer's own, out through the
/// first wired link (two wired ports on 10.0.0.x would be two networks with the same addresses); none without one.
pub fn targets(hosts: &[Ipv4Addr], links: &[LocalNet]) -> Vec<(Ipv4Addr, LocalNet)> {
    let Some(first) = links.first() else { return vec![] };
    hosts.iter().copied().filter(|ip| discovery::in_board_net(*ip) && !links.iter().any(|l| l.addr == *ip)).map(|ip| (ip, first.clone())).collect()
}

/// `agent`, `key` or `password`: how a login went in.
pub fn auth_name(c: &Credential) -> &'static str {
    match c {
        Credential::Agent => "agent",
        Credential::KeyFile { .. } => "key",
        Credential::Password(_) => "password",
    }
}

pub fn login_options() -> ssh::Options {
    ssh::Options { connect_timeout: Duration::from_secs(4), auth_timeout: Duration::from_secs(8), keepalive: Duration::from_secs(5) }
}

/// Log in as `vns` at `ip`: each of `keys`, then each password, one connection each, out through `via`. A
/// network failure ends it at once; a refused key or password goes on to the next.
pub async fn login(ip: Ipv4Addr, port: u16, via: Option<&LocalNet>, keys: &[Credential], passwords: &[String], opts: &ssh::Options) -> Result<(ssh::Session, Credential)> {
    let target = Target { host: ip.to_string(), port, user: USER.into() };
    let mut tries: Vec<Credential> = keys.to_vec();
    tries.extend(passwords.iter().filter(|p| !p.is_empty()).map(|p| Credential::Password(p.clone())));
    if tries.is_empty() {
        return Err(Error::Coded("field.no_credentials", "no SSH key on this computer and no candidate password in this build".into()));
    }
    for cred in &tries {
        let r = match via {
            Some(l) => match discovery::connect_from(Some(l), SocketAddr::from((ip, port)), opts.connect_timeout).await {
                Some(stream) => ssh::Session::connect_on(stream, &target, cred, opts).await,
                None => Err(Error::Timeout { what: "connect".into(), addr: target.addr() }),
            },
            None => ssh::Session::connect(&target, cred, opts).await,
        };
        match r {
            Ok(s) => return Ok((s, cred.clone())),
            Err(e @ (Error::Refused { .. } | Error::Unreachable { .. } | Error::Network { .. })) => return Err(e),
            Err(Error::Timeout { what, addr }) if what == "connect" => return Err(Error::Timeout { what, addr }),
            // a key or password the board refuses, an agent without keys, an unreadable key file: the next one
            Err(e) => tracing::debug!(ip = %ip, how = auth_name(cred), "login: {e}"),
        }
    }
    Err(Error::Coded("field.login_refused", format!("{ip}: neither this computer's SSH keys nor any of the {} candidate passwords open it as {USER}", passwords.len())))
}

/// The board's hostname, serial and model, read after the login.
pub async fn identify(s: &ssh::Session) -> (Option<String>, Option<String>, Option<String>) {
    let out = s.exec(crate::station::IDENTIFY, None, Duration::from_secs(8)).await;
    let (model, hostname, serial) = crate::station::parse_identify(&out.map(|o| o.stdout_text()).unwrap_or_default());
    (hostname, serial, model)
}

/// A board a search found, or the board the field edition is connected to.
#[derive(Debug, Clone, Serialize, Default)]
pub struct FieldBoard {
    pub ip: String,
    pub port: u16,
    pub hostname: Option<String>,
    pub serial: Option<String>,
    pub model: Option<String>,
    /// How it was opened: `agent`, `key` or `password`; none: it was not.
    pub auth: Option<&'static str>,
    /// Why it was not opened.
    pub error: Option<ErrorInfo>,
}

// ─────────────────────────── areas ───────────────────────────

/// An area a dataset flew over, read from its folder names.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Area {
    pub key: String,
    /// As the folders write it (Kashan).
    pub en: String,
    /// Its Persian name when the field knows it.
    pub fa: Option<String>,
}

/// The areas the field flies, as their folders name them.
const AREAS: &[(&str, &str, &str)] = &[("kashan", "Kashan", "کاشان"), ("abyek", "Abyek", "آبیک"), ("varamin", "Varamin", "ورامین"), ("hadi", "Hadi", "هادی")];

/// Words of BASIR's folder names that never name an area.
const NOT_AN_AREA: &[&str] = &[
    "home", "vns", "desktop", "moj", "data", "map", "maps", "tile", "tiles", "sattlite", "satellite", "merged", "all", "dem", "run", "runs", "outputs", "output",
    "important", "temp", "tmp", "camera", "logger", "hil", "serial", "dataset", "datasets", "timestamps", "txt", "frames", "frame", "poori", "mohajer",
    "flight", "flights", "test", "tests", "rebased", "basir", "new", "old", "imx", "rgb", "gps", "nav", "session", "record", "recording", "recordings", "png",
    "jpg", "tif", "tiff", "full", "part", "copy", "backup", "station",
];

fn words(s: &str) -> impl Iterator<Item = String> + '_ {
    s.split(|c: char| !c.is_ascii_alphabetic()).filter(|w| !w.is_empty()).map(|w| w.to_ascii_lowercase())
}

fn known(w: &str) -> Option<Area> {
    AREAS.iter().find(|(k, _, _)| *k == w).map(|(k, en, fa)| Area { key: k.to_string(), en: en.to_string(), fa: Some(fa.to_string()) })
}

/// The area of a dataset: a known area named by its own folder, the folders above it, its images' folder or its
/// map's folder, in that order; else the first other word of its own folder's name (`Qom_1`: Qom); else none
/// (a logger session's `15_2023-11-21_20-57-20`).
pub fn area_of(folder: &str, images_dir: &str, map_root: Option<&str>) -> Option<Area> {
    let parts = |p: &str| p.trim_end_matches('/').rsplit('/').map(String::from).collect::<Vec<_>>();
    let mut order: Vec<String> = parts(folder);
    order.extend(parts(images_dir));
    if let Some(m) = map_root {
        order.extend(parts(m).into_iter().take(1));
    }
    for part in &order {
        for w in words(part) {
            if let Some(a) = known(&w) {
                return Some(a);
            }
        }
    }
    let own = folder.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    words(own).find(|w| w.len() >= 3 && !NOT_AN_AREA.contains(&w.as_str())).map(|w| {
        let en: String = w.chars().take(1).flat_map(|c| c.to_uppercase()).chain(w.chars().skip(1)).collect();
        Area { key: w, en, fa: None }
    })
}

// ─────────────────────────── datasets ───────────────────────────

/// A dataset on the board, as the operator chooses it.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Dataset {
    /// Its frame table (`data.file`): what a switch names.
    pub id: String,
    /// The folder of its frame table (Kashan_2, 15_2023-11-21_20-57-20, run_…).
    pub name: String,
    /// `data`, `config`, `logger` or `basir_run` (`model::HilDatasetInfo::kind`).
    pub kind: String,
    pub area: Option<Area>,
    pub data_file: String,
    pub images_dir: String,
    /// Rows of its frame table.
    pub frames: u64,
    pub images: u64,
    pub duration_s: Option<f64>,
    /// The map and DEM a switch writes with it: the most covering of the board's.
    pub tiles_root: Option<String>,
    pub dem_path: Option<String>,
    pub map_pct: Option<f64>,
    pub dem_pct: Option<f64>,
    /// `data.format` and `data.min_frame_index` it is read with.
    pub format: String,
    pub min_frame_index: String,
    pub serial_full_file: Option<String>,
    /// Why it cannot be replayed (`unchecked`, `unreadable`, `format`, `no_frames`, `no_images`, `no_map`: the board
    /// has no map at all, `no_dem`: no DEM at all, `unusual_path`); empty: it can.
    pub problems: Vec<&'static str>,
    pub usable: bool,
    /// What it is replayed despite (`no_track`, `no_map`, `map_partial`, `no_dem`, `dem_partial`): the coverage of
    /// its track was not measured or is short, and the map and DEM written with it are the most covering, else the
    /// serial-HIL config's own, else the board's first.
    pub warnings: Vec<&'static str>,
    /// The serial-HIL config names it now.
    pub current: bool,
}

/// What the serial-HIL config names now.
#[derive(Debug, Clone, Default)]
struct Named {
    file: Option<String>,
    tiles: Option<String>,
    dem: Option<String>,
}

fn named(r: &ProbeReport) -> Named {
    let kv = configs::board_roles(r).and_then(|x| x.hil).and_then(|h| configs::summary(r, &h.path).and_then(configs::kv_of));
    let g = |k: &str| kv.as_ref().and_then(|kv| kv.get(k)).map(|v| v.trim().trim_end_matches('/').to_string()).filter(|v| !v.is_empty());
    Named { file: g("data.file"), tiles: g("map.tiles_root"), dem: g("map.dem_path") }
}

fn pct(c: &CoverHit) -> f64 {
    if c.points > 0 { 100.0 * c.hit as f64 / c.points as f64 } else { 0.0 }
}

/// The most covering of `list`; on a tie the one the serial-HIL config has now, then the shortest path.
fn best<'a>(list: &'a [CoverHit], now: Option<&str>) -> Option<(&'a CoverHit, f64)> {
    let top = list.iter().map(pct).fold(None, |m: Option<f64>, x| Some(m.map_or(x, |m| m.max(x))))?;
    list.iter().filter(|c| (pct(c) - top).abs() < 1e-9).min_by_key(|c| (Some(c.path.as_str()) != now, c.path.len(), c.path.clone())).map(|c| (c, top))
}

/// `data.format` and `data.min_frame_index` of a dataset: a config's own when a config names it (the serial-HIL
/// config first, then the flight config, then any), else the recording's (`new`, `0`), as the serial-HIL generation
/// writes them for a recording.
fn read_with(r: &ProbeReport, file: &str) -> (String, String) {
    let roles = configs::board_roles(r);
    let first: Vec<String> = roles.iter().flat_map(|x| [x.hil.as_ref().map(|p| p.path.clone()), x.flight.as_ref().map(|p| p.path.clone())]).flatten().collect();
    let all = r.builds().iter().flat_map(|b| b.configs.iter());
    let mut cands: Vec<&crate::model::ConfigSummary> = first.iter().filter_map(|p| configs::summary(r, p)).collect();
    cands.extend(all);
    for c in cands {
        if let Some(kv) = configs::kv_of(c) {
            if kv.get("data.file").map(|v| v.trim()) == Some(file) {
                let g = |k: &str, d: &str| kv.get(k).map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).unwrap_or_else(|| d.to_string());
                return (g("data.format", "new"), g("data.min_frame_index", "0"));
            }
        }
    }
    ("new".into(), "0".into())
}

/// The map and DEM for a recording without positions, whose coverage cannot be measured: the ones the serial-HIL
/// config has now when the board still has them, else the board's first.
fn fallback(h: &HilDatasets, now: &Named) -> (Option<String>, Option<String>) {
    let tiles = now.tiles.clone().filter(|t| h.maps.iter().any(|m| &m.root == t)).or_else(|| h.maps.first().map(|m| m.root.clone()));
    let dem = now.dem.clone().filter(|t| h.dems.iter().any(|m| &m.path == t)).or_else(|| h.dems.first().map(|m| m.path.clone()));
    (tiles, dem)
}

fn judge(r: &ProbeReport, d: &HilDatasetInfo, now: &Named, h: &HilDatasets) -> Dataset {
    let map = best(&d.maps, now.tiles.as_deref());
    let dem = best(&d.dems, now.dem.as_deref());
    // MOHAJER replays its own navigation in a serial HIL, so the map's coverage of a recording's track is told, not
    // enforced: a recording without positions, or whose positions MOHAJER garbled (Hadi Test1: Australia), is still
    // replayed, with the most covering map and DEM, else the serial-HIL config's own, else the board's first
    let (fb_tiles, fb_dem) = fallback(h, now);
    let tiles = map.map(|m| m.0.path.clone()).or(fb_tiles);
    let dem_p = dem.map(|m| m.0.path.clone()).or(fb_dem);
    let mut problems: Vec<&'static str> = Vec::new();
    let mut warnings: Vec<&'static str> = Vec::new();
    match d.error.as_deref() {
        Some("budget") => problems.push("unchecked"),
        Some(_) if d.rows == 0 => problems.push("unreadable"),
        _ => {}
    }
    if problems.is_empty() {
        if d.columns.as_deref() != Some("logger") {
            problems.push("format");
        }
        if d.rows == 0 {
            problems.push("no_frames");
        }
        if d.images == 0 {
            problems.push("no_images");
        }
        if tiles.is_none() {
            problems.push("no_map");
        }
        if dem_p.is_none() {
            problems.push("no_dem");
        }
        if !d.has_position {
            warnings.push("no_track");
        } else {
            match map {
                None => warnings.push("no_map"),
                Some((_, p)) if p < COVER_REFUSE_PCT => warnings.push("map_partial"),
                _ => {}
            }
            match dem {
                None => warnings.push("no_dem"),
                Some((_, p)) if p < COVER_REFUSE_PCT => warnings.push("dem_partial"),
                _ => {}
            }
        }
        let paths = [Some(d.file.as_str()), Some(d.images_dir.as_str()), tiles.as_deref(), dem_p.as_deref()];
        if paths.iter().flatten().any(|p| actions::safe_path(p).is_err()) {
            problems.push("unusual_path");
        }
    }
    let folder = d.file.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("");
    let (format, min_frame_index) = read_with(r, &d.file);
    let name = match d.file.rsplit('/').next() {
        Some("timestamps.txt") | Some("timestamps_hil.txt") | None => d.name.clone(),
        Some(f) => format!("{}/{f}", d.name),
    };
    Dataset {
        id: d.file.clone(),
        name,
        kind: d.kind.clone(),
        area: area_of(folder, &d.images_dir, map.map(|m| m.0.path.as_str())),
        data_file: d.file.clone(),
        images_dir: d.images_dir.clone(),
        frames: d.rows,
        images: d.images,
        duration_s: match (d.t0, d.t1) {
            (Some(a), Some(b)) if b >= a => Some(b - a),
            _ => None,
        },
        tiles_root: tiles,
        dem_path: dem_p,
        warnings,
        map_pct: map.map(|m| (m.1 * 10.0).round() / 10.0),
        dem_pct: dem.map(|m| (m.1 * 10.0).round() / 10.0),
        format,
        min_frame_index,
        serial_full_file: d.serial_full_file.clone(),
        usable: problems.is_empty(),
        problems,
        current: now.file.as_deref() == Some(d.file.trim_end_matches('/')),
    }
}

/// The board's datasets as the operator sees them (`h`, from the probe's `hil_datasets`), judged against the board
/// (`r`, for the serial-HIL config's keys): the replayable ones first, each group by area and name.
pub fn datasets_of(r: &ProbeReport, h: &HilDatasets) -> Vec<Dataset> {
    let now = named(r);
    let mut v: Vec<Dataset> = h.datasets.iter().map(|d| judge(r, d, &now, h)).collect();
    v.sort_by(|a, b| {
        (!a.usable, a.area.as_ref().map(|x| x.en.clone()).unwrap_or_else(|| "~".into()), a.name.clone()).cmp(&(!b.usable, b.area.as_ref().map(|x| x.en.clone()).unwrap_or_else(|| "~".into()), b.name.clone()))
    });
    v
}

/// `datasets_of` with the report's own `hil_datasets`.
pub fn datasets(r: &ProbeReport) -> Vec<Dataset> {
    r.hil_datasets.as_ref().map(|h| datasets_of(r, h)).unwrap_or_default()
}

// ─────────────────────────── what the board runs ───────────────────────────

/// What BASIR's run script starts.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// The serial-HIL config: the one function is offered.
    SerialHil,
    /// The flight config (the live camera): shown read-only.
    Flight,
    /// Another config: shown read-only.
    Other,
    /// The board records with the camera logger instead of running BASIR: shown read-only.
    Logger,
    /// No BASIR service, or no build of it.
    NoBasir,
}

/// What the run script starts, and why the board is read-only (`no_basir`, `logger`, `no_hil_config`,
/// `hil_camera_on`, `flight_active`, `other_config`; none: the switch is offered).
pub fn mode(r: &ProbeReport) -> (Mode, Option<&'static str>) {
    if !r.unit(SERVICE).is_some_and(|u| u.installed()) {
        return (Mode::NoBasir, Some("no_basir"));
    }
    if derive::board_mode(r) == "logger" {
        return (Mode::Logger, Some("logger"));
    }
    let Some(roles) = configs::board_roles(r) else { return (Mode::NoBasir, Some("no_basir")) };
    let run = derive::active_build(r).and_then(|a| a.config_real);
    let Some(hil) = roles.hil.as_ref() else {
        let m = if run.is_some() && run == roles.flight.as_ref().map(|f| f.path.clone()) { Mode::Flight } else { Mode::Other };
        return (m, Some("no_hil_config"));
    };
    if run.as_deref() == Some(hil.path.as_str()) {
        let camera = configs::summary(r, &hil.path).map(|c| c.camera_mode()).unwrap_or(false);
        return (Mode::SerialHil, camera.then_some("hil_camera_on"));
    }
    if run.is_some() && run == roles.flight.as_ref().map(|f| f.path.clone()) {
        return (Mode::Flight, Some("flight_active"));
    }
    (Mode::Other, Some("other_config"))
}

/// BASIR's start on the board's clock: its main process's start after boot, from the board's clock and uptime.
fn started_unix(r: &ProbeReport) -> Option<f64> {
    let pid = r.unit(SERVICE)?.main_pid;
    if pid <= 0 {
        return None;
    }
    let p = r.processes.as_ref()?.watched.iter().find(|p| p.pid == pid)?;
    let id = r.identity.as_ref()?;
    Some(id.time_unix? - id.uptime_s? + p.start_s)
}

/// The serial-HIL config BASIR replays now, and the dataset of the list it names.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Current {
    pub data_file: Option<String>,
    pub images_dir: Option<String>,
    pub tiles_root: Option<String>,
    pub dem_path: Option<String>,
    pub name: Option<String>,
    pub area: Option<Area>,
    pub frames: Option<u64>,
    pub duration_s: Option<f64>,
    /// The dataset of the list it is (`Dataset::id`); none: not one the board's list holds.
    pub dataset: Option<String>,
}

/// The connected board, as the field edition shows it.
#[derive(Debug, Clone, Serialize)]
pub struct FieldView {
    pub board: FieldBoard,
    /// `connected`, `lost` or `reconnecting`.
    pub link: &'static str,
    /// The build the service runs.
    pub build: Option<String>,
    pub mode: Mode,
    /// Why nothing can be switched on this board (`mode`); none: the switch is offered.
    pub read_only: Option<&'static str>,
    pub service_active: bool,
    /// The config BASIR's run script starts (its file name).
    pub running_config: Option<String>,
    pub hil_config: Option<String>,
    pub flight_config: Option<String>,
    pub current: Option<Current>,
    /// BASIR runs the serial-HIL config, its dataset loaded, started after the config was last written.
    pub basir_runs_it: bool,
    pub frames_loaded: Option<u64>,
    /// The serial-HIL config was written after BASIR started: a restart applies it.
    pub restart_pending: bool,
    /// MOHAJER is sending to the BASIR that runs now: a restart interrupts a HIL in progress.
    pub mohajer_live: bool,
    pub datasets: Vec<Dataset>,
    /// The board's datasets are being read now.
    pub datasets_loading: bool,
    pub datasets_error: Option<ErrorInfo>,
    /// A switch is running.
    pub switching: bool,
}

fn leaf(p: &str) -> String {
    p.rsplit('/').next().unwrap_or(p).to_string()
}

/// The view of the board in `r` (the latest probe) with the datasets read on it (`h`).
pub fn view(r: &ProbeReport, h: Option<&HilDatasets>, mut board: FieldBoard, link: &'static str) -> FieldView {
    if let Some(id) = r.identity.as_ref() {
        board.hostname = id.hostname.clone().or(board.hostname);
        board.serial = id.serial.clone().or(board.serial);
        board.model = id.model.clone().or(board.model);
    }
    let (mode, read_only) = mode(r);
    let roles = configs::board_roles(r);
    let active = derive::active_build(r);
    let unit = r.unit(SERVICE);
    let service_active = unit.is_some_and(|u| u.is_active());
    let datasets = h.map(|h| datasets_of(r, h)).unwrap_or_default();
    let hil = roles.as_ref().and_then(|x| x.hil.clone());
    let hil_cfg = hil.as_ref().and_then(|p| configs::summary(r, &p.path));
    let kv = hil_cfg.and_then(configs::kv_of);
    let g = |k: &str| kv.as_ref().and_then(|kv| kv.get(k)).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let current = hil.as_ref().map(|_| {
        let file = g("data.file");
        let images = g("data.images_dir");
        let tiles = g("map.tiles_root");
        let listed = file.as_deref().and_then(|f| datasets.iter().find(|d| d.id == f));
        let folder = file.as_deref().and_then(|f| f.rsplit_once('/').map(|(d, _)| d.to_string())).unwrap_or_default();
        Current {
            name: listed.map(|d| d.name.clone()).or_else(|| (!folder.is_empty()).then(|| leaf(&folder))),
            area: listed.and_then(|d| d.area.clone()).or_else(|| area_of(&folder, images.as_deref().unwrap_or(""), tiles.as_deref())),
            frames: listed.map(|d| d.frames),
            duration_s: listed.and_then(|d| d.duration_s),
            dataset: listed.map(|d| d.id.clone()),
            data_file: file,
            images_dir: images,
            tiles_root: tiles,
            dem_path: g("map.dem_path"),
        }
    });
    let rt = r.runtime.as_ref();
    let loaded_cfg = rt.and_then(|x| x.config.as_deref()).map(|c| derive::resolve_alias(c, r.builds()));
    let restart_pending = match (started_unix(r), hil_cfg.and_then(|c| c.mtime)) {
        (Some(s), Some(m)) => m as f64 > s + 2.0,
        _ => false,
    };
    let runs_hil = mode == Mode::SerialHil && service_active && unit.map(|u| u.main_pid > 0).unwrap_or(false) && loaded_cfg.is_some() && loaded_cfg == hil.as_ref().map(|h| h.path.clone());
    FieldView {
        board,
        link,
        build: roles.as_ref().map(|x| x.build.clone()),
        mode,
        read_only,
        service_active,
        running_config: active.as_ref().and_then(|a| a.config_name.clone()),
        hil_config: hil.as_ref().map(|p| p.path.clone()),
        flight_config: roles.as_ref().and_then(|x| x.flight.as_ref()).map(|p| p.path.clone()),
        current,
        basir_runs_it: runs_hil && rt.and_then(|x| x.frames_loaded).is_some() && !restart_pending,
        frames_loaded: if runs_hil { rt.and_then(|x| x.frames_loaded) } else { None },
        restart_pending,
        mohajer_live: service_active && rt.and_then(|x| x.mohajer_pkts).unwrap_or(0) > 0,
        datasets,
        datasets_loading: false,
        datasets_error: None,
        switching: false,
    }
}

// ─────────────────────────── the switch ───────────────────────────

/// What the operator chose: a dataset of the list, with the map and DEM the list showed for it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SwitchRequest {
    pub data_file: String,
    pub tiles_root: Option<String>,
    pub dem_path: Option<String>,
}

/// The fresh look a switch plans from: the service, BASIR's runtime, the builds and their configs, the serial-HIL
/// config's text with its md5, the chosen dataset measured again with its maps and DEMs, and its four paths
/// (`--stat`, for `configs::check_source`).
pub fn switch_lookup(prev: &ProbeReport, req: &SwitchRequest, listed: Option<&Dataset>, root: Option<String>) -> Request {
    let mut q = Request::extras();
    q.sections = ["identity", "services", "processes", "runtime", "builds", "data", "runs", "hil_datasets"].iter().map(|s| s.to_string()).collect();
    q.files = configs::board_roles(prev).and_then(|x| x.hil).map(|h| vec![h.path]).unwrap_or_default();
    q.hil_datasets = vec![req.data_file.trim().to_string()];
    let mut stats = vec![req.data_file.trim().to_string()];
    if let Some(d) = listed {
        stats.push(d.images_dir.clone());
    }
    stats.extend(req.tiles_root.clone().or_else(|| listed.and_then(|d| d.tiles_root.clone())));
    stats.extend(req.dem_path.clone().or_else(|| listed.and_then(|d| d.dem_path.clone())));
    q.stats = stats.into_iter().filter(|s| s.starts_with('/')).collect();
    q.root = root;
    q.budget_s = 60.0;
    q
}

/// Plan the switch (`Action::SwitchHilDataset`): every check again on the fresh look, then the one edit and the
/// restart. Refused on a read-only board, for a dataset that is not on the list or cannot be replayed, when the
/// list's map or DEM is no longer the board's answer, and for the dataset the config names already.
pub(crate) fn plan_switch(r: &ProbeReport, p: &mut Plan, req: &SwitchRequest, files: &[FileText]) -> Result<()> {
    let (mode, read_only) = mode(r);
    if let Some(why) = read_only {
        return Err(Error::Coded("field.read_only", format!("the board is read-only here ({why}): BASIR's run script starts {}", match mode {
            Mode::Flight => "the flight config",
            Mode::SerialHil => "the serial-HIL config, with the live camera on",
            Mode::Logger => "nothing (the camera logger records)",
            _ => "another config",
        })));
    }
    let roles = configs::board_roles(r).ok_or_else(|| Error::NotFound("the service's build".into()))?;
    let hil = roles.hil.clone().ok_or_else(|| Error::NotFound("the serial-HIL config".into()))?;
    let f = actions::file(files, &hil.path)?;
    let text = f.text.clone().ok_or_else(|| Error::NotFound(format!("{} (its text)", hil.path)))?;
    if f.md5.as_deref().unwrap_or("").is_empty() {
        return Err(Error::Other(format!("{}: no md5 to check the file against", hil.path)));
    }
    let want = req.data_file.trim().trim_end_matches('/');
    let ds = datasets(r).into_iter().find(|d| d.id == want).ok_or_else(|| Error::Coded("field.dataset_unknown", format!("{want} is not a dataset the board listed")))?;
    if !ds.usable {
        return Err(Error::Coded("field.dataset_unusable", format!("{}: {}", ds.name, ds.problems.join(", "))));
    }
    let (tiles, dem) = (ds.tiles_root.clone().unwrap_or_default(), ds.dem_path.clone().unwrap_or_default());
    let same = |asked: &Option<String>, now: &str| asked.as_deref().map(|a| a.trim().trim_end_matches('/') == now).unwrap_or(true);
    if !same(&req.tiles_root, &tiles) || !same(&req.dem_path, &dem) {
        return Err(Error::Coded("field.board_changed", format!("the map or DEM under {} is not the one the list showed; read the list again", ds.name)));
    }
    // every path on the board now, as the serial-HIL generation checks them
    let src = DataSource { data_file: ds.data_file.clone(), images_dir: ds.images_dir.clone(), tiles_root: tiles.clone(), dem_path: dem.clone(), format: None, min_frame_index: None };
    let (missing, unknown) = configs::check_source(r, &src);
    if !missing.is_empty() {
        return Err(Error::Other(format!("not on the board: {}", missing.join(", "))));
    }
    if !unknown.is_empty() {
        return Err(Error::Other(format!("the board did not answer for: {}", unknown.join(", "))));
    }
    let old = cfg::parse(&text).kv;
    let mut values: Vec<(&str, String)> = vec![
        ("data.file", ds.data_file.clone()),
        ("data.images_dir", ds.images_dir.clone()),
        ("data.format", ds.format.clone()),
        ("data.min_frame_index", ds.min_frame_index.clone()),
        ("map.tiles_root", tiles.clone()),
        ("map.dem_path", dem.clone()),
    ];
    // the MOHAJER serial log stays a key of the config only if it is one: the new dataset's, or none (empty)
    if old.contains_key("data.serial_full_file") {
        values.push(("data.serial_full_file", ds.serial_full_file.clone().unwrap_or_default()));
    }
    let mut new_text = text.clone();
    for (k, v) in &values {
        let v = crate::cfg_settings::validate_value(k, v).map_err(|e| Error::Other(format!("{k}: {} ({v})", e.code)))?;
        if !v.is_empty() && (k.ends_with("file") || k.ends_with("dir") || k.ends_with("root") || k.ends_with("path")) {
            actions::safe_path(&v)?;
        }
        if v.contains(['#', ';', '\n', '\r']) {
            return Err(Error::Other(format!("{k}: a value cannot hold # ; or a line break")));
        }
        let (section, key) = k.rsplit_once('.').unwrap_or(("data", k));
        new_text = cfg::set_value(&new_text, section, key, &v);
    }
    let new = cfg::parse(&new_text).kv;
    let changed: Vec<String> = old.keys().chain(new.keys()).filter(|k| old.get(*k).map(|v| v.trim()) != new.get(*k).map(|v| v.trim())).cloned().collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    if let Some(k) = changed.iter().find(|k| !SWITCH_KEYS.contains(&k.as_str())) {
        return Err(Error::Other(format!("refusing a switch that would change {k}: only the data-source keys may change")));
    }
    if changed.is_empty() {
        return Err(Error::Coded("field.already", format!("{} is the dataset the serial-HIL config names already", ds.name)));
    }
    let from = old.get("data.file").map(|v| v.trim().to_string());
    p.steps.push(actions::edit(&hil.path, f, new_text));
    p.steps.extend(actions::restart_steps(&[SERVICE]));
    p.notes.push(actions::note(
        "field.switch",
        json!({"config": hil.name, "from": from, "to": ds.data_file, "name": ds.name, "area": ds.area.as_ref().map(|a| a.en.clone()), "tiles_root": tiles, "dem_path": dem, "keys": changed}),
    ));
    let live = r.unit(SERVICE).is_some_and(|u| u.is_active()) && r.runtime.as_ref().and_then(|x| x.mohajer_pkts).unwrap_or(0) > 0;
    if live {
        p.notes.push(actions::note("hil.mohajer_live", json!({})));
    }
    p.action = Action::SwitchHilDataset { data_file: ds.data_file.clone(), images_dir: Some(ds.images_dir.clone()), tiles_root: Some(tiles), dem_path: Some(dem) };
    Ok(())
}

/// The keys one config text has with other values than another's (both parsed).
pub fn changed_keys(before: &str, after: &str) -> Vec<String> {
    let (a, b): (BTreeMap<String, String>, BTreeMap<String, String>) = (cfg::parse(before).kv, cfg::parse(after).kv);
    let mut v: Vec<String> = a.keys().chain(b.keys()).filter(|k| a.get(*k).map(|x| x.trim()) != b.get(*k).map(|x| x.trim())).cloned().collect();
    v.sort();
    v.dedup();
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::HilDatasetInfo;

    #[test]
    fn a_search_tries_the_three_field_addresses_through_the_wired_port_only() {
        let lan = LocalNet { iface: "enp0s31f6".into(), addr: Ipv4Addr::new(10, 0, 0, 1), prefix: 24 };
        let t = targets(&HOSTS, std::slice::from_ref(&lan));
        assert_eq!(t.iter().map(|(ip, _)| ip.to_string()).collect::<Vec<_>>(), vec!["10.0.0.2", "10.0.0.3", "10.0.0.4"]);
        assert!(t.iter().all(|(_, l)| l.iface == "enp0s31f6"));
        // this computer on 10.0.0.3 itself: that one is not tried
        let me3 = LocalNet { addr: Ipv4Addr::new(10, 0, 0, 3), ..lan.clone() };
        assert_eq!(targets(&HOSTS, &[me3]).len(), 2);
        // no wired port on 10.0.0.x: nothing at all
        assert!(targets(&HOSTS, &[]).is_empty());
        // an address outside the boards' subnet is never one
        assert!(targets(&[Ipv4Addr::new(192, 168, 1, 3), Ipv4Addr::LOCALHOST], &[lan]).is_empty());
        assert_eq!(FieldConfig::field(vec!["a".into(), "".into(), "a".into(), "b".into()]).passwords, vec!["a", "b"]);
        assert_eq!(FieldConfig::field(vec![]).hosts, HOSTS.to_vec());
        assert!(!format!("{:?}", FieldConfig::field(vec!["s3cret".into()])).contains("s3cret"), "a password never reaches a log");
    }

    #[test]
    fn the_switch_writes_the_data_source_keys_only() {
        for k in SWITCH_KEYS {
            assert!(configs::is_data_source_key(k), "{k}");
        }
        assert!(!SWITCH_KEYS.contains(&"hil_camera_serial.enabled"), "the live camera stays off; the switch never touches it");
    }

    #[test]
    fn areas_come_from_the_folders() {
        let a = |f: &str, i: &str, m: Option<&str>| area_of(f, i, m).map(|a| (a.en, a.fa));
        let fa = |s: &str| Some(s.to_string());
        assert_eq!(a("/home/vns/Desktop/moj/data/Kashan_2", "/home/vns/Desktop/moj/data/Kashan_2", None), Some(("Kashan".into(), fa("کاشان"))));
        assert_eq!(a("/home/vns/Desktop/moj/data/abyek/flight_3", "/x", None), Some(("Abyek".into(), fa("آبیک"))));
        assert_eq!(a("/home/vns/Desktop/moj/data/VARAMIN-03", "/x", None), Some(("Varamin".into(), fa("ورامین"))));
        assert_eq!(a("/home/vns/Desktop/moj/data/hadi1", "/x", None), Some(("Hadi".into(), fa("هادی"))));
        // a rebased table whose images are Kashan's
        assert_eq!(a("/home/vns/Desktop/moj/data/poori_hil", "/home/vns/Desktop/moj/data/Kashan_2", None).map(|x| x.0), Some("Kashan".into()));
        // a logger session: no word in its name; its map's folder may say it
        let s = "/home/vns/Camera_logger/15_2023-11-21_20-57-20";
        assert_eq!(a(s, s, Some("/home/vns/Desktop/moj/data/map/Sattlite/merged_all")), None);
        assert_eq!(a(s, s, Some("/home/vns/Desktop/moj/data/map/abyek")).map(|x| x.0), Some("Abyek".into()));
        // an area the field does not know by name: as the folder writes it
        assert_eq!(a("/home/vns/Desktop/moj/data/qom_1", "/x", None), Some(("Qom".into(), None)));
        assert_eq!(a("/home/vns/Desktop/Important_temp/run_outputs/run_20260907_123456_170", "/x", None), None);
    }

    fn fixture() -> ProbeReport {
        let p = format!("{}/../../fixtures/probe_vns_full.json", env!("CARGO_MANIFEST_DIR"));
        ProbeReport::parse(&std::fs::read(p).unwrap()).unwrap()
    }

    #[test]
    fn only_a_board_that_runs_its_serial_hil_config_can_be_switched() {
        // vns as it was read: BASIR runs the flight config through the Basir_HIL link
        let r = fixture();
        assert_eq!(mode(&r), (Mode::Flight, Some("flight_active")));
        let v = view(&r, None, FieldBoard::default(), "connected");
        assert_eq!((v.mode, v.read_only, v.running_config.as_deref()), (Mode::Flight, Some("flight_active"), Some("serial_hil_imx_flight.cfg")));
        assert!(!v.basir_runs_it, "BASIR runs the flight config, not the serial HIL");
        assert_eq!(v.current.as_ref().and_then(|c| c.name.as_deref()), Some("Kashan_2"), "what the serial-HIL config would replay is shown");
        // the camera logger records instead of BASIR
        let mut l = r.clone();
        for u in l.services.as_mut().unwrap().units.iter_mut() {
            match u.name.as_deref() {
                Some("camera_logger.service") => {
                    u.active = Some("active".into());
                    u.enabled = Some("enabled".into());
                }
                Some("basir-hil.service") => u.active = Some("inactive".into()),
                _ => {}
            }
        }
        assert_eq!(mode(&l), (Mode::Logger, Some("logger")));
        // no BASIR service at all
        let mut n = r.clone();
        n.services.as_mut().unwrap().units.retain(|u| u.name.as_deref() != Some("basir-hil.service"));
        assert_eq!(mode(&n), (Mode::NoBasir, Some("no_basir")));
        // a plan on any of them is refused before it reads anything
        for b in [&r, &l, &n] {
            let mut p = actions::empty_plan(b, Action::SwitchHilDataset { data_file: "/x/timestamps.txt".into(), images_dir: None, tiles_root: None, dem_path: None });
            let e = plan_switch(b, &mut p, &SwitchRequest { data_file: "/x/timestamps.txt".into(), ..Default::default() }, &[]).unwrap_err();
            assert_eq!(e.code(), "field.read_only");
            assert!(p.steps.is_empty());
        }
    }

    fn info(name: &str, maps: &[(&str, u64)], dems: &[(&str, u64)]) -> HilDatasetInfo {
        let file = format!("/home/vns/Desktop/moj/data/{name}/timestamps.txt");
        HilDatasetInfo {
            file: file.clone(),
            images_dir: format!("/home/vns/Desktop/moj/data/{name}"),
            kind: "data".into(),
            name: name.into(),
            rows: 60,
            images: 30,
            t0: Some(100.0),
            t1: Some(112.0),
            has_position: true,
            columns: Some("logger".into()),
            bbox: Some(vec![33.0, 34.0, 51.0, 52.0]),
            maps: maps.iter().map(|(p, h)| CoverHit { path: p.to_string(), points: 100, hit: *h }).collect(),
            dems: dems.iter().map(|(p, h)| CoverHit { path: p.to_string(), points: 25, hit: *h }).collect(),
            ..Default::default()
        }
    }

    fn board_maps(m: &str) -> (Vec<crate::model::HilMapInfo>, Vec<crate::model::HilDemInfo>) {
        let map = |r: String| crate::model::HilMapInfo { root: r, named: true, zooms: vec![18], ..Default::default() };
        let dem = |p: String| crate::model::HilDemInfo { path: p, named: true, ..Default::default() };
        (vec![map(format!("{m}/kashan")), map(format!("{m}/Sattlite/merged_all"))], vec![dem(format!("{m}/DEM/esfahan.tif")), dem(format!("{m}/DEM/hadi.tif")), dem(format!("{m}/DEM/abyek.tif"))])
    }

    #[test]
    fn a_dataset_is_replayable_with_its_images_and_a_map_and_dem_on_the_board() {
        let m = "/home/vns/Desktop/moj/data/map";
        let (maps, dems) = board_maps(m);
        let h = HilDatasets {
            datasets: vec![
                info("Kashan_2", &[(&format!("{m}/kashan"), 100), (&format!("{m}/Sattlite/merged_all"), 100)], &[(&format!("{m}/DEM/esfahan.tif"), 25)]),
                info("Varamin_3", &[(&format!("{m}/Sattlite/merged_all"), 100)], &[]),
                info("Hadi_1", &[], &[(&format!("{m}/DEM/hadi.tif"), 25)]),
                info("Abyek_1", &[(&format!("{m}/Sattlite/merged_all"), 85)], &[(&format!("{m}/DEM/abyek.tif"), 20)]),
                HilDatasetInfo { images: 0, ..info("Empty_1", &[(&format!("{m}/kashan"), 100)], &[(&format!("{m}/DEM/esfahan.tif"), 25)]) },
                HilDatasetInfo { columns: None, ..info("Old_1", &[(&format!("{m}/kashan"), 100)], &[(&format!("{m}/DEM/esfahan.tif"), 25)]) },
                HilDatasetInfo { error: Some("budget".into()), rows: 0, ..info("Late_1", &[], &[]) },
                HilDatasetInfo { has_position: false, ..info("Blind_1", &[], &[]) },
            ],
            maps,
            dems,
        };
        let v = datasets_of(&ProbeReport::default(), &h);
        let by = |n: &str| v.iter().find(|d| d.name == n).unwrap();
        let k = by("Kashan_2");
        assert!(k.usable && k.problems.is_empty() && k.warnings.is_empty(), "{k:?}");
        assert_eq!((k.tiles_root.as_deref(), k.dem_path.as_deref()), (Some(format!("{m}/kashan").as_str()), Some(format!("{m}/DEM/esfahan.tif").as_str())), "on a tie, the shorter path");
        assert_eq!((k.map_pct, k.dem_pct, k.frames, k.duration_s, k.format.as_str(), k.min_frame_index.as_str()), (Some(100.0), Some(100.0), 60, Some(12.0), "new", "0"));
        assert_eq!(k.area.as_ref().map(|a| a.en.as_str()), Some("Kashan"));
        // short coverage is told, not refused: the board's first map or DEM goes with it
        let w = |n: &str| (by(n).usable, by(n).warnings.clone());
        assert_eq!(w("Varamin_3"), (true, vec!["no_dem"]));
        assert_eq!(by("Varamin_3").dem_path.as_deref(), Some(format!("{m}/DEM/esfahan.tif").as_str()));
        assert_eq!(w("Hadi_1"), (true, vec!["no_map"]));
        assert_eq!(by("Hadi_1").tiles_root.as_deref(), Some(format!("{m}/kashan").as_str()));
        assert_eq!(w("Abyek_1"), (true, vec!["map_partial", "dem_partial"]), "85 % of the track under the map, 80 % under the DEM");
        assert_eq!(w("Blind_1"), (true, vec!["no_track"]));
        assert_eq!(by("Empty_1").problems, vec!["no_images"]);
        assert_eq!(by("Old_1").problems, vec!["format"]);
        assert_eq!(by("Late_1").problems, vec!["unchecked"]);
        assert!(v[..5].iter().all(|d| d.usable) && v[5..].iter().all(|d| !d.usable), "the replayable ones first");
        // a board with no map and no DEM at all replays nothing
        let bare = HilDatasets { datasets: h.datasets.clone(), ..Default::default() };
        let v = datasets_of(&ProbeReport::default(), &bare);
        assert_eq!(v.iter().find(|d| d.name == "Blind_1").unwrap().problems, vec!["no_map", "no_dem"]);
    }

    #[test]
    fn a_recording_without_positions_is_replayed_with_the_configs_map_and_dem() {
        // Hadi's logger sessions: MOHAJER sent no position, so the coverage cannot be measured; MOHAJER replays its
        // own navigation in the serial HIL, so the recording is replayed with the map and DEM the config has now
        let m = "/home/vns/Desktop/moj/data/map";
        let (maps, dems) = board_maps(m);
        let h = HilDatasets { datasets: vec![HilDatasetInfo { has_position: false, ..info("Hadi_1", &[], &[]) }], maps, dems };
        let now = Named { file: None, tiles: Some(format!("{m}/Sattlite/merged_all")), dem: Some(format!("{m}/DEM/hadi.tif")) };
        let d = judge(&ProbeReport::default(), &h.datasets[0], &now, &h);
        assert!(d.usable && d.warnings == vec!["no_track"], "{d:?}");
        assert_eq!((d.tiles_root.as_deref(), d.dem_path.as_deref(), d.map_pct), (Some(format!("{m}/Sattlite/merged_all").as_str()), Some(format!("{m}/DEM/hadi.tif").as_str()), None));
        // the config's map is not on the board: the board's first
        let d = judge(&ProbeReport::default(), &h.datasets[0], &Named { tiles: Some("/gone".into()), ..Named::default() }, &h);
        assert!(d.usable);
        assert_eq!((d.tiles_root.as_deref(), d.dem_path.as_deref()), (Some(format!("{m}/kashan").as_str()), Some(format!("{m}/DEM/esfahan.tif").as_str())));
    }
}
