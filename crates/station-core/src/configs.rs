//! A board's two configs: one flight config and one serial-HIL config, kept in step, and nothing else in the
//! config folder.
//!
//! # Which config is which
//! Station knows the configs of each build (a `Basir_HIL_*` folder) by role:
//!
//! - **serial HIL** («HIL سریال»: frames from a recording, the autopilot on its UART): `serial_hil_dataset.cfg`;
//!   else a config whose comments mark it (Station's header `# BASIR Station: serial HIL config, made from …`,
//!   or a `# basir-role: serial-hil` line written by hand), the newest of them.
//! - **flight** («پرواز»: the live camera, the autopilot on its UART): the config the build's run script starts,
//!   when its live camera is on; else the config the serial-HIL config says it was made from; else
//!   `serial_hil_imx_flight.cfg`; else a config marked `# basir-role: flight`; else the newest live-camera config
//!   with a calibration label.
//!
//! The board's two are those of the build the service runs (`derive::active_build`). Each build's `config/`
//! keeps its two, the config its run script starts and whatever a kept config includes; a clean-up moves the
//! rest (other configs, `.bak`/`.orig` copies, `.deleted_<time>` folders) into
//! `<moj>/.config_archive/<build>_<time>/`. Nothing is ever deleted, and a config a run script starts is never
//! moved. The copies Station keeps before it edits a config go to `<moj>/.config_archive/<build>_backups/`.
//!
//! # In step
//! The serial-HIL config is the flight config with recorded frames: they differ only in the data-source keys
//! (`DATA_SOURCE_KEYS`: where the frames, the map and the DEM come from, and the live camera switch). Every
//! write of the flight config (the settings form, a calibration) writes the same keys into the serial-HIL config
//! in the same plan; any other difference shows as "N keys differ", with a re-sync that makes the serial-HIL
//! config again from the flight config and its own data source.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::actions::{self, Action, DiffLine, FileText, Plan, Step};
use crate::cfg;
use crate::derive;
use crate::error::{Error, Result};
use crate::model::{Build, ConfigSummary, ProbeReport};

pub const FLIGHT_NAME: &str = "serial_hil_imx_flight.cfg";
pub const HIL_NAME: &str = "serial_hil_dataset.cfg";
/// Beside the builds: what Station set aside from their config folders.
pub const ARCHIVE_DIR: &str = ".config_archive";

/// The keys in which the serial-HIL config differs from the flight config: the recording (its frame table,
/// images, table format, first frame, MOHAJER serial file), the live camera switch, and the map and DEM of the
/// recording's area. Every other key, `data.heading_offset_deg` (the camera's mounting) and the units of
/// MOHAJER's packets included, is the same in both.
pub const DATA_SOURCE_KEYS: &[&str] = &[
    "data.file",
    "data.images_dir",
    "data.format",
    "data.min_frame_index",
    "data.serial_full_file",
    "hil_camera_serial.enabled",
    "map.tiles_root",
    "map.dem_path",
];

pub fn is_data_source_key(k: &str) -> bool {
    DATA_SOURCE_KEYS.contains(&k)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Flight,
    SerialHil,
}

/// How a role's config was found (in the order of the rule above).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FoundBy {
    RunScript,
    MadeFrom,
    Name,
    Marker,
    Label,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Pick {
    pub path: String,
    pub name: String,
    pub by: FoundBy,
}

/// The two configs of one build, and the config its run script starts.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct BuildRoles {
    pub build: String,
    /// The build's real folder.
    pub dir: String,
    pub flight: Option<Pick>,
    pub hil: Option<Pick>,
    /// The config the run script starts when this build runs (a path in this build's `config/`).
    pub run: Option<String>,
}

fn dir_of(b: &Build) -> &str {
    b.real.as_deref().unwrap_or(&b.path)
}

/// The real builds (not the `Basir_HIL` link), complete.
fn real_builds(r: &ProbeReport) -> impl Iterator<Item = &Build> {
    r.builds().iter().filter(|b| b.alias_of.is_none() && !b.truncated)
}

/// The build the service runs, as a real build.
pub fn service_build(r: &ProbeReport) -> Option<&Build> {
    let name = derive::active_build(r)?.unit_build?;
    let b = r.build(&name)?;
    match &b.alias_of {
        Some(t) => r.build(t),
        None => Some(b),
    }
}

/// The config `b`'s run script starts when `b` runs: through the `Basir_HIL` link the file of that name in `b`
/// (the link points at `b` then), else the path it names when that lies in `b`.
pub fn run_config_of(r: &ProbeReport, b: &Build) -> Option<String> {
    let cfg = b.run_script.as_ref()?.vars.get("CONFIG")?;
    let dir = dir_of(b);
    for e in r.builds().iter().filter(|e| e.is_link) {
        if let Some(rest) = cfg.strip_prefix(&format!("{}/", e.path)) {
            return Some(format!("{dir}/{rest}"));
        }
    }
    let p = derive::resolve_alias(cfg, r.builds());
    p.starts_with(&format!("{dir}/")).then_some(p)
}

fn by_mtime<'a>(it: impl Iterator<Item = &'a ConfigSummary>) -> Option<&'a ConfigSummary> {
    it.max_by(|a, b| a.mtime.unwrap_or(0).cmp(&b.mtime.unwrap_or(0)).then_with(|| b.name.cmp(&a.name)))
}

/// The two configs of build `b`, by the rule in the module documentation.
pub fn build_roles(r: &ProbeReport, b: &Build) -> BuildRoles {
    let pick = |c: &ConfigSummary, by| Pick { path: c.path.clone(), name: c.name.clone(), by };
    let run = run_config_of(r, b);
    let hil = b
        .configs
        .iter()
        .find(|c| c.name == HIL_NAME)
        .map(|c| pick(c, FoundBy::Name))
        .or_else(|| by_mtime(b.configs.iter().filter(|c| c.role.as_deref() == Some("serial_hil"))).map(|c| pick(c, FoundBy::Marker)));
    let not_hil = |c: &&ConfigSummary| hil.as_ref().map(|h| h.path != c.path).unwrap_or(true);
    let run_cfg = run.as_deref().and_then(|p| b.configs.iter().find(|c| c.path == p));
    let made_from = hil.as_ref().and_then(|h| b.configs.iter().find(|c| c.path == h.path)).and_then(|c| c.made_from.clone());
    let flight = run_cfg
        .filter(not_hil)
        .filter(|c| c.camera_mode())
        .map(|c| pick(c, FoundBy::RunScript))
        .or_else(|| made_from.as_deref().and_then(|n| b.configs.iter().filter(not_hil).find(|c| c.name == n)).map(|c| pick(c, FoundBy::MadeFrom)))
        .or_else(|| b.configs.iter().filter(not_hil).find(|c| c.name == FLIGHT_NAME).map(|c| pick(c, FoundBy::Name)))
        .or_else(|| by_mtime(b.configs.iter().filter(not_hil).filter(|c| c.role.as_deref() == Some("flight"))).map(|c| pick(c, FoundBy::Marker)))
        .or_else(|| by_mtime(b.configs.iter().filter(not_hil).filter(|c| c.camera_mode() && c.label.is_some())).map(|c| pick(c, FoundBy::Label)));
    BuildRoles { build: b.name.clone(), dir: dir_of(b).to_string(), flight, hil, run }
}

/// The board's two configs: those of the build the service runs.
pub fn board_roles(r: &ProbeReport) -> Option<BuildRoles> {
    service_build(r).map(|b| build_roles(r, b))
}

/// A config of the board, with its text when the probe read it.
pub fn summary<'a>(r: &'a ProbeReport, path: &str) -> Option<&'a ConfigSummary> {
    let mut all = r.configs.iter().flatten().chain(r.builds().iter().flat_map(|b| b.configs.iter())).filter(|c| c.path == path);
    let first = all.next()?;
    if first.kv.is_some() {
        return Some(first);
    }
    Some(all.find(|c| c.kv.is_some()).unwrap_or(first))
}

pub(crate) fn kv_of(c: &ConfigSummary) -> Option<BTreeMap<String, String>> {
    c.kv.clone().or_else(|| c.text.as_deref().map(|t| cfg::parse(t).kv))
}

// ─────────────────────────────── in step ───────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct KeyDiff {
    pub key: String,
    pub flight: Option<String>,
    pub hil: Option<String>,
}

/// Where the two differ outside the data source: a key with another value, or one only one of them has.
pub fn sync_diff(flight: &BTreeMap<String, String>, hil: &BTreeMap<String, String>) -> Vec<KeyDiff> {
    let keys: BTreeSet<&String> = flight.keys().chain(hil.keys()).collect();
    keys.into_iter()
        .filter(|k| !is_data_source_key(k) && k.as_str() != "include")
        .filter_map(|k| {
            let (a, b) = (flight.get(k).map(|v| v.trim().to_string()), hil.get(k).map(|v| v.trim().to_string()));
            (a != b).then(|| KeyDiff { key: k.clone(), flight: a, hil: b })
        })
        .collect()
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SyncState {
    pub differ: Vec<KeyDiff>,
    /// The serial-HIL config has the live camera on: it would not replay its recording.
    pub hil_camera_on: bool,
}

// ─────────────────────────────── the data source ───────────────────────────────

/// Where a serial-HIL config's frames come from: the recording, and the map and DEM of its area.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DataSource {
    pub data_file: String,
    pub images_dir: String,
    pub tiles_root: String,
    pub dem_path: String,
    /// `data.format` and `data.min_frame_index` for this recording (none: as the flight config has them).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_frame_index: Option<String>,
}

impl DataSource {
    /// The data source a config names.
    pub fn of(kv: &BTreeMap<String, String>) -> DataSource {
        let g = |k: &str| kv.get(k).map(|v| v.trim().to_string()).unwrap_or_default();
        DataSource { data_file: g("data.file"), images_dir: g("data.images_dir"), tiles_root: g("map.tiles_root"), dem_path: g("map.dem_path"), format: None, min_frame_index: None }
    }

    /// The four paths, with the key each goes under.
    pub fn paths(&self) -> [(&'static str, &str); 4] {
        [("data.file", &self.data_file), ("data.images_dir", &self.images_dir), ("map.tiles_root", &self.tiles_root), ("map.dem_path", &self.dem_path)]
    }

    pub fn complete(&self) -> bool {
        self.paths().iter().all(|(_, v)| !v.trim().is_empty())
    }

    fn sets(&self) -> Vec<(&'static str, &'static str, String)> {
        let mut v = vec![
            ("data", "file", self.data_file.clone()),
            ("data", "images_dir", self.images_dir.clone()),
            ("hil_camera_serial", "enabled", "false".to_string()),
            ("map", "tiles_root", self.tiles_root.clone()),
            ("map", "dem_path", self.dem_path.clone()),
        ];
        if let Some(f) = &self.format {
            v.push(("data", "format", f.clone()));
        }
        if let Some(m) = &self.min_frame_index {
            v.push(("data", "min_frame_index", m.clone()));
        }
        v
    }
}

const HIL_MARK: &str = "# BASIR Station: serial HIL config, made from ";

/// Station's two header lines of a serial-HIL config.
pub fn hil_header(flight_name: &str) -> String {
    format!(
        "{HIL_MARK}{flight_name} (recorded frames instead of the live camera).\n# It differs from that config only in data.file, data.images_dir, data.format, data.min_frame_index, hil_camera_serial.enabled,\n# map.tiles_root and map.dem_path; BASIR Station writes every other key into both.\n"
    )
}

/// The text without Station's serial-HIL header (three comment lines), wherever it stands among the first lines.
pub fn strip_hil_header(text: &str) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut out = String::new();
    let mut i = 0;
    while i < lines.len() {
        if i < 60 && lines[i].starts_with(HIL_MARK) {
            i += 1;
            while i < lines.len() && lines[i].starts_with("# ") && (lines[i].contains("data.images_dir") || lines[i].contains("BASIR Station writes every other key")) {
                i += 1;
            }
            continue;
        }
        out.push_str(lines[i]);
        i += 1;
    }
    out
}

/// The serial-HIL config's text: the flight config's, under Station's header, with the data source set and the
/// live camera off. Nothing else changes.
pub fn hil_text(flight_text: &str, flight_name: &str, src: &DataSource) -> String {
    let mut text = strip_hil_header(flight_text);
    for (sec, key, val) in src.sets() {
        text = cfg::set_value(&text, sec, key, &val);
    }
    format!("{}{text}", hil_header(flight_name))
}

/// What the board says about a path: `--stat` first, then the configs' own path lists, the map and DEM the
/// probe listed, and the recordings' datasets. `None`: not known.
pub fn path_known(r: &ProbeReport, path: &str) -> Option<(bool, Option<&'static str>)> {
    let p = path.trim_end_matches('/');
    if let Some(s) = r.stats.iter().flatten().find(|s| s.path.trim_end_matches('/') == p) {
        let kind = match s.kind.as_deref() {
            Some("file") => Some("file"),
            Some("dir") => Some("dir"),
            Some(_) => Some("other"),
            None => None,
        };
        return Some((s.exists, kind));
    }
    for c in r.configs.iter().flatten().chain(r.builds().iter().flat_map(|b| b.configs.iter())) {
        if let Some(x) = c.paths.iter().flatten().find(|x| x.path.trim_end_matches('/') == p) {
            return Some((x.exists, None));
        }
    }
    let d = r.data.as_ref()?;
    if let Some(t) = d.tiles.iter().find(|t| t.root.trim_end_matches('/') == p) {
        return Some((t.exists, Some("dir")));
    }
    if let Some(x) = d.dem.iter().find(|x| x.path == p) {
        return Some((x.exists, Some("file")));
    }
    if let Some(x) = d.datasets.iter().find(|x| x.file == p) {
        return Some((x.exists, Some("file")));
    }
    if let Some(x) = d.datasets.iter().find(|x| x.images_dir.as_deref().map(|i| i.trim_end_matches('/')) == Some(p)) {
        return x.images_exist.map(|e| (e, Some("dir")));
    }
    None
}

/// The data source's paths that are known to be missing (or of the wrong kind), and those not known either way.
pub fn check_source(r: &ProbeReport, src: &DataSource) -> (Vec<String>, Vec<String>) {
    let mut missing = Vec::new();
    let mut unknown = Vec::new();
    for (key, v) in src.paths() {
        let want = if key == "data.file" || key == "map.dem_path" { "file" } else { "dir" };
        match path_known(r, v) {
            Some((false, _)) => missing.push(format!("{key} = {v}")),
            Some((true, Some(k))) if k != want => missing.push(format!("{key} = {v} ({k})")),
            Some((true, _)) => {}
            None => unknown.push(format!("{key} = {v}")),
        }
    }
    (missing, unknown)
}

/// A data source whose four paths the board is known to have.
fn usable(r: &ProbeReport, src: &DataSource) -> bool {
    src.complete() && src.paths().iter().all(|(_, v)| actions::safe_path(v).is_ok()) && {
        let (missing, unknown) = check_source(r, src);
        missing.is_empty() && unknown.is_empty()
    }
}

/// The data source a new serial-HIL config of build `b` gets when nobody chose one: the running config's when it
/// replays a recording, else the flight config's own `[data]`; only one whose paths the board has.
pub fn default_source(r: &ProbeReport, roles: &BuildRoles) -> Option<DataSource> {
    let mut cands = Vec::new();
    if let Some(run) = roles.run.as_deref().and_then(|p| summary(r, p)) {
        if !run.camera_mode() && roles.flight.as_ref().map(|f| f.path != run.path).unwrap_or(true) {
            cands.extend(kv_of(run).map(|kv| DataSource::of(&kv)));
        }
    }
    if let Some(f) = roles.flight.as_ref().and_then(|f| summary(r, &f.path)) {
        cands.extend(kv_of(f).map(|kv| DataSource::of(&kv)));
    }
    cands.into_iter().find(|s| usable(r, s))
}

// ─────────────────────────────── the view ───────────────────────────────

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Card {
    pub role: Role,
    pub path: String,
    pub name: String,
    pub build: String,
    pub by: FoundBy,
    /// The service runs it now.
    pub active: bool,
    /// `poori` or `mohajer`: what BASIR runs with it (a build that does not read `[poori]` runs MOHAJER).
    pub protocol: Option<&'static str>,
    /// The live camera is on in it.
    pub camera: bool,
    pub data_file: Option<String>,
    pub images_dir: Option<String>,
    pub tiles_root: Option<String>,
    pub dem_path: Option<String>,
    pub label: Option<String>,
    /// The calibration's date: from Station's calibration header, else the label's.
    pub calibrated: Option<String>,
    pub lens: Option<[f64; 2]>,
    /// Inputs BASIR needs in this config's mode that are not on the board.
    pub missing: usize,
    pub md5: Option<String>,
    pub mtime: Option<i64>,
    /// Its keys were read (the sync state is known).
    pub read: bool,
}

/// Something a clean-up sets aside.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Extra {
    pub build: String,
    pub path: String,
    pub name: String,
    /// `config`, `backup` or `folder`
    pub kind: &'static str,
    pub entries: Option<u64>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ArchiveView {
    pub path: String,
    pub name: String,
    /// The build it was set aside from (from its name, `<build>_<time>`).
    pub build: Option<String>,
    /// `set_aside` (a clean-up's) or `backups` (the copies kept before each edit).
    pub kind: &'static str,
    pub count: u64,
    pub configs: u64,
    pub entries: Vec<String>,
    pub mtime: Option<i64>,
}

/// The Software page's view of the board's configs.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct ConfigsView {
    /// The build the service runs.
    pub build: Option<String>,
    pub flight: Option<Card>,
    pub hil: Option<Card>,
    /// The config BASIR runs when it is neither of the two.
    pub running_other: Option<String>,
    pub sync: Option<SyncState>,
    /// What a clean-up would set aside, in every build.
    pub extras: Vec<Extra>,
    pub archives: Vec<ArchiveView>,
    /// The config folders hold more than their two: a clean-up is proposed.
    pub tidy: bool,
}

fn calibrated_of(c: &ConfigSummary) -> Option<String> {
    let t = c.text.as_deref().unwrap_or("");
    for line in t.lines().take(40) {
        if let Some(pos) = line.find("(calibrated ") {
            let d: String = line[pos + 12..].chars().take(10).collect();
            if d.len() == 10 && d.as_bytes()[4] == b'-' && d.as_bytes()[7] == b'-' {
                return Some(d);
            }
        }
    }
    c.label.as_deref().and_then(|l| l.split('_').nth(1)).filter(|d| d.len() == 10).map(String::from)
}

fn card(r: &ProbeReport, b: &Build, p: &Pick, role: Role, active_real: Option<&str>) -> Card {
    let c = summary(r, &p.path).or_else(|| b.config(&p.path));
    let kv = c.and_then(kv_of);
    let get = |k: &str| kv.as_ref().and_then(|kv| kv.get(k)).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let bin = b.main_binary().filter(|x| x.scanned());
    let protocol = kv.as_ref().map(|kv| {
        let on = kv.get("poori.enabled").map(|v| cfg::truthy(v)).unwrap_or(false);
        if on && crate::cfg_settings::binary_reads(bin, "poori.enabled") != Some(false) { "poori" } else { "mohajer" }
    });
    let lens = match (get("map.lens_cx").and_then(|v| v.parse().ok()), get("map.lens_cy").and_then(|v| v.parse().ok())) {
        (Some(x), Some(y)) => Some([x, y]),
        _ => None,
    };
    Card {
        role,
        path: p.path.clone(),
        name: p.name.clone(),
        build: b.name.clone(),
        by: p.by,
        active: active_real == Some(p.path.as_str()),
        protocol,
        camera: c.map(|c| c.camera_mode()).unwrap_or(false),
        data_file: get("data.file").or_else(|| c.and_then(|c| c.data_file.clone())),
        images_dir: get("data.images_dir"),
        tiles_root: get("map.tiles_root"),
        dem_path: get("map.dem_path"),
        label: c.and_then(|c| c.label.clone()),
        calibrated: c.and_then(calibrated_of),
        lens,
        missing: c.map(|c| c.missing_required().0).unwrap_or(0),
        md5: c.and_then(|c| c.md5.clone()),
        mtime: c.and_then(|c| c.mtime),
        read: kv.is_some(),
    }
}

/// The `<build>` of an archive folder named `<build>_<time>` (or `<build>_backups`): the longest build name that
/// fits.
pub fn archive_build<'a>(r: &'a ProbeReport, name: &str) -> Option<&'a Build> {
    r.builds().iter().filter(|b| b.alias_of.is_none() && name.starts_with(&format!("{}_", b.name))).max_by_key(|b| b.name.len())
}

pub fn view(r: &ProbeReport) -> ConfigsView {
    let mut v = ConfigsView::default();
    let active_real = derive::active_build(r).and_then(|a| a.config_real);
    if let Some(b) = service_build(r) {
        let roles = build_roles(r, b);
        v.build = Some(b.name.clone());
        v.flight = roles.flight.as_ref().map(|p| card(r, b, p, Role::Flight, active_real.as_deref()));
        v.hil = roles.hil.as_ref().map(|p| card(r, b, p, Role::SerialHil, active_real.as_deref()));
        if let Some(run) = active_real.as_deref() {
            let mine = [&roles.flight, &roles.hil].iter().any(|p| p.as_ref().map(|p| p.path == run).unwrap_or(false));
            if !mine {
                v.running_other = Some(run.to_string());
            }
        }
        let fk = roles.flight.as_ref().and_then(|p| summary(r, &p.path)).and_then(kv_of);
        let hk = roles.hil.as_ref().and_then(|p| summary(r, &p.path)).and_then(kv_of);
        if let (Some(f), Some(h)) = (fk, hk) {
            v.sync = Some(SyncState { differ: sync_diff(&f, &h), hil_camera_on: h.get("hil_camera_serial.enabled").map(|x| cfg::truthy(x)).unwrap_or(false) });
        }
    }
    for b in real_builds(r) {
        for m in tidy_moves(r, b, "") {
            v.extras.push(Extra { build: b.name.clone(), name: m.path.rsplit('/').next().unwrap_or("").to_string(), path: m.path, kind: m.kind, entries: m.entries });
        }
    }
    v.tidy = !v.extras.is_empty();
    for a in r.builds.as_ref().map(|x| x.config_archives.as_slice()).unwrap_or_default() {
        v.archives.push(ArchiveView {
            path: a.path.clone(),
            name: a.name.clone(),
            build: archive_build(r, &a.name).map(|b| b.name.clone()),
            kind: if a.name.ends_with("_backups") { "backups" } else { "set_aside" },
            count: a.count,
            configs: a.entries.iter().filter(|e| e.ends_with(".cfg")).count() as u64,
            entries: a.entries.clone(),
            mtime: a.mtime,
        });
    }
    v.archives.sort_by(|a, b| b.mtime.unwrap_or(0).cmp(&a.mtime.unwrap_or(0)).then_with(|| a.name.cmp(&b.name)));
    v
}

/// The service build's roles and what a clean-up of it would set aside (the readiness item).
pub fn service_extras(r: &ProbeReport) -> Option<(BuildRoles, Vec<Move>)> {
    let b = service_build(r)?;
    Some((build_roles(r, b), tidy_moves(r, b, "")))
}

// ─────────────────────────────── the clean-up ───────────────────────────────

/// One thing set aside (or brought back).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Move {
    pub path: String,
    pub dst: String,
    /// `config`, `backup` or `folder`
    pub kind: &'static str,
    pub entries: Option<u64>,
}

/// The folder holding a build: `<moj>`.
fn moj_of(b: &Build) -> String {
    dir_of(b).rsplit_once('/').map(|(d, _)| d.to_string()).unwrap_or_default()
}

/// Where a clean-up of build `b` at `stamp` puts what it sets aside.
pub fn archive_dir(b: &Build, stamp: &str) -> String {
    format!("{}/{ARCHIVE_DIR}/{}_{stamp}", moj_of(b), b.name)
}

/// `archive_dir`, with `-2`, `-3` … when the board has that folder already (two clean-ups in one second).
pub fn fresh_archive_dir(r: &ProbeReport, b: &Build, stamp: &str) -> String {
    let base = archive_dir(b, stamp);
    let taken = |p: &str| r.builds.as_ref().is_some_and(|x| x.config_archives.iter().any(|a| a.path.trim_end_matches('/') == p));
    let mut d = base.clone();
    let mut n = 2;
    while taken(&d) {
        d = format!("{base}-{n}");
        n += 1;
    }
    d
}

/// Where the copy kept before an edit of `config_path` goes: `<moj>/.config_archive/<build>_backups` for a
/// config in `<moj>/<build>/config/`; none for any other file (it keeps its copy beside it).
pub fn backups_dir(config_path: &str) -> Option<String> {
    let (dir, name) = config_path.rsplit_once('/')?;
    if !name.ends_with(".cfg") {
        return None;
    }
    let (bdir, leaf) = dir.rsplit_once('/')?;
    if leaf != "config" {
        return None;
    }
    let (moj, build) = bdir.rsplit_once('/')?;
    (build.starts_with("Basir_HIL") && !moj.is_empty()).then(|| format!("{moj}/{ARCHIVE_DIR}/{build}_backups"))
}

/// Every config a run script starts (resolved through the `Basir_HIL` link), and the one the service runs: a
/// clean-up never moves them.
fn started(r: &ProbeReport) -> BTreeSet<String> {
    let mut s: BTreeSet<String> = r.builds().iter().filter_map(|b| b.run_script.as_ref()?.vars.get("CONFIG")).map(|c| derive::resolve_alias(c, r.builds())).collect();
    s.extend(real_builds(r).filter_map(|b| run_config_of(r, b)));
    if let Some(a) = derive::active_build(r).and_then(|a| a.config_real) {
        s.insert(a);
    }
    s
}

/// The names build `b`'s config folder keeps: its two, its run config, and what those include from it.
pub fn keep_names(r: &ProbeReport, b: &Build) -> BTreeSet<String> {
    let roles = build_roles(r, b);
    let cdir = format!("{}/config/", dir_of(b));
    let mut keep: BTreeSet<String> = BTreeSet::new();
    let paths: Vec<String> = [roles.flight.map(|p| p.path), roles.hil.map(|p| p.path), roles.run].into_iter().flatten().collect();
    for p in &paths {
        if let Some(n) = p.strip_prefix(&cdir) {
            keep.insert(n.split('/').next().unwrap_or(n).to_string());
        }
        for inc in summary(r, p).map(|c| c.includes.clone()).unwrap_or_default() {
            if let Some(n) = derive::resolve_alias(&inc, r.builds()).strip_prefix(&cdir) {
                keep.insert(n.split('/').next().unwrap_or(n).to_string());
            }
        }
    }
    keep
}

/// What a clean-up of build `b` sets aside: every config but its two and its run config, every backup copy, every
/// folder; a config any run script starts stays whatever its name.
pub fn tidy_moves(r: &ProbeReport, b: &Build, stamp: &str) -> Vec<Move> {
    let keep = keep_names(r, b);
    let protect = started(r);
    let dir = dir_of(b);
    let arch = fresh_archive_dir(r, b, stamp);
    let mut out = Vec::new();
    for c in &b.configs {
        if keep.contains(&c.name) || protect.contains(&c.path) {
            continue;
        }
        out.push(Move { path: c.path.clone(), dst: format!("{arch}/{}", c.name), kind: "config", entries: None });
    }
    for n in &b.config_backups {
        if !keep.contains(n) {
            out.push(Move { path: format!("{dir}/config/{n}"), dst: format!("{arch}/{n}"), kind: "backup", entries: None });
        }
    }
    for d in &b.config_dirs {
        if !keep.contains(&d.name) {
            out.push(Move { path: format!("{dir}/config/{}", d.name), dst: format!("{arch}/{}", d.name), kind: "folder", entries: Some(d.entries) });
        }
    }
    out
}

fn note(code: &'static str, params: serde_json::Value) -> actions::Note {
    actions::note(code, params)
}

/// Plan: set aside what the config folders of `builds` (every build when empty) hold besides their two.
pub(crate) fn plan_tidy(r: &ProbeReport, p: &mut Plan, builds: &[String], station_unix: f64) -> Result<()> {
    let stamp = actions::chrono_stamp(station_unix);
    let mut dirs = Vec::new();
    let mut kept: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for want in builds {
        if r.build(want).is_none() {
            return Err(Error::NotFound(format!("build {want}")));
        }
    }
    let mut n_cfg = 0;
    for b in real_builds(r).filter(|b| builds.is_empty() || builds.iter().any(|w| w == &b.name || r.build(w).and_then(|x| x.alias_of.clone()).as_deref() == Some(b.name.as_str()))) {
        let moves = tidy_moves(r, b, &stamp);
        if moves.is_empty() {
            continue;
        }
        for m in &moves {
            actions::safe_path(&m.path)?;
            actions::safe_path(&m.dst)?;
        }
        n_cfg += moves.iter().filter(|m| m.kind == "config").count();
        dirs.push(fresh_archive_dir(r, b, &stamp));
        kept.insert(b.name.clone(), keep_names(r, b).into_iter().filter(|n| b.configs.iter().any(|c| &c.name == n)).collect());
        p.steps.extend(moves.into_iter().map(|m| Step::ArchiveMove { path: m.path, dst: m.dst, what: m.kind }));
    }
    if p.steps.is_empty() {
        return Err(Error::Other("every config folder holds only its two configs; nothing to set aside".into()));
    }
    p.notes.push(note("configs.archive", json!({"count": p.steps.len(), "configs": n_cfg, "dirs": dirs})));
    for (b, names) in kept {
        p.notes.push(note("configs.kept", json!({"build": b, "configs": names})));
    }
    Ok(())
}

/// Plan: bring an archive folder back into its build's config folder; a name taken there stays in the archive.
pub(crate) fn plan_restore(r: &ProbeReport, p: &mut Plan, archive: &str) -> Result<()> {
    let a = r
        .builds
        .as_ref()
        .and_then(|x| x.config_archives.iter().find(|a| a.path.trim_end_matches('/') == archive.trim_end_matches('/')))
        .ok_or_else(|| Error::NotFound(format!("{archive} is not an archive the board listed")))?;
    actions::safe_path(&a.path)?;
    if a.name.ends_with("_backups") {
        return Err(Error::Other(format!("{}: these are the copies kept before each edit, not configs to bring back", a.name)));
    }
    let b = archive_build(r, &a.name).ok_or_else(|| Error::NotFound(format!("the build {} was set aside from", a.name)))?;
    let cdir = format!("{}/config", dir_of(b));
    let taken: BTreeSet<&str> = b.configs.iter().map(|c| c.name.as_str()).chain(b.config_backups.iter().map(|s| s.as_str())).chain(b.config_dirs.iter().map(|d| d.name.as_str())).collect();
    let mut skipped = Vec::new();
    for e in &a.entries {
        if e.contains('/') || e == "." || e == ".." {
            continue;
        }
        if taken.contains(e.as_str()) {
            skipped.push(e.clone());
            continue;
        }
        let src = format!("{}/{e}", a.path.trim_end_matches('/'));
        let dst = format!("{cdir}/{e}");
        actions::safe_path(&src)?;
        actions::safe_path(&dst)?;
        let what = if e.ends_with(".cfg") {
            "config"
        } else if e.starts_with(".deleted_") {
            "folder"
        } else {
            "backup"
        };
        p.steps.push(Step::ArchiveMove { path: src, dst, what });
    }
    if p.steps.is_empty() {
        return Err(Error::Other(format!("nothing in {} can go back: every name is taken in {cdir}", a.name)));
    }
    p.notes.push(note("configs.restore", json!({"count": p.steps.len(), "build": b.name, "archive": a.name})));
    if !skipped.is_empty() {
        p.notes.push(note("configs.restore_taken", json!({"names": skipped})));
    }
    if a.truncated {
        p.notes.push(note("configs.restore_partial", json!({"count": a.count, "listed": a.entries.len()})));
    }
    p.steps.push(Step::RemoveEmptyDir { path: a.path.clone() });
    Ok(())
}

// ─────────────────────────────── the serial-HIL config ───────────────────────────────

/// A serial-HIL config's data source as the UI asks about it (`Station::serial_hil_check`): a recording the
/// board listed, or a frame table and image folder, and the map and DEM; what is left out stays as it is.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct HilSource {
    pub recording: Option<String>,
    pub data_file: Option<String>,
    pub images_dir: Option<String>,
    pub tiles_root: Option<String>,
    pub dem_path: Option<String>,
}

impl HilSource {
    pub fn request(&self) -> HilRequest<'_> {
        HilRequest {
            recording: self.recording.as_deref(),
            data_file: self.data_file.as_deref(),
            images_dir: self.images_dir.as_deref(),
            tiles_root: self.tiles_root.as_deref(),
            dem_path: self.dem_path.as_deref(),
            activate: false,
        }
    }
}

/// What the board says about a data source before a serial-HIL config names it.
#[derive(Debug, Clone, Default, Serialize)]
pub struct HilCheck {
    pub stats: Vec<crate::model::PathStat>,
    pub coverage: Option<crate::model::Coverage>,
}

/// What the operator asked a serial-HIL config to replay (`Action::MakeSerialHil`).
#[derive(Debug, Clone, Default)]
pub struct HilRequest<'a> {
    pub recording: Option<&'a str>,
    pub data_file: Option<&'a str>,
    pub images_dir: Option<&'a str>,
    pub tiles_root: Option<&'a str>,
    pub dem_path: Option<&'a str>,
    pub activate: bool,
}

fn text_of(files: &[FileText], r: &ProbeReport, path: &str) -> Option<FileText> {
    if let Some(f) = files.iter().find(|f| f.path == path) {
        return Some(f.clone());
    }
    let c = summary(r, path)?;
    Some(FileText { path: path.to_string(), exists: true, text: c.text.clone(), md5: c.md5.clone(), real: None, error: None })
}

/// Below this share of a recording's track under the map (or of its DEM samples with a value), a serial-HIL config
/// is not pointed at it.
pub const COVER_REFUSE_PCT: f64 = 90.0;
/// Below this share the plan says the map (or DEM) misses part of the track.
pub const COVER_FULL_PCT: f64 = 99.0;

/// The coverage the probe measured for `target` (`--coverage`) against the source's map and DEM: refused below
/// `COVER_REFUSE_PCT` of the track (map) or of its DEM samples, said below `COVER_FULL_PCT`.
fn check_coverage(r: &ProbeReport, p: &mut Plan, target: &str, src: &DataSource) -> Result<()> {
    let Some(c) = r.coverage.iter().flatten().find(|c| c.path == target && c.tiles_root == src.tiles_root) else {
        p.notes.push(note("hil.coverage_unchecked", json!({"recording": target})));
        return Ok(());
    };
    if !c.has_position || c.points == 0 {
        p.notes.push(note("hil.coverage_no_track", json!({"recording": target})));
        return Ok(());
    }
    let map = 100.0 * c.under as f64 / c.points as f64;
    let dem = if c.dem_points > 0 { Some(100.0 * c.dem_valid as f64 / c.dem_points as f64) } else { None };
    if map < COVER_REFUSE_PCT {
        return Err(Error::Other(format!("the map {} covers only {map:.0} % of the recording's track", src.tiles_root)));
    }
    if let Some(d) = dem.filter(|d| *d < COVER_REFUSE_PCT) {
        return Err(Error::Other(format!("the DEM {} covers only {d:.0} % of the recording's track", src.dem_path)));
    }
    if dem.is_none() && c.dem_box.is_none() {
        p.notes.push(note("hil.dem_unread", json!({"dem": src.dem_path})));
    }
    p.notes.push(note(if map < COVER_FULL_PCT || dem.is_some_and(|d| d < COVER_FULL_PCT) { "hil.coverage_part" } else { "hil.coverage_ok" }, json!({"map": map.round(), "dem": dem.map(|d| d.round())})));
    Ok(())
}

/// Plan: the serial-HIL config made (or made again) from the flight config, its frames from the chosen recording,
/// or from the ones it has when nothing is chosen (a re-sync).
pub(crate) fn plan_make_hil(r: &ProbeReport, p: &mut Plan, req: &HilRequest, files: &[FileText]) -> Result<()> {
    let b = service_build(r).ok_or_else(|| Error::NotFound("the service's build".into()))?;
    let roles = build_roles(r, b);
    let flight = roles.flight.clone().ok_or_else(|| Error::NotFound(format!("a flight config in {}", b.name)))?;
    let ff = text_of(files, r, &flight.path).filter(|f| f.text.is_some()).ok_or_else(|| Error::NotFound(format!("{} (its text)", flight.path)))?;
    if let Some(e) = &ff.error {
        return Err(Error::Other(format!("{}: {e}", flight.path)));
    }
    let hil_now = roles.hil.as_ref().and_then(|h| text_of(files, r, &h.path));
    let hil_kv = hil_now.as_ref().and_then(|f| f.text.as_deref()).map(|t| cfg::parse(t).kv);
    let flight_kv = cfg::parse(ff.text.as_deref().unwrap_or("")).kv;
    // where the frames come from: a recording, two paths, or what the serial-HIL config has now
    let mut src = hil_kv.as_ref().map(DataSource::of).filter(|s| s.complete()).or_else(|| default_source(r, &roles)).unwrap_or_else(|| DataSource::of(&flight_kv));
    let mut coverage_target = src.data_file.clone();
    let chose = req.recording.is_some() || req.data_file.is_some() || req.images_dir.is_some() || req.tiles_root.is_some() || req.dem_path.is_some();
    if let Some(rec) = req.recording {
        let rec = actions::safe_path(rec)?.trim_end_matches('/').to_string();
        let entry = r.runs.iter().flatten().flat_map(|root| root.runs.iter()).find(|e| e.path == rec).ok_or_else(|| Error::NotFound(rec.clone()))?;
        if entry.kind == "logger" {
            if entry.files.get("timestamps.txt").copied().unwrap_or(0) < 400 || entry.images == 0 {
                return Err(Error::Other(format!("{rec}: no timestamps.txt or no images")));
            }
            src.data_file = format!("{rec}/timestamps.txt");
            src.images_dir = rec.clone();
        } else {
            if !entry.files.contains_key("frames_log.tsv") || entry.images == 0 {
                return Err(Error::Other(format!("{rec}: no frames_log.tsv or no frames/ (a run made without the live camera cannot be replayed)")));
            }
            src.data_file = format!("{rec}/timestamps_hil.txt");
            src.images_dir = format!("{rec}/frames");
            p.steps.push(Step::MakeDataset { run: rec.clone(), dst: src.data_file.clone() });
        }
        src.format = Some("new".into());
        src.min_frame_index = Some("0".into());
        coverage_target = rec;
    } else if req.data_file.is_some() || req.images_dir.is_some() {
        src.data_file = req.data_file.unwrap_or(&src.data_file).trim().to_string();
        src.images_dir = req.images_dir.unwrap_or(&src.images_dir).trim().trim_end_matches('/').to_string();
        coverage_target = src.data_file.clone();
    }
    if let Some(t) = req.tiles_root {
        src.tiles_root = t.trim().trim_end_matches('/').to_string();
    }
    if let Some(d) = req.dem_path {
        src.dem_path = d.trim().to_string();
    }
    if !src.complete() {
        return Err(Error::Other("the serial HIL config needs a recording (data.file, data.images_dir), a map folder and a DEM".into()));
    }
    for (k, v) in src.paths() {
        crate::cfg_settings::validate_value(k, v).map_err(|e| Error::Other(format!("{k}: {} ({v})", e.code)))?;
        actions::safe_path(v)?;
    }
    // every path on the board (the dataset a BASIR run's table is made into comes with the plan)
    let made_here = p.steps.iter().any(|s| matches!(s, Step::MakeDataset { dst, .. } if *dst == src.data_file));
    let mut check = src.clone();
    if made_here {
        check.data_file = String::new();
    }
    let (missing, unknown) = check_source(r, &check);
    let missing: Vec<String> = missing.into_iter().filter(|m| !(made_here && m.starts_with("data.file"))).collect();
    if !missing.is_empty() {
        return Err(Error::Other(format!("not on the board: {}", missing.join(", "))));
    }
    let unknown: Vec<String> = unknown.into_iter().filter(|m| m != "data.file = ").collect();
    if !unknown.is_empty() {
        p.notes.push(note("hil.paths_unchecked", json!({"paths": unknown})));
    }
    check_coverage(r, p, &coverage_target, &src)?;
    // the text: the flight config's, the data source, the link on the header UART
    let mut text = hil_text(ff.text.as_deref().unwrap_or(""), &flight.name, &src);
    text = actions::fix_link(r, p, text, Some(b));
    let path = roles.hil.as_ref().map(|h| h.path.clone()).unwrap_or_else(|| format!("{}/config/{HIL_NAME}", dir_of(b)));
    actions::safe_path(&path)?;
    let before = hil_kv.as_ref().map(|h| sync_diff(&flight_kv, h).len()).unwrap_or(0);
    match &hil_now {
        Some(f) => {
            if f.text.as_deref() == Some(text.as_str()) {
                return Err(Error::Other(format!("{} is in step with {} already", roles.hil.as_ref().map(|h| h.name.as_str()).unwrap_or(HIL_NAME), flight.name)));
            }
            p.steps.push(actions::edit(&path, f, text));
        }
        None => {
            let mut preview = actions::line_diff("", &text, 0);
            if preview.len() > 40 {
                preview.truncate(40);
                preview.push(DiffLine { op: '~', old: None, new: None, text: String::new() });
            }
            p.steps.push(Step::CreateFile { path: path.clone(), preview, content: text });
        }
    }
    p.notes.push(note(
        if hil_now.is_some() { if chose { "hil.remade" } else { "hil.resync" } } else { "hil.made" },
        json!({"flight": flight.name, "config": path.rsplit('/').next(), "data_file": src.data_file, "images_dir": src.images_dir, "tiles_root": src.tiles_root, "dem_path": src.dem_path, "keys": before}),
    ));
    let active = derive::active_build(r).and_then(|a| a.config_real);
    if req.activate && active.as_deref() != Some(path.as_str()) {
        let rs = b.run_script.as_ref().ok_or_else(|| Error::NotFound(format!("{}/run_basir_hil.sh", b.name)))?;
        let rf = files.iter().find(|f| f.path == rs.path).ok_or_else(|| Error::NotFound(rs.path.clone()))?;
        let mut script = actions::set_config_line(rf.text.as_deref().unwrap_or(""), &path).ok_or_else(|| Error::Other("no CONFIG= line in the run script".into()))?;
        if let Some(n) = actions::add_no_viz(&script) {
            script = n;
        }
        p.steps.push(actions::edit(&rs.path, rf, script));
        p.steps.extend(actions::restart_steps(&[derive::SERVICE]));
        p.notes.push(note("hil.activated", json!({"flight": flight.name})));
        let live = r.unit(derive::SERVICE).map(|u| u.is_active()).unwrap_or(false) && r.runtime.as_ref().and_then(|x| x.mohajer_pkts).unwrap_or(0) > 0;
        if live {
            p.notes.push(note("hil.mohajer_live", json!({})));
        }
    } else if active.as_deref() == Some(path.as_str()) {
        p.steps.extend(actions::restart_steps(&[derive::SERVICE]));
    }
    Ok(())
}

/// The files `plan_make_hil` reads: the flight and serial-HIL configs, and the run script to activate it.
pub fn make_hil_files(r: &ProbeReport, activate: bool) -> Vec<String> {
    let mut v = Vec::new();
    if let Some(b) = service_build(r) {
        let roles = build_roles(r, b);
        v.extend(roles.flight.map(|p| p.path));
        v.extend(roles.hil.map(|p| p.path));
        if activate {
            v.extend(b.run_script.as_ref().map(|rs| rs.path.clone()));
        }
    }
    v
}

/// The paths a `MakeSerialHil` names that the board must be asked about (`--stat`), and the recording (or frame
/// table) whose map coverage to measure, with the map and DEM to measure it against.
pub fn make_hil_lookups(r: &ProbeReport, req: &HilRequest) -> (Vec<String>, Option<(String, String, String)>) {
    let Some(b) = service_build(r) else { return (vec![], None) };
    let roles = build_roles(r, b);
    let kv = |p: &Option<Pick>| p.as_ref().and_then(|p| summary(r, &p.path)).and_then(kv_of);
    let cur = kv(&roles.hil).map(|k| DataSource::of(&k)).filter(|s| s.complete()).or_else(|| default_source(r, &roles)).or_else(|| kv(&roles.flight).map(|k| DataSource::of(&k))).unwrap_or_default();
    let tiles = req.tiles_root.map(|s| s.trim().trim_end_matches('/').to_string()).unwrap_or(cur.tiles_root.clone());
    let dem = req.dem_path.map(|s| s.trim().to_string()).unwrap_or(cur.dem_path.clone());
    let (file, images, target) = match req.recording {
        Some(rec) => (String::new(), String::new(), rec.trim_end_matches('/').to_string()),
        None => {
            let f = req.data_file.map(|s| s.trim().to_string()).unwrap_or(cur.data_file.clone());
            (f.clone(), req.images_dir.map(|s| s.trim().trim_end_matches('/').to_string()).unwrap_or(cur.images_dir.clone()), f)
        }
    };
    let stats: Vec<String> = [file, images, tiles.clone(), dem.clone()].into_iter().filter(|s| s.starts_with('/')).collect();
    let cov = (!target.is_empty() && !tiles.is_empty()).then_some((target, tiles, dem));
    (stats, cov)
}

// ─────────────────────────────── a flight-config write, in both ───────────────────────────────

/// The serial-HIL config a write of `config` also goes into: the board's, when `config` is its flight config.
pub fn mirror_target(r: &ProbeReport, config: &str) -> Option<Pick> {
    let roles = board_roles(r)?;
    if roles.flight.as_ref()?.path != config {
        return None;
    }
    roles.hil.filter(|h| h.path != config)
}


// ─────────────────────────────── a newer commit built on the board ───────────────────────────────

/// What a build of a newer commit next to the running build needs to know of the running build's configs: its
/// two and its run config (names), the serial-HIL config's data source (only one whose paths the board has), and
/// everything its config folder holds.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct BuildIn {
    pub flight: Option<String>,
    pub hil: Option<String>,
    pub run: Option<String>,
    pub source: Option<DataSource>,
    pub listing: Vec<String>,
}

/// `BuildIn` of the build the service runs.
pub fn build_inputs(r: &ProbeReport) -> Option<BuildIn> {
    let b = service_build(r)?;
    let roles = build_roles(r, b);
    let leaf = |p: &str| p.rsplit('/').next().unwrap_or(p).to_string();
    let hil_src = roles.hil.as_ref().and_then(|h| summary(r, &h.path)).and_then(kv_of).map(|kv| DataSource::of(&kv)).filter(|s| usable(r, s));
    let mut listing: Vec<String> = b.configs.iter().map(|c| c.name.clone()).collect();
    listing.extend(b.config_backups.iter().cloned());
    listing.extend(b.config_dirs.iter().map(|d| d.name.clone()));
    Some(BuildIn {
        flight: roles.flight.as_ref().map(|f| f.name.clone()),
        hil: roles.hil.as_ref().map(|h| h.name.clone()),
        run: roles.run.as_deref().map(leaf),
        source: hil_src.or_else(|| default_source(r, &roles)),
        listing,
    })
}

/// What the new build's config folder ends with, for its plan: the names kept, the serial-HIL config made from
/// the new build's flight config, and what is set aside.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct BuildConfigs {
    pub keep: Vec<String>,
    pub flight: Option<String>,
    /// `serial_hil_dataset.cfg` when it is written into the new build.
    pub hil: Option<String>,
    /// Why it is not: `no_flight`, `no_recording`.
    pub hil_why: Option<String>,
    pub source: Option<DataSource>,
    pub archive: String,
    /// What is set aside: git's other configs and the running build's, as far as the plan can tell.
    pub archived: Vec<String>,
    #[serde(skip)]
    pub hil_text: Option<String>,
}

/// The new build's configs: `flight_text` is the text its flight config will have (the board's, merged with git's
/// new sections), `git_configs` the names under `config/` in the new commit.
pub fn build_configs(inp: &BuildIn, flight_text: Option<&str>, git_configs: &[String], moj: &str, build: &str, stamp: &str) -> BuildConfigs {
    let mut keep: BTreeSet<String> = [inp.flight.clone(), inp.run.clone()].into_iter().flatten().collect();
    keep.insert(HIL_NAME.to_string());
    let mut c = BuildConfigs { flight: inp.flight.clone(), source: inp.source.clone(), archive: format!("{moj}/{ARCHIVE_DIR}/{build}_{stamp}"), ..Default::default() };
    match (inp.flight.as_deref(), flight_text, inp.source.as_ref()) {
        (Some(f), Some(t), Some(src)) => {
            c.hil = Some(HIL_NAME.to_string());
            c.hil_text = Some(hil_text(t, f, src));
        }
        (None, ..) | (_, None, _) => c.hil_why = Some("no_flight".into()),
        (_, _, None) => {
            c.hil_why = Some("no_recording".into());
            // an old serial-HIL config under another name still goes over as the board's file
            if let Some(h) = &inp.hil {
                keep.insert(h.clone());
            }
        }
    }
    let junk = |n: &str| n.starts_with(".deleted_") || n.ends_with(".bak") || n.ends_with(".orig") || n.contains(".cfg.");
    let mut gone: BTreeSet<String> = git_configs.iter().cloned().collect();
    gone.extend(inp.listing.iter().filter(|n| !junk(n)).cloned());
    c.archived = gone.into_iter().filter(|n| !keep.contains(n)).collect();
    c.keep = keep.into_iter().collect();
    c
}

// ─────────────────────────────── after a software install ───────────────────────────────

/// What an install (a restore, a copy from another board, a build) leaves in a build's config folder.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Outcome {
    pub build: String,
    pub flight: Option<String>,
    /// `made`, `remade` (put back in step), `kept` (in step already), or none.
    pub hil: Option<String>,
    /// Why no serial-HIL config was made: `no_flight`, `no_recording` (no recording on the board to point it
    /// at), `running` (BASIR runs it; it is left as it is), `paths_missing` (its recording is not on this board).
    pub hil_why: Option<String>,
    pub archived: usize,
    pub archive: Option<String>,
}

/// Plan: build `build`'s config folder down to its two after an install: the serial-HIL config made from the
/// flight config (or made again when they differ), the rest set aside. No restart: the config BASIR runs is
/// never written.
pub fn plan_after_install(r: &ProbeReport, build: &str, station_unix: f64) -> Result<(Plan, Outcome)> {
    let b = r.build(build).ok_or_else(|| Error::NotFound(format!("build {build}")))?;
    let b = match &b.alias_of {
        Some(t) => r.build(t).ok_or_else(|| Error::NotFound(format!("build {t}")))?,
        None => b,
    };
    let mut p = actions::empty_plan(r, Action::TidyConfigs { builds: vec![b.name.clone()] });
    let mut out = Outcome { build: b.name.clone(), ..Default::default() };
    let roles = build_roles(r, b);
    let stamp = actions::chrono_stamp(station_unix);
    out.flight = roles.flight.as_ref().map(|f| f.name.clone());
    let running = derive::active_build(r).and_then(|a| a.config_real).or_else(|| roles.run.clone());
    match roles.flight.as_ref().and_then(|f| summary(r, &f.path).filter(|c| c.text.is_some()).map(|c| (f, c))) {
        None => out.hil_why = Some("no_flight".into()),
        Some((f, fc)) => {
            let ftext = fc.text.clone().unwrap_or_default();
            let fkv = cfg::parse(&ftext).kv;
            let hc = roles.hil.as_ref().and_then(|h| summary(r, &h.path));
            match (roles.hil.as_ref(), hc) {
                (Some(h), _) if running.as_deref() == Some(h.path.as_str()) => out.hil_why = Some("running".into()),
                (Some(h), Some(c)) if c.text.is_some() => {
                    let hkv = cfg::parse(c.text.as_deref().unwrap_or("")).kv;
                    let src = DataSource::of(&hkv);
                    let off = !hkv.get("hil_camera_serial.enabled").map(|v| cfg::truthy(v)).unwrap_or(false);
                    if sync_diff(&fkv, &hkv).is_empty() && off {
                        out.hil = Some("kept".into());
                    } else if !usable(r, &src) {
                        out.hil_why = Some("paths_missing".into());
                    } else {
                        let text = actions::fix_link(r, &mut p, hil_text(&ftext, &f.name, &src), Some(b));
                        let ft = FileText { path: h.path.clone(), exists: true, text: c.text.clone(), md5: c.md5.clone(), real: None, error: None };
                        p.steps.push(actions::edit(&h.path, &ft, text));
                        out.hil = Some("remade".into());
                    }
                }
                (Some(_), _) => out.hil_why = Some("paths_missing".into()),
                (None, _) => match default_source(r, &roles) {
                    Some(src) => {
                        let path = format!("{}/config/{HIL_NAME}", dir_of(b));
                        let text = actions::fix_link(r, &mut p, hil_text(&ftext, &f.name, &src), Some(b));
                        p.steps.push(Step::CreateFile { path, preview: actions::line_diff("", &text, 0).into_iter().take(40).collect(), content: text });
                        out.hil = Some("made".into());
                    }
                    None => out.hil_why = Some("no_recording".into()),
                },
            }
        }
    }
    // the rest set aside; the serial-HIL config just made is one of the two whatever the listing says
    let moves: Vec<Move> = tidy_moves(r, b, &stamp).into_iter().filter(|m| !(m.kind == "config" && m.path.ends_with(&format!("/config/{HIL_NAME}")))).collect();
    out.archived = moves.len();
    if !moves.is_empty() {
        out.archive = Some(fresh_archive_dir(r, b, &stamp));
    }
    for m in moves {
        actions::safe_path(&m.path)?;
        actions::safe_path(&m.dst)?;
        p.steps.push(Step::ArchiveMove { path: m.path, dst: m.dst, what: m.kind });
    }
    p.notes.push(note("configs.after_install", json!({"build": b.name, "flight": out.flight, "hil": out.hil, "hil_why": out.hil_why, "archived": out.archived, "archive": out.archive})));
    Ok((p, out))
}

/// Run `plan_after_install` on a board over `session` (`root`: a fake board under that folder, in tests): the
/// probe reads the builds, the plan runs as the login user, the board's audit log gets its line.
pub async fn after_install(session: &crate::ssh::Session, root: Option<String>, build: &str, who: &str) -> Result<Outcome> {
    let mut req = crate::probe::Request::extras();
    req.sections = vec!["services".into(), "builds".into()];
    req.root = root.clone();
    req.budget_s = 60.0;
    let r = crate::probe::run(session, &req).await?.report;
    let now = crate::probe::now_unix();
    let (plan, out) = plan_after_install(&r, build, now)?;
    if plan.steps.is_empty() {
        return Ok(out);
    }
    let opts = actions::RunOptions { root, dry_sudo: true, ..Default::default() };
    let res = actions::run(session, &plan, None, now, who, &opts).await;
    if !res.ok {
        return Err(Error::Other(format!("configs: {}", res.error.unwrap_or_default())));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{BuildsReport, CfgPath, ConfigArchive, ConfigDir, RunScript};

    const M: &str = "/home/vns/Desktop/moj";

    fn fixture() -> ProbeReport {
        let p = format!("{}/../../fixtures/probe_vns_full.json", env!("CARGO_MANIFEST_DIR"));
        ProbeReport::parse(&std::fs::read(p).unwrap()).unwrap()
    }

    fn summ(dir: &str, name: &str, text: &str, mtime: i64) -> ConfigSummary {
        let p = cfg::parse(text);
        let kv = p.kv.clone();
        let camera = kv.get("hil_camera_serial.enabled").map(|v| cfg::truthy(v)).unwrap_or(false);
        let mut role = None;
        let mut made_from = None;
        for l in text.lines().take(60).filter(|l| l.trim_start().starts_with('#')) {
            if l.contains("BASIR Station: serial HIL config") || l.contains("basir-role: serial-hil") {
                role = Some("serial_hil".to_string());
                made_from = l.split("made from ").nth(1).map(|s| s.split_whitespace().next().unwrap_or("").to_string());
                break;
            }
            if l.contains("basir-role: flight") {
                role = Some("flight".to_string());
            }
        }
        let label = text.lines().find_map(|l| l.split_whitespace().find(|w| crate::actions::valid_label(w)).map(String::from));
        let path = format!("{dir}/config/{name}");
        let paths: Vec<CfgPath> = kv
            .iter()
            .filter(|(_, v)| v.starts_with('/'))
            .map(|(k, v)| CfgPath { key: k.clone(), value: v.clone(), path: v.clone(), kind: "input".into(), exists: !v.contains("/nowhere"), parent_exists: None })
            .collect();
        ConfigSummary { name: name.into(), path, mtime: Some(mtime), md5: Some(format!("{:x}", md5::compute(text))), label, camera, text: Some(text.into()), kv: Some(kv), paths: Some(paths), role, made_from, ..Default::default() }
    }

    /// A board with one build `Basir_HIL_7948b22` (behind the `Basir_HIL` link) holding `cfgs`, its run script
    /// starting `run`, the service running it.
    fn board(cfgs: &[(&str, &str)], run: &str) -> ProbeReport {
        let mut r = fixture();
        let dir = format!("{M}/Basir_HIL_7948b22");
        let bl = r.builds.as_mut().unwrap();
        let mut b = bl.builds.iter().find(|b| b.name == "Basir_HIL_06314e5").unwrap().clone();
        b.name = "Basir_HIL_7948b22".into();
        b.path = dir.clone();
        b.real = Some(dir.clone());
        b.configs = cfgs.iter().enumerate().map(|(i, (n, t))| summ(&dir, n, t, 1_700_000_000 + i as i64)).collect();
        b.config_backups = vec![];
        b.config_dirs = vec![];
        b.run_script = Some(RunScript { path: format!("{dir}/run_basir_hil.sh"), vars: [("CONFIG".to_string(), format!("{M}/Basir_HIL/config/{run}"))].into(), ..Default::default() });
        bl.builds.retain(|x| x.alias_of.is_none());
        for x in bl.builds.iter_mut() {
            x.name = format!("{}_old", x.name);
            x.path = format!("{}_old", x.path);
            x.real = x.real.as_ref().map(|r| format!("{r}_old"));
            for c in x.configs.iter_mut() {
                c.path = c.path.replace("/config/", "_old/config/");
            }
            x.run_script = None;
        }
        bl.builds.insert(0, b);
        bl.builds.push(Build { name: "Basir_HIL".into(), path: format!("{M}/Basir_HIL"), is_link: true, real: Some(dir.clone()), alias_of: Some("Basir_HIL_7948b22".into()), ..Default::default() });
        r.configs = None;
        r
    }

    const FLIGHT: &str = "# Camera calibration TAKI_2026-10-27_HADI2 (calibrated 2026-10-27): this board's own camera.\n[data]\nfile = /home/vns/Desktop/moj/data/Kashan_2/timestamps.txt\nimages_dir = /home/vns/Desktop/moj/data/Kashan_2\nformat = new\nheading_offset_deg = 180.0\n\n[map]\ntiles_root = /home/vns/Desktop/moj/data/map/Sattlite/merged_all\ndem_path = /home/vns/Desktop/moj/data/map/DEM/esfahan.tif\nlens_cx = 745.47\n\n[poori]\nenabled = false\n\n[hil_camera_serial]\nenabled = true\n\n[streamer]\nport = /dev/ttyTHS1\n";

    fn hil_of(text: &str) -> String {
        hil_text(text, FLIGHT_NAME, &DataSource {
            data_file: "/home/vns/Desktop/moj/data/poori_hil/timestamps_rebased.txt".into(),
            images_dir: "/home/vns/Desktop/moj/data/Kashan_2".into(),
            tiles_root: "/home/vns/Desktop/moj/data/map/kashan".into(),
            dem_path: "/home/vns/Desktop/moj/data/map/DEM/esfahan.tif".into(),
            ..Default::default()
        })
    }

    #[test]
    fn roles_by_the_rule() {
        let hil = hil_of(FLIGHT);
        // the run script starts the flight config: flight by the run script, serial HIL by name
        let r = board(&[(FLIGHT_NAME, FLIGHT), (HIL_NAME, &hil), ("kashan_loma_nano.cfg", "[a]\nb = 1\n")], FLIGHT_NAME);
        let roles = board_roles(&r).unwrap();
        assert_eq!(roles.build, "Basir_HIL_7948b22");
        assert_eq!(roles.flight.as_ref().map(|p| (p.name.as_str(), p.by)), Some((FLIGHT_NAME, FoundBy::RunScript)));
        assert_eq!(roles.hil.as_ref().map(|p| (p.name.as_str(), p.by)), Some((HIL_NAME, FoundBy::Name)));
        assert_eq!(roles.run.as_deref(), Some(format!("{M}/Basir_HIL_7948b22/config/{FLIGHT_NAME}").as_str()), "the run config through the link");
        // the HIL runs now: the flight config is the one the HIL says it was made from, whatever its name
        let r = board(&[("taki_flight.cfg", FLIGHT), ("replay.cfg", &hil_text(FLIGHT, "taki_flight.cfg", &DataSource::default())), ("other.cfg", FLIGHT)], "replay.cfg");
        let roles = board_roles(&r).unwrap();
        assert_eq!(roles.hil.as_ref().map(|p| (p.name.as_str(), p.by)), Some(("replay.cfg", FoundBy::Marker)));
        assert_eq!(roles.flight.as_ref().map(|p| (p.name.as_str(), p.by)), Some(("taki_flight.cfg", FoundBy::MadeFrom)));
        // a hand-made serial HIL config (no header) runs: the flight config by its name
        let r = board(&[(FLIGHT_NAME, FLIGHT), (HIL_NAME, "# by hand\n[hil_camera_serial]\nenabled = false\n")], HIL_NAME);
        let roles = board_roles(&r).unwrap();
        assert_eq!(roles.flight.as_ref().map(|p| p.by), Some(FoundBy::Name));
        // a run script on a third config with the camera off: neither role; the flight config by name
        let r = board(&[(FLIGHT_NAME, FLIGHT), ("serial_hil_python_like.cfg", "[hil_camera_serial]\nenabled = false\n")], "serial_hil_python_like.cfg");
        let v = view(&r);
        assert_eq!(v.flight.as_ref().map(|c| c.name.as_str()), Some(FLIGHT_NAME));
        assert!(v.hil.is_none());
        assert_eq!(v.running_other.as_deref(), Some(format!("{M}/Basir_HIL_7948b22/config/serial_hil_python_like.cfg").as_str()));
        // a live-camera config the run script starts is the flight config, whatever its name
        let r = board(&[("hil_camera_serial.cfg", FLIGHT), (FLIGHT_NAME, FLIGHT)], "hil_camera_serial.cfg");
        assert_eq!(board_roles(&r).unwrap().flight.map(|p| p.name), Some("hil_camera_serial.cfg".into()));
        // marked by hand, and the labelled camera config as the last resort
        let r = board(&[("a.cfg", &format!("# basir-role: flight\n{FLIGHT}")), ("b.cfg", "# basir-role: serial-hil\n[x]\ny = 1\n"), ("c.cfg", "[x]\n")], "c.cfg");
        let roles = board_roles(&r).unwrap();
        assert_eq!((roles.flight.map(|p| (p.name, p.by)), roles.hil.map(|p| (p.name, p.by))), (Some(("a.cfg".into(), FoundBy::Marker)), Some(("b.cfg".into(), FoundBy::Marker))));
        let r = board(&[("old_flight.cfg", FLIGHT), ("c.cfg", "[x]\n")], "c.cfg");
        assert_eq!(board_roles(&r).unwrap().flight.map(|p| p.by), Some(FoundBy::Label));
        // the fixture board: 06314e5 runs its flight config through the link
        let r = fixture();
        let roles = board_roles(&r).unwrap();
        assert_eq!((roles.build.as_str(), roles.flight.unwrap().by), ("Basir_HIL_06314e5", FoundBy::RunScript));
    }

    #[test]
    fn the_hil_config_differs_only_in_its_data_source() {
        let hil = hil_of(FLIGHT);
        let (f, h) = (cfg::parse(FLIGHT).kv, cfg::parse(&hil).kv);
        let changed: Vec<&str> = f.keys().chain(h.keys()).filter(|k| f.get(*k) != h.get(*k)).map(|k| k.as_str()).collect::<BTreeSet<_>>().into_iter().collect();
        assert_eq!(changed, vec!["data.file", "hil_camera_serial.enabled", "map.tiles_root"], "the DEM and the images are the flight config's here");
        assert!(changed.iter().all(|k| is_data_source_key(k)));
        assert_eq!(h["hil_camera_serial.enabled"], "false");
        assert_eq!(h["data.heading_offset_deg"], "180.0", "the camera's mounting is the same in both");
        assert!(sync_diff(&f, &h).is_empty());
        // Station's header, then the flight config's own comments (its calibration label stays readable)
        assert!(hil.starts_with(&hil_header(FLIGHT_NAME)), "{hil}");
        assert!(hil.contains("\n# Camera calibration TAKI_2026-10-27_HADI2"));
        let lines_after: String = hil.lines().skip(3).collect::<Vec<_>>().join("\n");
        assert_eq!(lines_after.lines().count(), FLIGHT.lines().count(), "no line added or lost");
        // made again from its own text: one header, the same keys
        let again = hil_text(&hil, FLIGHT_NAME, &DataSource::of(&h));
        assert_eq!(again.matches("BASIR Station: serial HIL config").count(), 1);
        assert_eq!(cfg::parse(&again).kv, h);
        // a recording's format and first frame
        let src = DataSource { format: Some("new".into()), min_frame_index: Some("0".into()), ..DataSource::of(&h) };
        let k = cfg::parse(&hil_text(FLIGHT, FLIGHT_NAME, &src)).kv;
        assert_eq!((k["data.format"].as_str(), k["data.min_frame_index"].as_str()), ("new", "0"));
    }

    #[test]
    fn sync_counts_mirrored_keys_only() {
        let f = cfg::parse(FLIGHT).kv;
        let mut h = cfg::parse(&hil_of(FLIGHT)).kv;
        h.insert("poori.enabled".into(), "true".into());
        h.insert("classical.gate_c".into(), "120".into());
        h.insert("data.format".into(), "auto".into());
        h.remove("map.lens_cx");
        let d = sync_diff(&f, &h);
        let keys: Vec<&str> = d.iter().map(|x| x.key.as_str()).collect();
        assert_eq!(keys, vec!["classical.gate_c", "map.lens_cx", "poori.enabled"]);
        assert_eq!(d[1], KeyDiff { key: "map.lens_cx".into(), flight: Some("745.47".into()), hil: None });
        for k in DATA_SOURCE_KEYS {
            assert!(is_data_source_key(k));
        }
        for k in ["data.heading_offset_deg", "data.fus_units", "poori.port", "ground_speed.fx", "matcher.4.enabled"] {
            assert!(!is_data_source_key(k), "{k}");
        }
    }

    #[test]
    fn the_clean_up_moves_everything_else_and_never_the_running_config() {
        let hil = hil_of(FLIGHT);
        let mut r = board(&[(FLIGHT_NAME, FLIGHT), (HIL_NAME, &hil), ("kashan_loma_nano.cfg", "[a]\nb = 1\n"), ("base.cfg", "[map]\nx = 1\n"), ("abyek.cfg", "[a]\n")], FLIGHT_NAME);
        let b = r.builds.as_mut().unwrap().builds.iter_mut().find(|b| b.name == "Basir_HIL_7948b22").unwrap();
        b.config_backups = vec!["serial_hil_imx_flight.cfg.orig".into(), "x.cfg.20261021-162640.station.bak".into()];
        b.config_dirs = vec![ConfigDir { name: ".deleted_20261101-101010".into(), entries: 3 }, ConfigDir { name: "includes".into(), entries: 1 }];
        // the flight config includes base.cfg and a file in includes/: both stay
        let fc = b.configs.iter_mut().find(|c| c.name == FLIGHT_NAME).unwrap();
        fc.includes = vec![format!("{M}/Basir_HIL_7948b22/config/base.cfg"), format!("{M}/Basir_HIL/config/includes/cam.cfg")];
        let b = r.build("Basir_HIL_7948b22").unwrap().clone();
        let keep = keep_names(&r, &b);
        assert_eq!(keep.into_iter().collect::<Vec<_>>(), vec!["base.cfg", "includes", HIL_NAME, FLIGHT_NAME]);
        let moves = tidy_moves(&r, &b, "20261108-120000");
        let names: Vec<(&str, &str)> = moves.iter().map(|m| (m.path.rsplit('/').next().unwrap(), m.kind)).collect();
        assert_eq!(names, vec![("kashan_loma_nano.cfg", "config"), ("abyek.cfg", "config"), ("serial_hil_imx_flight.cfg.orig", "backup"), ("x.cfg.20261021-162640.station.bak", "backup"), (".deleted_20261101-101010", "folder")]);
        let arch = format!("{M}/.config_archive/Basir_HIL_7948b22_20261108-120000");
        assert!(moves.iter().all(|m| m.dst.starts_with(&format!("{arch}/")) && m.dst.ends_with(m.path.rsplit('/').next().unwrap())), "{moves:?}");
        // the running config is never moved, even when it is neither of the two (a third config BASIR runs)
        let r = board(&[(FLIGHT_NAME, FLIGHT), ("kashan_loma_nano.cfg", "[hil_camera_serial]\nenabled = false\n"), ("abyek.cfg", "[a]\n")], "kashan_loma_nano.cfg");
        let b = r.build("Basir_HIL_7948b22").unwrap().clone();
        let moved: Vec<String> = tidy_moves(&r, &b, "x").iter().map(|m| m.path.rsplit('/').next().unwrap().to_string()).collect();
        assert_eq!(moved, vec!["abyek.cfg"]);
        // the whole board: a plan, its notes, the other build's own run config kept
        let mut r = fixture();
        let v = view(&r);
        assert!(v.tidy && v.extras.len() > 100, "{}", v.extras.len());
        let mut p = actions::empty_plan(&r, Action::TidyConfigs { builds: vec![] });
        plan_tidy(&r, &mut p, &[], 1_792_600_000.0).unwrap();
        let moved: BTreeSet<&str> = p.steps.iter().filter_map(|s| match s { Step::ArchiveMove { path, .. } => Some(path.as_str()), _ => None }).collect();
        assert!(!moved.contains(format!("{M}/Basir_HIL_06314e5/config/serial_hil_imx_flight.cfg").as_str()), "the running config stays");
        assert!(!moved.contains(format!("{M}/Basir_HIL_8244240/config/serial_hil_python_like.cfg").as_str()), "the other build's run config stays");
        assert!(!moved.contains(format!("{M}/Basir_HIL_8244240/config/serial_hil_imx_flight.cfg").as_str()), "and its flight config");
        assert!(moved.contains(format!("{M}/Basir_HIL_06314e5/config/serial_hil_imx_flight.cfg.orig_source").as_str()) || r.build("Basir_HIL_06314e5").unwrap().config_backups.iter().all(|b| !b.ends_with(".orig") && !b.contains(".cfg.")));
        assert!(moved.contains(format!("{M}/Basir_HIL_06314e5/config/kashan_loma_nano.cfg").as_str()));
        assert!(p.steps.iter().all(|s| matches!(s, Step::ArchiveMove { dst, .. } if dst.contains("/.config_archive/Basir_HIL_") && dst.contains("_20261021-162640/"))));
        assert_eq!(p.notes[0].code, "configs.archive");
        assert!(!p.needs_sudo);
        // a clean board: nothing to do
        for b in r.builds.as_mut().unwrap().builds.iter_mut() {
            let other = b.name == "Basir_HIL_8244240";
            b.configs.retain(|c| c.name == FLIGHT_NAME || (other && c.name == "serial_hil_python_like.cfg"));
            b.config_backups.clear();
        }
        let v = view(&r);
        assert!(!v.tidy, "{:?}", v.extras);
        assert!(plan_tidy(&r, &mut actions::empty_plan(&r, Action::TidyConfigs { builds: vec![] }), &[], 0.0).is_err());
    }

    #[test]
    fn an_archive_comes_back_without_overwriting() {
        let mut r = board(&[(FLIGHT_NAME, FLIGHT), ("abyek.cfg", "[a]\n")], FLIGHT_NAME);
        let a = format!("{M}/.config_archive/Basir_HIL_7948b22_20261108-120000");
        r.builds.as_mut().unwrap().config_archives = vec![
            ConfigArchive { path: a.clone(), name: "Basir_HIL_7948b22_20261108-120000".into(), entries: vec![".deleted_20261101-101010".into(), "abyek.cfg".into(), "kashan.cfg".into()], count: 3, truncated: false, mtime: Some(2) },
            ConfigArchive { path: format!("{M}/.config_archive/Basir_HIL_7948b22_backups"), name: "Basir_HIL_7948b22_backups".into(), entries: vec!["x.cfg.1.station.bak".into()], count: 1, truncated: false, mtime: Some(1) },
        ];
        let v = view(&r);
        assert_eq!(v.archives.iter().map(|a| (a.kind, a.build.as_deref(), a.configs)).collect::<Vec<_>>(), vec![("set_aside", Some("Basir_HIL_7948b22"), 2), ("backups", Some("Basir_HIL_7948b22"), 0)]);
        let mut p = actions::empty_plan(&r, Action::RestoreConfigs { archive: a.clone() });
        plan_restore(&r, &mut p, &a).unwrap();
        let moves: Vec<(&str, &str)> = p.steps.iter().filter_map(|s| match s { Step::ArchiveMove { path, dst, .. } => Some((path.as_str(), dst.as_str())), _ => None }).collect();
        assert_eq!(moves.len(), 2, "abyek.cfg is in config/ again: it stays in the archive");
        assert_eq!(moves[1], (format!("{a}/kashan.cfg").as_str(), format!("{M}/Basir_HIL_7948b22/config/kashan.cfg").as_str()));
        assert!(matches!(p.steps.last(), Some(Step::RemoveEmptyDir { path }) if *path == a));
        assert!(p.notes.iter().any(|n| n.code == "configs.restore_taken"));
        let mut p = actions::empty_plan(&r, Action::RestoreConfigs { archive: String::new() });
        assert!(plan_restore(&r, &mut p, &format!("{M}/.config_archive/Basir_HIL_7948b22_backups")).is_err(), "edit copies are not brought back");
        assert!(plan_restore(&r, &mut p, "/etc").is_err());
    }

    #[test]
    fn backups_of_config_edits_go_to_the_archive() {
        assert_eq!(backups_dir(&format!("{M}/Basir_HIL_7948b22/config/serial_hil_imx_flight.cfg")).as_deref(), Some(format!("{M}/.config_archive/Basir_HIL_7948b22_backups").as_str()));
        assert_eq!(backups_dir(&format!("{M}/Basir_HIL_7948b22/run_basir_hil.sh")), None);
        assert_eq!(backups_dir("/etc/x/config/a.cfg"), None);
    }

    #[test]
    fn after_an_install_two_configs_are_left() {
        // copied from another board: 50 git configs, no serial HIL config; the recording of the flight config is here
        let mut cfgs: Vec<(String, String)> = (0..50).map(|i| (format!("kashan_{i}.cfg"), "[a]\nb = 1\n".to_string())).collect();
        cfgs.push((FLIGHT_NAME.into(), FLIGHT.into()));
        let refs: Vec<(&str, &str)> = cfgs.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        let r = board(&refs, FLIGHT_NAME);
        let (p, out) = plan_after_install(&r, "Basir_HIL", 1_792_600_000.0).unwrap();
        assert_eq!((out.build.as_str(), out.flight.as_deref(), out.hil.as_deref(), out.archived), ("Basir_HIL_7948b22", Some(FLIGHT_NAME), Some("made"), 50));
        let Some(Step::CreateFile { path, content, .. }) = p.steps.iter().find(|s| matches!(s, Step::CreateFile { .. })) else { panic!("{:?}", p.steps) };
        assert!(path.ends_with("/config/serial_hil_dataset.cfg"));
        let k = cfg::parse(content).kv;
        assert_eq!((k["hil_camera_serial.enabled"].as_str(), k["data.file"].as_str()), ("false", "/home/vns/Desktop/moj/data/Kashan_2/timestamps.txt"));
        assert!(!p.steps.iter().any(|s| matches!(s, Step::Sudo { .. } | Step::EditFile { .. })), "the running config is never written, nothing restarts");
        // a serial HIL config that drifted from the flight config is made again, its own recording kept
        let mut drift = hil_of(FLIGHT);
        drift = cfg::set_value(&drift, "map", "lens_cx", "700");
        let mut r = board(&[(FLIGHT_NAME, FLIGHT), (HIL_NAME, &drift)], FLIGHT_NAME);
        let (p, out) = plan_after_install(&r, "Basir_HIL_7948b22", 0.0).unwrap();
        assert_eq!((out.hil.as_deref(), out.archived), (Some("remade"), 0));
        let Step::EditFile { content, .. } = &p.steps[0] else { panic!() };
        let k = cfg::parse(content).kv;
        assert_eq!((k["map.lens_cx"].as_str(), k["data.file"].as_str()), ("745.47", "/home/vns/Desktop/moj/data/poori_hil/timestamps_rebased.txt"));
        // in step already: left as it is
        let r2 = board(&[(FLIGHT_NAME, FLIGHT), (HIL_NAME, &hil_of(FLIGHT))], FLIGHT_NAME);
        let (p, out) = plan_after_install(&r2, "Basir_HIL_7948b22", 0.0).unwrap();
        assert_eq!((out.hil.as_deref(), p.steps.len()), (Some("kept"), 0));
        // no recording on the board: no serial HIL config, said why
        let b = r.builds.as_mut().unwrap().builds.iter_mut().find(|b| b.name == "Basir_HIL_7948b22").unwrap();
        b.configs.retain(|c| c.name == FLIGHT_NAME);
        for x in b.configs[0].paths.iter_mut().flatten() {
            if x.key.starts_with("data.") {
                x.exists = false;
            }
        }
        let (_, out) = plan_after_install(&r, "Basir_HIL_7948b22", 0.0).unwrap();
        assert_eq!((out.hil, out.hil_why.as_deref()), (None, Some("no_recording")));
    }

    #[test]
    fn the_view_of_the_two_cards() {
        let hil = cfg::set_value(&hil_of(FLIGHT), "poori", "enabled", "true");
        let r = board(&[(FLIGHT_NAME, FLIGHT), (HIL_NAME, &hil)], FLIGHT_NAME);
        let v = view(&r);
        let f = v.flight.unwrap();
        assert!(f.active && f.camera && f.read);
        assert_eq!((f.label.as_deref(), f.calibrated.as_deref(), f.lens), (Some("TAKI_2026-10-27_HADI2"), Some("2026-10-27"), None));
        assert_eq!(f.protocol, Some("mohajer"));
        let h = v.hil.unwrap();
        assert!(!h.active && !h.camera);
        assert_eq!(h.data_file.as_deref(), Some("/home/vns/Desktop/moj/data/poori_hil/timestamps_rebased.txt"));
        assert_eq!(h.tiles_root.as_deref(), Some("/home/vns/Desktop/moj/data/map/kashan"));
        // the fixture binary does not read [poori]: MOHAJER whatever the file says
        assert_eq!(h.protocol, Some("mohajer"));
        let s = v.sync.unwrap();
        assert_eq!(s.differ.iter().map(|d| d.key.as_str()).collect::<Vec<_>>(), vec!["poori.enabled"]);
        assert!(!s.hil_camera_on);
        assert!(v.running_other.is_none());
        assert!(v.extras.iter().all(|e| e.build != "Basir_HIL_7948b22"), "the service build holds only its two");
    }

    fn ft(path: &str, text: &str) -> FileText {
        FileText { path: path.into(), exists: true, text: Some(text.into()), md5: Some(format!("{:x}", md5::compute(text))), real: None, error: None }
    }

    fn kc(k: &str, v: &str) -> actions::KeyChange {
        actions::KeyChange { key: k.into(), value: v.into() }
    }

    fn edits(p: &Plan) -> Vec<(&str, BTreeMap<String, String>)> {
        p.steps.iter().filter_map(|s| match s { Step::EditFile { path, content, .. } => Some((path.rsplit('/').next().unwrap(), cfg::parse(content).kv)), _ => None }).collect()
    }

    const DIR: &str = "/home/vns/Desktop/moj/Basir_HIL_7948b22";
    const SCRIPT: &str = "#!/bin/bash\nBASE_DIR=\"/home/vns/Desktop/moj/Basir_HIL\"\nCONFIG=\"$BASE_DIR/config/serial_hil_imx_flight.cfg\"\nexec \"$BINARY\" \"$CONFIG\" >> \"$LOGFILE\" 2>&1\n";

    #[test]
    fn a_flight_write_goes_into_both_but_the_data_source() {
        let hil = hil_of(FLIGHT);
        let r = board(&[(FLIGHT_NAME, FLIGHT), (HIL_NAME, &hil)], FLIGHT_NAME);
        let (fp, hp) = (format!("{DIR}/config/{FLIGHT_NAME}"), format!("{DIR}/config/{HIL_NAME}"));
        let files = vec![ft(&fp, FLIGHT), ft(&hp, &hil)];
        // the form says where a write goes, which keys stay apart, and the calibration it carries
        let fc = r.build("Basir_HIL_7948b22").unwrap().config(&fp).unwrap().clone();
        let form = crate::cfg_settings::evaluate(&r, &fc, None, &[]);
        assert_eq!((form.role, form.mirror_to.as_deref()), (Some(Role::Flight), Some(HIL_NAME)));
        assert_eq!(form.data_source_keys, DATA_SOURCE_KEYS.to_vec());
        assert_eq!((form.calibration.label.as_deref(), form.calibration.date.as_deref(), form.calibration.cx), (Some("TAKI_2026-10-27_HADI2"), Some("2026-10-27"), Some(745.47)));
        let hc = r.build("Basir_HIL_7948b22").unwrap().config(&hp).unwrap().clone();
        let hform = crate::cfg_settings::evaluate(&r, &hc, None, &[]);
        assert_eq!((hform.role, hform.mirror_to), (Some(Role::SerialHil), None));
        let changes = vec![kc("poori.enabled", "true"), kc("map.lens_cx", "744.1"), kc("ground_speed.fx", "951.2"), kc("classical.gate_c", "120"), kc("data.file", "/home/vns/x.txt"), kc("map.tiles_root", "/home/vns/tiles")];
        let a = Action::SetConfigValues { config: fp.clone(), changes: changes.clone(), restart: None, sync: None };
        assert_eq!(actions::files_needed(&r, &a), vec![fp.clone(), hp.clone()], "the plan reads both");
        let p = actions::plan(&r, &a, &files, 0.0).unwrap();
        let e = edits(&p);
        assert_eq!(e.iter().map(|(n, _)| *n).collect::<Vec<_>>(), vec![FLIGHT_NAME, HIL_NAME], "both in one plan");
        let (f, h) = (&e[0].1, &e[1].1);
        for (k, v) in [("poori.enabled", "true"), ("map.lens_cx", "744.1"), ("ground_speed.fx", "951.2"), ("classical.gate_c", "120")] {
            assert_eq!((f[k].as_str(), h[k].as_str()), (v, v), "{k}");
        }
        assert_eq!(f["data.file"], "/home/vns/x.txt");
        assert_eq!(h["data.file"], "/home/vns/Desktop/moj/data/poori_hil/timestamps_rebased.txt", "the serial HIL config keeps its recording");
        assert_eq!(h["map.tiles_root"], "/home/vns/Desktop/moj/data/map/kashan", "and its map");
        assert_eq!(h["hil_camera_serial.enabled"], "false");
        assert!(sync_diff(f, h).is_empty(), "in step afterwards");
        let codes: Vec<&str> = p.notes.iter().map(|n| n.code).collect();
        assert!(codes.contains(&"sync.mirrored") && codes.contains(&"sync.data_source_kept"), "{codes:?}");
        let kept = p.notes.iter().find(|n| n.code == "sync.data_source_kept").unwrap();
        assert_eq!(kept.params["keys"], json!(["data.file", "map.tiles_root"]));
        // the flight config runs: one restart after both edits
        assert!(matches!(p.steps.last(), Some(Step::Sudo { what: "restart", .. })));
        assert_eq!(p.steps.iter().filter(|s| matches!(s, Step::Sudo { .. })).count(), 1);
        // both copies of the old texts go to the archive, not into config/
        assert!(p.steps.iter().all(|s| !matches!(s, Step::EditFile { backup_dir: None, .. })));
        // asked not to: the flight config alone
        let p = actions::plan(&r, &Action::SetConfigValues { config: fp.clone(), changes: changes.clone(), restart: Some(false), sync: Some(false) }, &files, 0.0).unwrap();
        assert_eq!(edits(&p).len(), 1);
        // only data-source keys: the serial HIL config is not written at all
        let p = actions::plan(&r, &Action::SetConfigValues { config: fp.clone(), changes: vec![kc("data.file", "/home/vns/y.txt")], restart: Some(false), sync: None }, &files, 0.0).unwrap();
        assert_eq!(edits(&p).len(), 1);
        // the serial HIL config edited alone: said, the flight config untouched
        let p = actions::plan(&r, &Action::SetConfigValues { config: hp.clone(), changes: vec![kc("classical.gate_c", "121"), kc("data.file", "/home/vns/z.txt")], restart: None, sync: None }, &files, 0.0).unwrap();
        assert_eq!(edits(&p).iter().map(|(n, _)| *n).collect::<Vec<_>>(), vec![HIL_NAME]);
        let n = p.notes.iter().find(|n| n.code == "sync.hil_only").expect("said");
        assert_eq!(n.params["keys"], json!(["classical.gate_c"]));
        assert!(!p.steps.iter().any(|s| matches!(s, Step::Sudo { .. })), "the serial HIL config is not running");
    }

    #[test]
    fn a_calibration_goes_into_both() {
        let hil = hil_of(FLIGHT);
        let r = board(&[(FLIGHT_NAME, FLIGHT), (HIL_NAME, &hil)], FLIGHT_NAME);
        let (fp, hp) = (format!("{DIR}/config/{FLIGHT_NAME}"), format!("{DIR}/config/{HIL_NAME}"));
        let c = actions::Calibration { fx: 951.2, fy: 950.9, cx: 744.1, cy: 580.3, dist: vec![0.07, -0.09, 0.0, 0.0, 0.03], rms: 0.27, fov_x: 74.9, fov_y: 59.6, method: "ro".into(), views: 31, width: 1456, height: 1088, sigma_px: None, date: "2026-11-08".into() };
        let a = Action::ApplyCalibration { config: fp.clone(), label: "TAKI_2026-11-08_HADI3".into(), calibration: c };
        assert_eq!(actions::files_needed(&r, &a), vec![fp.clone(), hp.clone()]);
        let p = actions::plan(&r, &a, &[ft(&fp, FLIGHT), ft(&hp, &hil)], 0.0).unwrap();
        let e = edits(&p);
        assert_eq!(e.len(), 2);
        for (name, kv) in &e {
            assert_eq!((kv["map.lens_cx"].as_str(), kv["ground_speed.fx"].as_str(), kv["classical.cy"].as_str()), ("744.10", "951.20", "580.30"), "{name}");
        }
        assert!(sync_diff(&e[0].1, &e[1].1).is_empty());
        assert_eq!(e[1].1["data.file"], "/home/vns/Desktop/moj/data/poori_hil/timestamps_rebased.txt");
        let Step::EditFile { content, .. } = &p.steps[1] else { panic!() };
        assert!(content.starts_with("# Camera calibration TAKI_2026-11-08_HADI3 (calibrated 2026-11-08)") && content.contains(HIL_MARK), "{content}");
        assert!(p.notes.iter().any(|n| n.code == "sync.calibration"));
        assert_eq!(p.steps.iter().filter(|s| matches!(s, Step::Sudo { .. })).count(), 1);
    }

    #[test]
    fn the_serial_hil_config_is_made_from_the_flight_config() {
        let fp = format!("{DIR}/config/{FLIGHT_NAME}");
        let hp = format!("{DIR}/config/{HIL_NAME}");
        let mut r = board(&[(FLIGHT_NAME, FLIGHT)], FLIGHT_NAME);
        let vns04 = DataSource {
            data_file: "/home/vns/Desktop/moj/data/poori_hil/timestamps_rebased.txt".into(),
            images_dir: "/home/vns/Desktop/moj/data/Kashan_2".into(),
            tiles_root: "/home/vns/Desktop/moj/data/map/kashan".into(),
            dem_path: "/home/vns/Desktop/moj/data/map/DEM/esfahan.tif".into(),
            ..Default::default()
        };
        let a = Action::MakeSerialHil { recording: None, data_file: Some(vns04.data_file.clone()), images_dir: Some(vns04.images_dir.clone()), tiles_root: Some(vns04.tiles_root.clone()), dem_path: Some(vns04.dem_path.clone()), activate: false };
        let req = HilRequest { data_file: Some(&vns04.data_file), images_dir: Some(&vns04.images_dir), tiles_root: Some(&vns04.tiles_root), dem_path: Some(&vns04.dem_path), ..Default::default() };
        let (stats, cov) = make_hil_lookups(&r, &req);
        assert_eq!(stats, vec![vns04.data_file.clone(), vns04.images_dir.clone(), vns04.tiles_root.clone(), vns04.dem_path.clone()]);
        assert_eq!(cov, Some((vns04.data_file.clone(), vns04.tiles_root.clone(), vns04.dem_path.clone())));
        // the board has every path, the map and DEM cover the track
        let stat = |p: &str, kind: &str| crate::model::PathStat { path: p.into(), exists: true, kind: Some(kind.into()), ..Default::default() };
        r.stats = Some(vec![stat(&vns04.data_file, "file"), stat(&vns04.images_dir, "dir"), stat(&vns04.tiles_root, "dir"), stat(&vns04.dem_path, "file")]);
        r.coverage = Some(vec![crate::model::Coverage { path: vns04.data_file.clone(), tiles_root: vns04.tiles_root.clone(), has_position: true, points: 400, under: 400, dem_points: 100, dem_valid: 100, dem_box: Some(vec![31.0, 34.0, 50.0, 53.0]), ..Default::default() }]);
        let files = vec![ft(&fp, FLIGHT)];
        let p = actions::plan(&r, &a, &files, 0.0).unwrap();
        let Some(Step::CreateFile { path, content, .. }) = p.steps.first() else { panic!("{:?}", p.steps) };
        assert_eq!(path, &hp);
        let (f, h) = (cfg::parse(FLIGHT).kv, cfg::parse(content).kv);
        let differ: BTreeSet<&str> = f.keys().chain(h.keys()).filter(|k| f.get(*k) != h.get(*k)).map(|k| k.as_str()).collect();
        assert_eq!(differ.into_iter().collect::<Vec<_>>(), vec!["data.file", "hil_camera_serial.enabled", "map.tiles_root"], "exactly the data source differs");
        assert!(p.notes.iter().any(|n| n.code == "hil.made") && p.notes.iter().any(|n| n.code == "hil.coverage_ok"), "{:?}", p.notes);
        assert!(!p.steps.iter().any(|s| matches!(s, Step::Sudo { .. })), "not running: no restart");
        // a path not on the board: refused before anything is written
        let mut r2 = r.clone();
        r2.stats.as_mut().unwrap()[1].exists = false;
        let e = actions::plan(&r2, &a, &files, 0.0).unwrap_err().to_string();
        assert!(e.contains("not on the board") && e.contains("data.images_dir"), "{e}");
        // a folder where a file belongs is refused too
        let mut r2 = r.clone();
        r2.stats.as_mut().unwrap()[3].kind = Some("dir".into());
        assert!(actions::plan(&r2, &a, &files, 0.0).is_err());
        // a map that misses most of the track is refused; one that misses a little is said
        let mut r2 = r.clone();
        r2.coverage.as_mut().unwrap()[0].under = 200;
        assert!(actions::plan(&r2, &a, &files, 0.0).unwrap_err().to_string().contains("covers only 50 %"));
        r2.coverage.as_mut().unwrap()[0].under = 390;
        assert!(actions::plan(&r2, &a, &files, 0.0).unwrap().notes.iter().any(|n| n.code == "hil.coverage_part"));
        // made active: the run script names it, BASIR restarts on it
        let rs = format!("{DIR}/run_basir_hil.sh");
        let mut files2 = files.clone();
        files2.push(ft(&rs, SCRIPT));
        let act = Action::MakeSerialHil { recording: None, data_file: Some(vns04.data_file.clone()), images_dir: Some(vns04.images_dir.clone()), tiles_root: Some(vns04.tiles_root.clone()), dem_path: Some(vns04.dem_path.clone()), activate: true };
        assert_eq!(actions::files_needed(&r, &act), vec![fp.clone(), rs.clone()]);
        let p = actions::plan(&r, &act, &files2, 0.0).unwrap();
        let Some(Step::EditFile { path, content, .. }) = p.steps.get(1) else { panic!("{:?}", p.steps) };
        assert!(path == &rs && content.contains(&format!("CONFIG=\"{hp}\"")), "{content}");
        assert!(matches!(p.steps.last(), Some(Step::Sudo { what: "restart", .. })));
        assert!(p.notes.iter().any(|n| n.code == "hil.activated"));
    }

    #[test]
    fn a_resync_puts_the_serial_hil_config_back_in_step() {
        let fp = format!("{DIR}/config/{FLIGHT_NAME}");
        let hp = format!("{DIR}/config/{HIL_NAME}");
        let drift = cfg::set_value(&cfg::set_value(&hil_of(FLIGHT), "map", "lens_cx", "700"), "classical", "gate_c", "130");
        let r = board(&[(FLIGHT_NAME, FLIGHT), (HIL_NAME, &drift)], FLIGHT_NAME);
        assert_eq!(view(&r).sync.unwrap().differ.len(), 2);
        let a = Action::MakeSerialHil { recording: None, data_file: None, images_dir: None, tiles_root: None, dem_path: None, activate: false };
        assert_eq!(actions::files_needed(&r, &a), vec![fp.clone(), hp.clone()]);
        let p = actions::plan(&r, &a, &[ft(&fp, FLIGHT), ft(&hp, &drift)], 0.0).unwrap();
        let e = edits(&p);
        assert_eq!(e.len(), 1);
        assert!(sync_diff(&cfg::parse(FLIGHT).kv, &e[0].1).is_empty());
        assert_eq!(e[0].1["data.file"], "/home/vns/Desktop/moj/data/poori_hil/timestamps_rebased.txt", "its own recording kept");
        let n = p.notes.iter().find(|n| n.code == "hil.resync").unwrap();
        assert_eq!(n.params["keys"], json!(2));
        // in step already: nothing to do
        let hil = hil_of(FLIGHT);
        let r = board(&[(FLIGHT_NAME, FLIGHT), (HIL_NAME, &hil)], FLIGHT_NAME);
        assert!(actions::plan(&r, &a, &[ft(&fp, FLIGHT), ft(&hp, &hil)], 0.0).unwrap_err().to_string().contains("in step"));
        // a recording the board listed: a BASIR run's table is made first
        let rec = "/home/vns/Desktop/Important_temp/run_outputs/run_20260907_123456_170";
        let a = Action::MakeSerialHil { recording: Some(rec.into()), data_file: None, images_dir: None, tiles_root: None, dem_path: None, activate: false };
        let p = actions::plan(&r, &a, &[ft(&fp, FLIGHT), ft(&hp, &hil)], 0.0).unwrap();
        assert!(matches!(&p.steps[0], Step::MakeDataset { dst, .. } if *dst == format!("{rec}/timestamps_hil.txt")));
        let e = edits(&p);
        assert_eq!((e[0].1["data.file"].clone(), e[0].1["data.images_dir"].clone(), e[0].1["data.min_frame_index"].clone()), (format!("{rec}/timestamps_hil.txt"), format!("{rec}/frames"), "0".to_string()));
        assert!(p.notes.iter().any(|n| n.code == "hil.remade"));
        assert!(actions::plan(&r, &Action::MakeSerialHil { recording: Some("/home/vns/nowhere".into()), data_file: None, images_dir: None, tiles_root: None, dem_path: None, activate: false }, &[ft(&fp, FLIGHT)], 0.0).is_err());
    }

    #[test]
    fn a_source_is_checked_against_the_board() {
        let mut r = board(&[(FLIGHT_NAME, FLIGHT)], FLIGHT_NAME);
        let src = DataSource { data_file: "/home/vns/Desktop/moj/data/poori_hil/timestamps_rebased.txt".into(), images_dir: "/home/vns/Desktop/moj/data/Kashan_2".into(), tiles_root: "/home/vns/Desktop/moj/data/map/Sattlite/merged_all".into(), dem_path: "/home/vns/Desktop/moj/data/map/DEM/esfahan.tif".into(), ..Default::default() };
        let (missing, unknown) = check_source(&r, &src);
        assert!(missing.is_empty());
        assert_eq!(unknown, vec!["data.file = /home/vns/Desktop/moj/data/poori_hil/timestamps_rebased.txt"]);
        r.stats = Some(vec![
            crate::model::PathStat { path: src.data_file.clone(), exists: true, kind: Some("file".into()), ..Default::default() },
            crate::model::PathStat { path: src.images_dir.clone(), exists: true, kind: Some("file".into()), ..Default::default() },
        ]);
        let (missing, unknown) = check_source(&r, &src);
        assert_eq!(missing, vec!["data.images_dir = /home/vns/Desktop/moj/data/Kashan_2 (file)"]);
        assert!(unknown.is_empty());
        let _ = BuildsReport::default();
    }
}
