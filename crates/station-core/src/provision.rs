//! Setting up a freshly flashed board, the parts that are decisions rather than commands: what the
//! board's camera software lacks, which of the running build's files are the board's own (and must
//! survive a newer commit), how a flight config git also changed is merged, the CMake values a new build
//! is configured with, why BASIR keeps restarting, and the final "is this board ready" list.
//!
//! What the board holds comes from `probe/basir_provision.py` and the probe; the Station's
//! operations (`station::provision_ops`) run the plans these functions make.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::actions::{line_diff, Action, DiffLine};
use crate::derive::{self, SANE_CLOCK_UNIX, SERVICE};
use crate::gitsrc::Blob;
use crate::model::ProbeReport;
use crate::readiness::State;

pub const SCRIPT: &str = include_str!("../../../probe/basir_provision.py");

/// The GStreamer elements BASIR's camera pipeline needs (`nvarguscamerasrc ! nvvidconv ! ...`).
pub const ELEMENTS: [&str; 2] = ["nvarguscamerasrc", "nvvidconv"];

/// What the board's camera software is (`basir_provision.py camera`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CameraFacts {
    pub l4t: Option<String>,
    pub arch: Option<String>,
    pub gst_inspect: bool,
    pub plugin_version: Option<String>,
    pub core_version: Option<String>,
    pub camera_version: Option<String>,
    pub elements: BTreeMap<String, bool>,
    pub plugin_files: BTreeMap<String, bool>,
    pub nvargus_active: Option<String>,
    pub nvargus_enabled: Option<String>,
    pub nvargus_installed: bool,
    pub video: Vec<String>,
    pub sensor: Option<String>,
}

impl CameraFacts {
    /// `gst-inspect-1.0` finds both elements.
    pub fn plugins_ok(&self) -> bool {
        ELEMENTS.iter().all(|e| self.elements.get(*e) == Some(&true))
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DepCheck {
    pub text: String,
    pub ok: bool,
    pub have: Option<String>,
    pub field: String,
}

/// A .deb's fields and whether the board has what it depends on (`basir_provision.py debcheck`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DebCheck {
    pub ok: bool,
    pub error: Option<String>,
    pub package: Option<String>,
    pub version: Option<String>,
    pub arch: Option<String>,
    pub board_arch: Option<String>,
    pub arch_ok: bool,
    pub installed: Option<String>,
    pub depends: Vec<DepCheck>,
    pub missing: Vec<String>,
}

/// A plan note or problem: a code the UI words, with its numbers.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Note {
    pub code: String,
    pub params: BTreeMap<String, Value>,
}

pub fn note(code: &str, params: Value) -> Note {
    let params = match params {
        Value::Object(m) => m.into_iter().collect(),
        _ => BTreeMap::new(),
    };
    Note { code: code.into(), params }
}

// ─────────────────────────── the board's own files ───────────────────────────

/// What a newer build keeps from the running one.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Carry {
    /// The board changed them and git did not: copied from the running build.
    pub carry: Vec<String>,
    /// The board changed them and git did too: merged (configs) .
    pub merge: Vec<String>,
    /// The board changed them and git did too, but they are not configs: the board's file is kept, git's
    /// change is shown.
    pub keep_board: Vec<String>,
    /// Git changed them; the board had the old commit's file: git's arrives.
    pub git_changed: Vec<String>,
    /// The running build's commit is not in the repository: only configs and the run script are kept from it.
    pub old_unknown: bool,
    /// Files the build makes itself on the board (CMakeLists.txt from deploy/CMakeLists.jetson.txt): never carried.
    pub regenerated: Vec<String>,
}

fn is_cfg(rel: &str) -> bool {
    rel.ends_with(".cfg")
}

fn board_file_kind(rel: &str) -> bool {
    is_cfg(rel) || rel == "run_basir_hil.sh"
}

/// Split the files the board's running build holds differently from the new commit (`new`): the board's
/// own changes (the running build differs from its own commit `old`, and git left the file alone) are
/// carried over; where git changed the file too, configs are merged and anything else is kept from the
/// board for review. `board` is the git blob id of each file in the running build (None: not there).
pub fn classify(new: &BTreeMap<String, Blob>, old: Option<&BTreeMap<String, Blob>>, board: &BTreeMap<String, Option<String>>) -> Carry {
    let mut c = Carry { old_unknown: old.is_none(), ..Default::default() };
    let jetson = new.contains_key("deploy/CMakeLists.jetson.txt");
    for (rel, n) in new {
        if jetson && rel == "CMakeLists.txt" {
            if board.get(rel).is_some_and(|b| b.as_deref() != Some(n.sha.as_str())) {
                c.regenerated.push(rel.clone());
            }
            continue;
        }
        let git_changed = old.map(|o| o.get(rel).map(|x| x.sha != n.sha).unwrap_or(true)).unwrap_or(true);
        if git_changed && old.is_some() {
            c.git_changed.push(rel.clone());
        }
        let Some(Some(b)) = board.get(rel) else { continue };
        if *b == n.sha {
            continue;
        }
        match old {
            Some(o) => {
                let board_custom = o.get(rel).map(|x| x.sha != *b).unwrap_or(true);
                if !git_changed {
                    c.carry.push(rel.clone());
                } else if board_custom {
                    if is_cfg(rel) { c.merge.push(rel.clone()) } else { c.keep_board.push(rel.clone()) }
                }
            }
            None => {
                if is_cfg(rel) {
                    c.merge.push(rel.clone());
                } else if board_file_kind(rel) {
                    c.keep_board.push(rel.clone());
                }
            }
        }
    }
    c
}

// ─────────────────────────── configs ───────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct KeyDiff {
    pub key: String,
    pub board: Option<String>,
    pub git: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CfgMerge {
    #[serde(skip)]
    pub text: String,
    /// Sections git has that the board's file lacked, appended whole.
    pub appended: Vec<String>,
    /// Keys of the sections both have whose values differ (or that one of them lacks).
    pub differing: Vec<KeyDiff>,
    pub diff: Vec<DiffLine>,
}

/// The raw text of each `[section]` block (header to the line before the next header).
fn section_blocks(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for l in text.split_inclusive('\n') {
        let t = l.trim();
        if t.starts_with('[') && t.ends_with(']') && t.len() > 2 {
            out.push((t[1..t.len() - 1].trim().to_string(), String::new()));
        }
        if let Some(last) = out.last_mut() {
            last.1.push_str(l);
        }
    }
    out
}

/// A `[matcher.N]` block with `enabled = false`: its own `enabled` line set to false, or one added
/// under the header.
fn matcher_off(block: &str) -> String {
    let mut out = String::new();
    let mut done = false;
    for (i, l) in block.split_inclusive('\n').enumerate() {
        let t = l.trim_start();
        let key = t.split(['=', ' ', '\t']).next().unwrap_or("");
        if !done && key == "enabled" && !t.starts_with('#') {
            let indent = &l[..l.len() - t.len()];
            out.push_str(&format!("{indent}enabled           = false   # off as added; BASIR Station does not switch a new matcher on\n"));
            done = true;
            continue;
        }
        out.push_str(l);
        if i == 0 && !l.ends_with('\n') {
            out.push('\n');
        }
    }
    if !done {
        let mut lines = out.splitn(2, '\n');
        let head = lines.next().unwrap_or("");
        let rest = lines.next().unwrap_or("");
        out = format!("{head}\nenabled           = false   # off as added; BASIR Station does not switch a new matcher on\n{rest}");
    }
    out.trim_end().to_string()
}

/// The board's config with every section that git's version has and the board's lacks appended
/// (the board's file is the real flight config: its keys are never changed).
pub fn merge_cfg(board: &str, git: &str, short: &str) -> CfgMerge {
    let pb = crate::cfg::parse(board);
    let pg = crate::cfg::parse(git);
    let have: BTreeSet<&String> = pb.sections.iter().collect();
    let mut text = board.to_string();
    let mut appended = Vec::new();
    for (name, block) in section_blocks(git) {
        if have.contains(&name) || appended.contains(&name) {
            continue;
        }
        if !text.ends_with('\n') && !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&format!("\n# [{name}] added from git {short} by BASIR Station (the board's other sections are its own)\n"));
        if name.starts_with("matcher.") {
            // a matcher the flight config did not run comes in switched off: turning it on is a decision
            text.push_str(&matcher_off(block.trim_end()));
        } else {
            text.push_str(block.trim_end());
        }
        text.push('\n');
        appended.push(name);
    }
    let mut differing = Vec::new();
    let keys: BTreeSet<&String> = pb.kv.keys().chain(pg.kv.keys()).collect();
    for k in keys {
        let sec = k.rsplit_once('.').map(|(s, _)| s).unwrap_or("");
        if !have.contains(&sec.to_string()) || !pg.sections.iter().any(|s| s == sec) {
            continue;
        }
        let (b, g) = (pb.kv.get(k), pg.kv.get(k));
        if b != g {
            differing.push(KeyDiff { key: k.clone(), board: b.cloned(), git: g.cloned() });
        }
    }
    CfgMerge { diff: line_diff(board, &text, 2), text, appended, differing }
}

/// The MASIH web bridge of a build (`basir-bridge.service` runs it from the active build).
pub const BRIDGE_REL: &str = "tools/masih_web_bridge.py";
/// What the bridge's fix (BASIR b6ff39d) put in: `server.shutdown()` from another thread, so SIGTERM no longer
/// deadlocks `serve_forever()` (every stop of an older bridge waits systemd's 90 s timeout).
pub const BRIDGE_FIX: &str = "threading.Thread(target=server.shutdown";

/// The bridge of this text stops at once (None: not a bridge we know).
pub fn bridge_stops_fast(text: &str) -> Option<bool> {
    text.contains("serve_forever").then(|| text.contains(BRIDGE_FIX))
}

/// Stop basir-bridge (5 s, then SIGKILL: an older bridge deadlocks on SIGTERM; it is only the web UI bridge,
/// so killing it is safe), wait until it is down, start it again without waiting for it.
pub fn bridge_restart_cmd(unit: &str) -> String {
    format!(
        "timeout 5 systemctl stop {u} || {{ systemctl kill --signal=SIGKILL {u}; for i in 1 2 3 4 5 6 7 8 9 10; do s=$(systemctl is-active {u}); [ \"$s\" = active ] || [ \"$s\" = deactivating ] || break; sleep 1; done; }}; systemctl start --no-block {u}",
        u = unit
    )
}

/// The appended matcher sections BASIR will run (no `enabled = false` in them).
pub fn sections_turned_on(text: &str, appended: &[String]) -> Vec<String> {
    let kv = crate::cfg::parse(text).kv;
    appended.iter().filter(|s| s.starts_with("matcher.") && crate::cfg::section_enabled(&kv, s)).cloned().collect()
}

/// A run script's `CONFIG=` that names a config inside the old build: the same config inside the new
/// build (a later switch must not leave the new binary reading the old build's file).
pub fn config_in_old_build(run_script: &str, old_dir: &str) -> bool {
    let prefix = format!("{}/", old_dir.trim_end_matches('/'));
    run_script.lines().any(|l| l.trim_start().starts_with("CONFIG=") && l.contains(&prefix))
}

// ─────────────────────────── CMake ───────────────────────────

/// The cache values a new build takes from the running build's `build/CMakeCache.txt`.
pub const CACHE_KEYS: &[&str] = &[
    "OpenCV_DIR",
    "ONNXRUNTIME_INCLUDE_DIR",
    "ONNXRUNTIME_LIBRARY",
    "GDAL_INCLUDE_DIR",
    "GDAL_LIBRARY",
    "BASIR_ENABLE_DEM",
    "BASIR_ENABLE_CLASSICAL",
    "BASIR_ENABLE_EDM",
    "BASIR_ENABLE_LIGHTGLUE",
    "BASIR_ENABLE_REDI",
    "CMAKE_CUDA_COMPILER",
    "CUDAToolkit_ROOT",
    "CMAKE_CUDA_ARCHITECTURES",
    "REDI_TRT_ROOT",
    "CMAKE_BUILD_TYPE",
];

/// Values every build gets, whatever the old cache says: the Orin's GPU and a release build.
pub const FIXED: &[(&str, &str, &str)] = &[("CMAKE_CUDA_ARCHITECTURES", "STRING", "87"), ("CMAKE_BUILD_TYPE", "STRING", "Release")];

pub fn is_path_key(k: &str) -> bool {
    k.ends_with("_DIR") || k.ends_with("_LIBRARY") || k.ends_with("_COMPILER") || k.ends_with("_ROOT")
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CacheValue {
    pub key: String,
    pub value: Option<String>,
    pub ty: Option<String>,
    /// From the running build's cache (false: a fixed value, or the old cache lacks it).
    pub from_old: bool,
    /// For a path: whether it is on the board.
    pub exists: Option<bool>,
    /// The old cache's value when the Station put another in (a CUDA compiler that is not there).
    pub replaced: Option<String>,
}

/// The values of `CACHE_KEYS` for a new build: the old cache's, the fixed ones, and a CUDA compiler found
/// on the board (`nvcc`, the private CUDA tree under ~/hil_bench/trt first) where the old one is missing.
pub fn cache_values(old: &BTreeMap<String, String>, types: &BTreeMap<String, String>, exists: &BTreeMap<String, Option<String>>, nvcc: &[String]) -> Vec<CacheValue> {
    let there = |p: &str| exists.get(p).map(|x| x.is_some());
    let mut out: Vec<CacheValue> = Vec::new();
    for k in CACHE_KEYS {
        if let Some((_, ty, v)) = FIXED.iter().find(|(f, _, _)| f == k) {
            out.push(CacheValue { key: k.to_string(), value: Some(v.to_string()), ty: Some(ty.to_string()), from_old: old.get(*k).map(|o| o == v).unwrap_or(false), ..Default::default() });
            continue;
        }
        let v = old.get(*k).filter(|v| !v.is_empty() && !v.ends_with("-NOTFOUND")).cloned();
        let mut c = CacheValue { key: k.to_string(), ty: types.get(*k).cloned(), from_old: v.is_some(), value: v.clone(), ..Default::default() };
        if is_path_key(k) {
            c.exists = v.as_deref().and_then(there);
        }
        out.push(c);
    }
    // a missing CUDA compiler: the one the board has (the toolkit root follows it)
    let comp = out.iter().position(|c| c.key == "CMAKE_CUDA_COMPILER");
    if let Some(i) = comp {
        if out[i].exists != Some(true) {
            let pick = nvcc.iter().find(|n| n.contains("/hil_bench/trt/")).or_else(|| nvcc.first());
            if let Some(n) = pick {
                out[i].replaced = out[i].value.clone();
                out[i].value = Some(n.clone());
                out[i].exists = Some(true);
                out[i].ty.get_or_insert("FILEPATH".into());
                let root = n.trim_end_matches("/bin/nvcc").to_string();
                if let Some(r) = out.iter_mut().find(|c| c.key == "CUDAToolkit_ROOT") {
                    if r.exists != Some(true) {
                        r.replaced = r.value.clone();
                        r.value = Some(root);
                        r.exists = Some(true);
                        r.ty.get_or_insert("PATH".into());
                    }
                }
            }
        }
    }
    out
}

/// `-DKEY:TYPE=VALUE` for every value that has one.
pub fn cmake_args(values: &[CacheValue]) -> Vec<String> {
    values
        .iter()
        .filter_map(|c| {
            let v = c.value.as_ref()?;
            Some(match &c.ty {
                Some(t) if !t.is_empty() && t != "UNINITIALIZED" => format!("-D{}:{}={}", c.key, t, v),
                _ => format!("-D{}={}", c.key, v),
            })
        })
        .collect()
}

/// What the new cache must hold after configuring: the value of each key the build asked for.
pub fn expect_cache(values: &[CacheValue]) -> BTreeMap<String, String> {
    values.iter().filter_map(|c| Some((c.key.clone(), c.value.clone()?))).collect()
}

/// The CUDA compiler's bin folder (it goes first in PATH while CMake and make run).
pub fn cuda_bin(values: &[CacheValue]) -> Option<String> {
    values.iter().find(|c| c.key == "CMAKE_CUDA_COMPILER").and_then(|c| c.value.as_deref()).and_then(|p| p.rsplit_once('/')).map(|(d, _)| d.to_string())
}

// ─────────────────────────── why BASIR keeps restarting ───────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PathState {
    pub key: String,
    pub value: String,
    pub path: String,
    pub exists: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct RestartLoop {
    pub restarts: i64,
    pub active: Option<String>,
    pub sub: Option<String>,
    /// The inputs of the active config that are not on the board (map tiles, DEM, models...).
    pub missing: Vec<PathState>,
    pub binary_missing: bool,
    pub config_missing: bool,
}

fn active_kv_paths(r: &ProbeReport) -> (Option<String>, Vec<PathState>) {
    let a = derive::active_build(r);
    let cfg = crate::warnings::active_config(r, a.as_ref());
    let paths = cfg
        .and_then(|c| c.paths.as_ref())
        .map(|ps| ps.iter().filter(|p| p.kind == "input").map(|p| PathState { key: p.key.clone(), value: p.value.clone(), path: p.path.clone(), exists: p.exists }).collect())
        .unwrap_or_default();
    (a.and_then(|a| a.config_real), paths)
}

/// basir-hil restarting over and over (systemd's counter climbs while BASIR exits right after "Loaded
/// config"), and what the active config names that is not on the board.
pub fn restart_loop(r: &ProbeReport) -> Option<RestartLoop> {
    let u = r.unit(SERVICE).filter(|u| u.installed())?;
    let a = derive::active_build(r);
    let running_s = match (a.as_ref().and_then(|a| a.running_pid), r.identity.as_ref().and_then(|i| i.uptime_s)) {
        (Some(pid), Some(up)) => r.processes.as_ref().and_then(|p| p.watched.iter().find(|x| x.pid == pid)).map(|p| up - p.start_s),
        _ => None,
    };
    let stable = u.is_active() && u.sub.as_deref() == Some("running") && running_s.is_some_and(|s| s > 30.0);
    let restarting = u.sub.as_deref() == Some("auto-restart") || u.active.as_deref() == Some("activating") || (u.active.as_deref() == Some("failed") && u.restarts > 0);
    if stable || !(restarting || u.restarts >= 5) {
        return None;
    }
    let (config, paths) = active_kv_paths(r);
    let build = a.as_ref().and_then(|a| a.unit_build.as_deref()).and_then(|n| r.build(n));
    let binary_missing = build.map(|b| b.main_binary().map(|x| !x.exec || x.size == 0).unwrap_or(true)).unwrap_or(true);
    let config_missing = config.as_deref().map(|c| !r.builds().iter().flat_map(|b| b.configs.iter()).any(|x| x.path == c && x.error.is_none())).unwrap_or(true);
    Some(RestartLoop { restarts: u.restarts, active: u.active.clone(), sub: u.sub.clone(), missing: paths.into_iter().filter(|p| !p.exists).collect(), binary_missing, config_missing })
}

/// The active config's map, DEM and model paths, with what the board holds that could be used instead.
#[derive(Debug, Clone, Serialize, Default)]
pub struct ConfigPaths {
    pub config: Option<String>,
    pub tiles_root: Option<PathState>,
    pub dem: Option<PathState>,
    pub models: Vec<PathState>,
    /// Other inputs of the config that are missing.
    pub other_missing: Vec<PathState>,
    /// Tile folders on the board with zoom-18 tiles.
    pub tile_candidates: Vec<String>,
    /// DEM files on the board.
    pub dem_candidates: Vec<String>,
}

pub fn config_paths(r: &ProbeReport) -> ConfigPaths {
    let (config, paths) = active_kv_paths(r);
    let take = |k: &str| paths.iter().find(|p| p.key == k).cloned();
    let models: Vec<PathState> = paths.iter().filter(|p| [".onnx", ".engine", ".plan"].iter().any(|e| p.path.ends_with(e))).cloned().collect();
    let other_missing = paths.iter().filter(|p| !p.exists && p.key != "map.tiles_root" && p.key != "map.dem_path" && !models.iter().any(|m| m.key == p.key)).cloned().collect();
    let data = r.data.as_ref();
    let mut tile_candidates: Vec<String> = data.map(|d| d.tiles.iter().filter(|t| t.exists && t.zooms.get("18").map(|z| z.columns > 0).unwrap_or(false)).map(|t| t.root.clone()).collect()).unwrap_or_default();
    tile_candidates.dedup();
    let dem_candidates = data.map(|d| d.dem.iter().filter(|x| x.exists).map(|x| x.path.clone()).collect()).unwrap_or_default();
    ConfigPaths { config, tiles_root: take("map.tiles_root"), dem: take("map.dem_path"), models, other_missing, tile_candidates, dem_candidates }
}

// ─────────────────────────── what a restore left behind ───────────────────────────

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Leftover {
    pub path: String,
    /// `folder`, `file` or `unit_copy`
    pub kind: String,
    pub bytes: u64,
    pub entries: u64,
    pub partial: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct NotOwned {
    pub path: String,
    pub owner_uid: i64,
    pub others: u64,
    pub example: Option<String>,
}

/// Only what a restore or a build set aside is ever deleted: a `.prev_` folder in the user's home or a
/// moj folder, or a `.basir-<stamp>` copy of a unit file.
pub fn removable(path: &str, home: &str) -> bool {
    let plain = path.starts_with('/') && !path.contains("/../") && !path.ends_with("/..") && path.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+@".contains(c));
    if !plain {
        return false;
    }
    let name = path.rsplit('/').next().unwrap_or("");
    let parent = path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let home = home.trim_end_matches('/');
    let in_place = parent == home || parent.ends_with("/moj") && parent.starts_with(&format!("{home}/"));
    (in_place && name.contains(".prev_") && !name.starts_with('.')) || (parent == "/etc/systemd/system" && name.contains(".service.basir-"))
}

/// The folders in the user's home that must be the user's after a restore: those the archive replaces
/// whole and those an earlier restore was found to leave as root's.
pub fn home_folders(home: &str) -> Vec<String> {
    let h = home.trim_end_matches('/');
    ["hil_bench", "Desktop/moj/libs", "Desktop/moj/runtime_libs", "Desktop/moj/LoMa", "Desktop/moj/gdal_dev", "tools", ".basir_station"].iter().map(|r| format!("{h}/{r}")).collect()
}

// ─────────────────────────── is this board ready? ───────────────────────────

/// What fixes a red item of the final check.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Fix {
    /// An ordinary planned action.
    Action { action: Action },
    /// A step of the wizard.
    Step { step: &'static str },
    /// Restart BASIR's services (planned).
    Restart,
    /// Hand these folders back to the user (planned, sudo chown -R).
    Ownership { paths: Vec<String> },
}

#[derive(Debug, Clone, Serialize)]
pub struct ReadyItem {
    pub id: &'static str,
    pub state: State,
    pub params: BTreeMap<String, Value>,
    pub fix: Option<Fix>,
}

fn item(id: &'static str, state: State, params: Value, fix: Option<Fix>) -> ReadyItem {
    let params = match params {
        Value::Object(m) => m.into_iter().collect(),
        _ => BTreeMap::new(),
    };
    let fix = if state == State::Ok { None } else { fix };
    ReadyItem { id, state, params, fix }
}

/// The board, at the end of the wizard: BASIR's services up and on the intended build, the camera's
/// software, every file the active config reads, MOHAJER's UART free, the power mode, the clock, and the
/// user's folders. `expect` is the commit the wizard installed (None: whatever runs is fine).
pub fn final_check(r: &ProbeReport, cam: Option<&CameraFacts>, not_owned: Option<&[NotOwned]>, expect: Option<&str>, station_unix: f64) -> Vec<ReadyItem> {
    let mut v = Vec::new();
    let a = derive::active_build(r);
    let hil = r.unit(SERVICE).filter(|u| u.installed());
    let bridge = r.unit("basir-bridge.service").filter(|u| u.installed());
    let lp = restart_loop(r);
    // 1. the services
    let up = |u: Option<&crate::model::Unit>| u.map(|u| u.is_active() && u.sub.as_deref() == Some("running")).unwrap_or(false);
    let enabled = |u: Option<&crate::model::Unit>| u.map(|u| u.is_enabled()).unwrap_or(false);
    let svc_state = if r.services.is_none() {
        State::Unknown
    } else if hil.is_none() || bridge.is_none() || lp.is_some() || !up(hil) {
        State::Fail
    } else if !up(bridge) || !enabled(hil) || !enabled(bridge) {
        State::Warn
    } else {
        State::Ok
    };
    let svc_fix = if hil.is_none() || bridge.is_none() {
        Some(Fix::Step { step: "software" })
    } else if lp.as_ref().is_some_and(|l| !l.missing.is_empty()) {
        Some(Fix::Step { step: "maps" })
    } else if !enabled(hil) || !enabled(bridge) {
        Some(Fix::Action { action: Action::EnableServices })
    } else {
        Some(Fix::Restart)
    };
    v.push(item(
        "services",
        svc_state,
        json!({"basir_hil": hil.and_then(|u| u.sub.clone()), "basir_bridge": bridge.and_then(|u| u.sub.clone()), "restarts": hil.map(|u| u.restarts),
               "looping": lp.is_some(), "missing": lp.as_ref().map(|l| l.missing.iter().map(|m| m.path.clone()).collect::<Vec<_>>())}),
        svc_fix,
    ));
    // 2. the intended build is the one running
    let running = a.as_ref().and_then(|x| x.running_build.clone());
    let unit_build = a.as_ref().and_then(|x| x.unit_build.clone());
    let commit = unit_build.as_deref().and_then(|n| r.build(n)).and_then(|b| b.commit());
    let want_ok = expect.is_none_or(|e| commit.as_deref().is_some_and(|c| c.starts_with(e) || e.starts_with(c)));
    let deleted = a.as_ref().map(|x| x.running_exe_deleted).unwrap_or(false);
    let build_state = if r.builds.is_none() {
        State::Unknown
    } else if unit_build.is_none() || !want_ok {
        State::Fail
    } else if running.is_none() || running != unit_build || deleted {
        State::Warn
    } else {
        State::Ok
    };
    v.push(item(
        "build",
        build_state,
        json!({"build": unit_build, "running": running, "commit": commit.map(|c| c.chars().take(7).collect::<String>()), "expect": expect, "exe": a.as_ref().and_then(|x| x.running_exe.clone()), "deleted": deleted}),
        Some(if !want_ok || unit_build.is_none() { Fix::Step { step: "software" } } else { Fix::Restart }),
    ));
    // 3. the camera's software and sensor
    let cam_state = match cam {
        None => State::Unknown,
        Some(c) if c.plugins_ok() => State::Ok,
        Some(_) => State::Fail,
    };
    v.push(item(
        "camera_plugin",
        cam_state,
        json!({"elements": cam.map(|c| c.elements.clone()), "version": cam.and_then(|c| c.plugin_version.clone()), "l4t": cam.and_then(|c| c.l4t.clone())}),
        Some(Fix::Step { step: "camera_driver" }),
    ));
    let video = r.devices.as_ref().map(|d| d.video.clone()).unwrap_or_default();
    let imx = video.iter().any(|x| x.name.as_deref().unwrap_or("").to_ascii_lowercase().contains("imx296")) || cam.and_then(|c| c.sensor.as_ref()).is_some();
    v.push(item("camera_sensor", if r.devices.is_none() { State::Unknown } else if imx { State::Ok } else { State::Fail }, json!({"video": video.iter().map(|x| x.path.clone()).collect::<Vec<_>>()}), Some(Fix::Step { step: "camera_driver" })));
    // 4. what the active config reads
    let cp = config_paths(r);
    let st = |p: &Option<PathState>| match p {
        None => State::Unknown,
        Some(p) if p.exists => State::Ok,
        Some(_) => State::Fail,
    };
    let z18 = cp.tiles_root.as_ref().and_then(|t| r.data.as_ref().and_then(|d| d.tiles.iter().find(|x| x.root == t.path)).and_then(|x| x.zooms.get("18")).map(|z| z.columns));
    let map_state = match st(&cp.tiles_root) {
        State::Ok if z18 == Some(0) => State::Fail,
        s => s,
    };
    v.push(item("map", map_state, json!({"path": cp.tiles_root.as_ref().map(|p| p.path.clone()), "zoom18_columns": z18}), Some(Fix::Step { step: "maps" })));
    v.push(item("dem", st(&cp.dem), json!({"path": cp.dem.as_ref().map(|p| p.path.clone())}), Some(Fix::Step { step: "dem" })));
    let models_missing: Vec<String> = cp.models.iter().filter(|m| !m.exists).map(|m| m.path.clone()).collect();
    v.push(item(
        "models",
        if cp.config.is_none() { State::Unknown } else if !models_missing.is_empty() { State::Fail } else { State::Ok },
        json!({"count": cp.models.len(), "missing": models_missing}),
        Some(Fix::Step { step: "software" }),
    ));
    if !cp.other_missing.is_empty() {
        v.push(item("inputs", State::Warn, json!({"missing": cp.other_missing.iter().map(|m| format!("{} = {}", m.key, m.path)).collect::<Vec<_>>()}), Some(Fix::Step { step: "config" })));
    }
    // 5. MOHAJER's UART: there, no login prompt on it, open to the user
    let port = crate::setup::mohajer_port(r);
    let dev = port.as_ref().and_then(|p| r.devices.as_ref().and_then(|d| d.serial.iter().find(|s| &s.path == p)));
    let getty = port.as_ref().and_then(|p| r.devices.as_ref().and_then(|d| d.gettys.iter().find(|g| &g.tty == p)));
    let dialout = r.identity.as_ref().map(|i| i.groups.iter().any(|g| g == "dialout")).unwrap_or(false);
    v.push(item(
        "uart",
        if r.devices.is_none() { State::Unknown } else if dev.is_none() || getty.is_some() { State::Fail } else if !dialout { State::Warn } else { State::Ok },
        json!({"port": port, "getty": getty.and_then(|g| g.unit.clone()), "dialout": dialout}),
        dev.map(|_| Fix::Action { action: Action::PrepareUart }),
    ));
    // 6. power
    let pm = r.health.as_ref().map(|h| &h.power_mode);
    let best = pm.and_then(|p| p.modes.iter().map(|m| m.name.clone()).find(|n| n.contains("MAXN")));
    let now = pm.and_then(|p| p.name.clone());
    v.push(item(
        "power",
        match (&now, &best) {
            (Some(n), Some(b)) if n != b => State::Warn,
            (Some(_), _) => State::Ok,
            _ => State::Unknown,
        },
        json!({"mode": now, "best": best}),
        best.map(|mode| Fix::Action { action: Action::SetPowerMode { mode } }),
    ));
    // 7. the clock
    let t = r.identity.as_ref().and_then(|i| i.time_unix);
    v.push(item(
        "clock",
        match t {
            None => State::Unknown,
            Some(t) if t < SANE_CLOCK_UNIX || (t - station_unix).abs() > 120.0 => State::Fail,
            Some(t) if (t - station_unix).abs() > 10.0 => State::Warn,
            _ => State::Ok,
        },
        json!({"skew_s": t.map(|t| (t - station_unix).round())}),
        Some(Fix::Action { action: Action::SetClock }),
    ));
    // 8. the user's folders
    if let Some(n) = not_owned {
        v.push(item(
            "folders",
            if n.is_empty() { State::Ok } else { State::Fail },
            json!({"paths": n.iter().map(|x| x.path.clone()).collect::<Vec<_>>(), "count": n.iter().map(|x| x.others).sum::<u64>()}),
            Some(Fix::Ownership { paths: n.iter().map(|x| x.path.clone()).collect() }),
        ));
    }
    v
}

/// Ready when nothing is red.
pub fn ready(items: &[ReadyItem]) -> bool {
    items.iter().all(|i| i.state != State::Fail)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blob(s: &str) -> Blob {
        Blob { mode: "100644".into(), sha: s.into() }
    }

    fn tree(v: &[(&str, &str)]) -> BTreeMap<String, Blob> {
        v.iter().map(|(p, s)| (p.to_string(), blob(s))).collect()
    }

    #[test]
    fn the_boards_own_files_are_found_like_by_hand() {
        // 06314e5 -> main: git changed the flight config and main.cpp; the board changed both configs and the run script
        let old = tree(&[("config/serial_hil_imx_flight.cfg", "f0"), ("config/serial_hil_python_like.cfg", "p0"), ("run_basir_hil.sh", "r0"), ("src/main.cpp", "m0"), ("CMakeLists.txt", "c0"), ("deploy/CMakeLists.jetson.txt", "j0")]);
        let new = tree(&[("config/serial_hil_imx_flight.cfg", "f1"), ("config/serial_hil_python_like.cfg", "p0"), ("run_basir_hil.sh", "r0"), ("src/main.cpp", "m1"), ("CMakeLists.txt", "c0"), ("src/new.cpp", "n1"), ("deploy/CMakeLists.jetson.txt", "j0")]);
        let board: BTreeMap<String, Option<String>> = [
            ("config/serial_hil_imx_flight.cfg", Some("fB")),
            ("config/serial_hil_python_like.cfg", Some("pB")),
            ("run_basir_hil.sh", Some("rB")),
            ("src/main.cpp", Some("m0")),
            ("CMakeLists.txt", Some("jetson")),
            ("src/new.cpp", None),
            ("deploy/CMakeLists.jetson.txt", Some("j0")),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.map(String::from)))
        .collect();
        let c = classify(&new, Some(&old), &board);
        // CMakeLists.txt differs only because the Jetson one was copied over it: the build makes it again
        assert_eq!(c.carry, vec!["config/serial_hil_python_like.cfg", "run_basir_hil.sh"]);
        assert_eq!(c.regenerated, vec!["CMakeLists.txt"]);
        let mut plain = new.clone();
        plain.remove("deploy/CMakeLists.jetson.txt");
        let cp = classify(&plain, Some(&old), &board);
        assert_eq!(cp.carry, vec!["CMakeLists.txt", "config/serial_hil_python_like.cfg", "run_basir_hil.sh"], "without a Jetson CMakeLists the board's is its own");
        assert_eq!(c.merge, vec!["config/serial_hil_imx_flight.cfg"]);
        assert!(c.keep_board.is_empty());
        assert_eq!(c.git_changed, vec!["config/serial_hil_imx_flight.cfg", "src/main.cpp", "src/new.cpp"]);
        assert!(!c.old_unknown);
        // the old commit unknown: only configs and the run script are the board's
        let u = classify(&new, None, &board);
        assert!(u.old_unknown && u.carry.is_empty());
        assert_eq!(u.merge, vec!["config/serial_hil_imx_flight.cfg", "config/serial_hil_python_like.cfg"]);
        assert_eq!(u.keep_board, vec!["run_basir_hil.sh"]);
    }

    #[test]
    fn a_flight_config_keeps_its_keys_and_gets_new_sections() {
        let board = "# TAKI_2026-10-18_HADI1\n[map]\nlens_cx = 745.5\ntiles_root = /home/vns/Desktop/moj/data/map/x\n\n[matcher.4]\ntype = loma_trt\n";
        let git = "[map]\nlens_cx = 713.6\nmin_zoom = 18\n\n[matcher.2]\ntype = lightglue\n\n[poori]\nenabled = false\nbaud = 115200\n";
        let m = merge_cfg(board, git, "4b72589");
        assert_eq!(m.appended, vec!["matcher.2", "poori"]);
        assert!(m.text.starts_with(board), "the board's file is kept as it is");
        assert!(m.text.contains("\n[poori]\nenabled = false\nbaud = 115200\n"));
        assert!(m.text.contains("added from git 4b72589"));
        // a matcher the board did not run comes in off, with or without its own enabled line
        assert!(sections_turned_on(&m.text, &m.appended).is_empty(), "{}", m.text);
        assert_eq!(crate::cfg::parse(&m.text).kv["matcher.2.enabled"], "false");
        let on = merge_cfg(board, "[matcher.3]\nenabled = true\ntype = sift\n", "x");
        assert!(sections_turned_on(&on.text, &on.appended).is_empty(), "{}", on.text);
        assert_eq!(crate::cfg::parse(&on.text).kv["matcher.3.type"], "sift");
        assert!(crate::cfg::parse(&on.text).duplicates.is_empty());
        let p = crate::cfg::parse(&m.text);
        assert_eq!(p.kv["map.lens_cx"], "745.5");
        assert_eq!(p.kv["poori.baud"], "115200");
        assert!(p.duplicates.is_empty());
        assert_eq!(m.differing, vec![
            KeyDiff { key: "map.lens_cx".into(), board: Some("745.5".into()), git: Some("713.6".into()) },
            KeyDiff { key: "map.min_zoom".into(), board: None, git: Some("18".into()) },
            KeyDiff { key: "map.tiles_root".into(), board: Some("/home/vns/Desktop/moj/data/map/x".into()), git: None },
        ]);
        assert!(m.diff.iter().any(|d| d.op == '+' && d.text == "[poori]"));
        assert!(!m.diff.iter().any(|d| d.op == '-'));
        // nothing new: the board's file as it is
        let same = merge_cfg(board, "[map]\nlens_cx = 1\n", "x");
        assert_eq!(same.text, board);
        assert!(same.appended.is_empty());
        assert!(config_in_old_build("CONFIG=\"/home/vns/Desktop/moj/Basir_HIL_06314e5/config/a.cfg\"\n", "/home/vns/Desktop/moj/Basir_HIL_06314e5"));
        assert!(!config_in_old_build("CONFIG=\"$BASE_DIR/config/a.cfg\"\n", "/home/vns/Desktop/moj/Basir_HIL_06314e5"));
    }

    #[test]
    fn cmake_gets_the_old_values_and_a_cuda_that_is_there() {
        let old: BTreeMap<String, String> = [
            ("OpenCV_DIR", "/home/vns/Desktop/moj/libs/opencv/lib/cmake/opencv4"),
            ("GDAL_LIBRARY", "/home/vns/Desktop/moj/gdal_dev/lib/libgdal.so"),
            ("BASIR_ENABLE_REDI", "ON"),
            ("BASIR_ENABLE_EDM", "OFF"),
            ("CMAKE_CUDA_COMPILER", "/usr/local/cuda-12.6/bin/nvcc"),
            ("CUDAToolkit_ROOT", "/usr/local/cuda-12.6"),
            ("CMAKE_CUDA_ARCHITECTURES", "native"),
            ("REDI_TRT_ROOT", "GDAL-NOTFOUND"),
            ("CMAKE_BUILD_TYPE", "Debug"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let types: BTreeMap<String, String> = [("OpenCV_DIR", "PATH"), ("BASIR_ENABLE_REDI", "BOOL"), ("GDAL_LIBRARY", "FILEPATH")].into_iter().map(|(k, v)| (k.into(), v.into())).collect();
        let exists: BTreeMap<String, Option<String>> = [
            ("/home/vns/Desktop/moj/libs/opencv/lib/cmake/opencv4", Some("dir")),
            ("/home/vns/Desktop/moj/gdal_dev/lib/libgdal.so", Some("file")),
            ("/usr/local/cuda-12.6/bin/nvcc", None),
            ("/usr/local/cuda-12.6", None),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.map(String::from)))
        .collect();
        let nvcc = vec!["/home/vns/hil_bench/trt/cuda-12.6/bin/nvcc".to_string()];
        let v = cache_values(&old, &types, &exists, &nvcc);
        let get = |k: &str| v.iter().find(|c| c.key == k).unwrap().clone();
        assert_eq!(get("CMAKE_CUDA_ARCHITECTURES").value.as_deref(), Some("87"));
        assert_eq!(get("CMAKE_BUILD_TYPE").value.as_deref(), Some("Release"));
        assert_eq!(get("OpenCV_DIR").exists, Some(true));
        let c = get("CMAKE_CUDA_COMPILER");
        assert_eq!(c.value.as_deref(), Some("/home/vns/hil_bench/trt/cuda-12.6/bin/nvcc"));
        assert_eq!(c.replaced.as_deref(), Some("/usr/local/cuda-12.6/bin/nvcc"));
        assert_eq!(get("CUDAToolkit_ROOT").value.as_deref(), Some("/home/vns/hil_bench/trt/cuda-12.6"));
        assert_eq!(get("REDI_TRT_ROOT").value, None, "a NOTFOUND value is not passed on");
        assert_eq!(get("ONNXRUNTIME_LIBRARY").from_old, false);
        let args = cmake_args(&v);
        assert!(args.contains(&"-DOpenCV_DIR:PATH=/home/vns/Desktop/moj/libs/opencv/lib/cmake/opencv4".to_string()));
        assert!(args.contains(&"-DBASIR_ENABLE_REDI:BOOL=ON".to_string()));
        assert!(args.contains(&"-DCMAKE_CUDA_ARCHITECTURES:STRING=87".to_string()));
        assert!(args.contains(&"-DCMAKE_CUDA_COMPILER:FILEPATH=/home/vns/hil_bench/trt/cuda-12.6/bin/nvcc".to_string()));
        assert!(!args.iter().any(|a| a.contains("REDI_TRT_ROOT")));
        assert_eq!(cuda_bin(&v).as_deref(), Some("/home/vns/hil_bench/trt/cuda-12.6/bin"));
        assert_eq!(expect_cache(&v)["BASIR_ENABLE_EDM"], "OFF");
    }

    #[test]
    fn an_old_bridge_is_told_apart_and_killed_after_five_seconds() {
        let old = "def main():\n    def stop(*_):\n        server.shutdown()\n    server.serve_forever()\n";
        let fixed = "def main():\n    def stop(*_):\n        threading.Thread(target=server.shutdown, daemon=True).start()\n    server.serve_forever()\n";
        assert_eq!(bridge_stops_fast(old), Some(false));
        assert_eq!(bridge_stops_fast(fixed), Some(true));
        assert_eq!(bridge_stops_fast("print(1)\n"), None);
        let c = bridge_restart_cmd("basir-bridge.service");
        assert!(c.starts_with("timeout 5 systemctl stop basir-bridge.service || { systemctl kill --signal=SIGKILL basir-bridge.service;"), "{c}");
        assert!(c.ends_with("systemctl start --no-block basir-bridge.service"), "{c}");
    }

    #[test]
    fn only_set_aside_copies_are_removable() {
        let h = "/home/vns";
        assert!(removable("/home/vns/Desktop/moj/Basir_HIL_06314e5.prev_1762500000", h));
        assert!(removable("/home/vns/hil_bench.prev_1762500000", h));
        assert!(removable("/etc/systemd/system/basir-hil.service.basir-1762500000", h));
        assert!(!removable("/home/vns/Desktop/moj/Basir_HIL_06314e5", h));
        assert!(!removable("/home/vns/Desktop/moj/x.prev_1/../../..", h));
        assert!(!removable("/etc/passwd.prev_1", h));
        assert!(!removable("/home/vns/Desktop/other/a.prev_1", h));
        assert!(!removable("/home/vns/Desktop/moj/a b.prev_1", h));
        assert!(!removable("/etc/systemd/system/basir-hil.service", h));
        assert!(home_folders("/home/vns/").contains(&"/home/vns/hil_bench".to_string()));
    }

    fn fixture() -> ProbeReport {
        let p = format!("{}/../../fixtures/probe_vns_full.json", env!("CARGO_MANIFEST_DIR"));
        ProbeReport::parse(&std::fs::read(p).unwrap()).unwrap()
    }

    fn state(v: &[ReadyItem], id: &str) -> State {
        v.iter().find(|i| i.id == id).unwrap_or_else(|| panic!("{id}")).state
    }

    #[test]
    fn a_restart_loop_names_what_is_missing() {
        let mut r = fixture();
        assert!(restart_loop(&r).is_none(), "vns runs steadily");
        let u = r.services.as_mut().unwrap().units.iter_mut().find(|u| u.name.as_deref() == Some(SERVICE)).unwrap();
        u.active = Some("activating".into());
        u.sub = Some("auto-restart".into());
        u.restarts = 200;
        u.main_pid = 0;
        // the flight config's map is not on this board
        for b in r.builds.as_mut().unwrap().builds.iter_mut() {
            for c in b.configs.iter_mut() {
                for p in c.paths.iter_mut().flatten() {
                    if p.key == "map.tiles_root" || p.key == "map.dem_path" {
                        p.exists = false;
                    }
                }
            }
        }
        let l = restart_loop(&r).expect("a loop");
        assert_eq!(l.restarts, 200);
        let keys: Vec<&str> = l.missing.iter().map(|m| m.key.as_str()).collect();
        assert!(keys.contains(&"map.tiles_root") && keys.contains(&"map.dem_path"), "{keys:?}");
        let t = r.identity.as_ref().unwrap().time_unix.unwrap();
        let v = final_check(&r, None, None, None, t);
        assert_eq!(state(&v, "services"), State::Fail);
        assert!(matches!(v.iter().find(|i| i.id == "services").unwrap().fix, Some(Fix::Step { step: "maps" })));
        assert_eq!(state(&v, "map"), State::Fail);
        assert_eq!(state(&v, "dem"), State::Fail);
        assert!(!ready(&v));
        let cp = config_paths(&r);
        assert!(!cp.tiles_root.unwrap().exists);
    }

    #[test]
    fn the_final_check_of_a_working_board() {
        let r = fixture();
        let t = r.identity.as_ref().unwrap().time_unix.unwrap();
        let mut cam = CameraFacts::default();
        cam.elements.insert("nvarguscamerasrc".into(), true);
        cam.elements.insert("nvvidconv".into(), true);
        let v = final_check(&r, Some(&cam), Some(&[]), None, t);
        assert_eq!(state(&v, "camera_plugin"), State::Ok);
        assert_eq!(state(&v, "camera_sensor"), State::Ok);
        assert_eq!(state(&v, "map"), State::Ok);
        assert_eq!(state(&v, "dem"), State::Ok);
        assert_eq!(state(&v, "models"), State::Ok);
        assert_eq!(state(&v, "clock"), State::Ok);
        assert_eq!(state(&v, "folders"), State::Ok);
        assert!(v.iter().filter(|i| i.state == State::Ok).all(|i| i.fix.is_none()));
        // the plugin missing (the sample rootfs), and another commit than the one the wizard installed
        cam.elements.insert("nvarguscamerasrc".into(), false);
        let v = final_check(&r, Some(&cam), Some(&[NotOwned { path: "/home/vns/hil_bench".into(), owner_uid: 0, others: 12, example: None }]), Some("4b72589"), t + 500.0);
        assert_eq!(state(&v, "camera_plugin"), State::Fail);
        assert_eq!(state(&v, "build"), State::Fail);
        assert!(matches!(v.iter().find(|i| i.id == "build").unwrap().fix, Some(Fix::Step { step: "software" })));
        assert_eq!(state(&v, "clock"), State::Fail);
        assert!(matches!(&v.iter().find(|i| i.id == "folders").unwrap().fix, Some(Fix::Ownership { paths }) if paths == &vec!["/home/vns/hil_bench".to_string()]));
        assert!(!ready(&v));
        let commit = r.build("Basir_HIL_06314e5").and_then(|b| b.commit()).unwrap();
        let v = final_check(&r, Some(&cam), None, Some(&commit[..7]), t);
        assert_ne!(state(&v, "build"), State::Fail);
    }
}
