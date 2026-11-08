//! Changes on a board, made safely: every action is first a plan the operator reads (the exact
//! file differences and commands), then a run that keeps a backup of every file it edits,
//! refuses a file that changed since it was read, and writes a line in the board's audit log.
//!
//! File edits run as the login user through `probe/basir_actions.py`; what needs root
//! (systemctl, the clock, unit files) runs through `sudo -S` with the password on stdin, used
//! for that one action and never stored.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cfg;
use crate::derive::{self, SERVICE};
use crate::error::{Error, Result};
use crate::model::{Build, ProbeReport};
use crate::ssh::{Session, shell_quote};

pub const SCRIPT: &str = include_str!("../../../probe/basir_actions.py");

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct KeyChange {
    /// `section.key`
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    /// start, stop or restart one of the BASIR units
    Service { unit: String, op: String },
    /// add --no-viz to a build's run script
    AddNoViz { build: String },
    /// point a build's run script at another of its configs
    SelectConfig { build: String, config: String },
    /// change keys of a config, keeping its layout and comments; a key the config lacks is added at the
    /// end of its section, a missing section at the end of the file. On the config the service runs,
    /// BASIR restarts on it unless `restart` is false (the settings form offers the restart afterwards).
    /// A change of the board's flight config goes into its serial-HIL config too, in the same plan, except
    /// the data-source keys (`configs::DATA_SOURCE_KEYS`), unless `sync` is false.
    SetConfigValues {
        config: String,
        changes: Vec<KeyChange>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        restart: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sync: Option<bool>,
    },
    /// copy a config into another build's config folder
    CarryConfig { config: String, to_build: String },
    /// make the service run another build
    SwitchBuild { to_build: String },
    /// set the board clock to this computer's clock
    SetClock,
    /// stop and disable the old station agent (port 7710, root, no password)
    DisableLegacyAgent,
    /// make the service run this config: its build too, if the config belongs to another build
    Activate { config: String },
    /// a HIL on a recording: a config made from the board's calibrated one with `[data]` on the
    /// recording and the live camera off, selected for the service, which restarts on it
    PrepareHil { recording: String, name: String, base_config: Option<String> },
    /// put the board in another `nvpmodel` power mode (MAXN_SUPER)
    SetPowerMode { mode: String },
    /// write this camera's calibration into a config: `[map] lens_*`, `[classical]` and
    /// `[ground_speed]`, under an operator label (TAKI_2026-10-27_HADI1)
    ApplyCalibration { config: String, label: String, calibration: Calibration },
    /// start basir-hil and basir-bridge at boot
    EnableServices,
    /// switch the board between BASIR (`hil`) and the camera logger alone (`logger`); the two share
    /// MOHAJER's UART and the camera, so only one runs, also after a reboot
    SetMode { mode: String },
    /// free the 40-pin UART (ttyTHS1) for MOHAJER: no console on it, the user in dialout
    PrepareUart,
    /// install the IMX296 camera driver (module + the carrier's overlay, `camera_driver`) and reboot
    InstallCameraDriver { carrier: String },
    /// shut the board down (`poweroff`) or restart it (`reboot`); BASIR is stopped first
    Power { op: String },
    /// delete recordings (BASIR run folders, logger sessions) for good; never one being written
    DeleteRecordings { paths: Vec<String> },
    /// move configs into `<moj>/.config_archive/<build>_<time>/`; never one a run script starts
    DeleteConfigs { configs: Vec<String> },
    /// set aside what the config folders of these builds (every build when empty) hold besides their two
    /// configs and the config their run script starts (`configs`): into `<moj>/.config_archive/<build>_<time>/`
    TidyConfigs {
        #[serde(default)]
        builds: Vec<String>,
    },
    /// bring a `.config_archive` folder back into its build's config folder, never over a file there
    RestoreConfigs { archive: String },
    /// write the board's serial-HIL config (`serial_hil_dataset.cfg`) from its flight config: the same text
    /// with the frames from a recording (`recording`, or `data_file` and `images_dir`), and the map and DEM of
    /// its area. Nothing chosen: made again from the flight config with the frames it has (a re-sync).
    MakeSerialHil {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recording: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data_file: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        images_dir: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tiles_root: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dem_path: Option<String>,
        /// BASIR runs it once it is written.
        #[serde(default)]
        activate: bool,
    },
    /// BASIR Station HIL's one function (`field`): point the board's serial-HIL config at another dataset on the
    /// board (its frame table and images, and the map and DEM under its track). Only the data-source keys of that
    /// config change (`field::SWITCH_KEYS`), then BASIR restarts on it. Planned only while BASIR's run script starts
    /// the serial-HIL config, never the flight config; a map or DEM given must be the one the board says covers it.
    SwitchHilDataset {
        data_file: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        images_dir: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tiles_root: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dem_path: Option<String>,
    },
}

/// A lens calibration from the camera page (`calib_result.json`'s chosen solution).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Calibration {
    pub fx: f64,
    pub fy: f64,
    pub cx: f64,
    pub cy: f64,
    /// k1 k2 p1 p2 k3
    pub dist: Vec<f64>,
    pub rms: f64,
    pub fov_x: f64,
    pub fov_y: f64,
    /// `ro` (object-releasing) or `plain`
    pub method: String,
    pub views: u32,
    pub width: u32,
    pub height: u32,
    /// The principal point's spread over random halves of the views, in pixels.
    pub sigma_px: Option<f64>,
    /// YYYY-MM-DD
    pub date: String,
}

/// An operator label as the probe recognises it: NAME_YYYY-MM-DD_TAG.
pub fn valid_label(l: &str) -> bool {
    let parts: Vec<&str> = l.split('_').collect();
    let up = |s: &str| s.len() >= 2 && s.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
    parts.len() == 3
        && up(parts[0])
        && parts[2].len() >= 1
        && parts[2].bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        && parts[1].len() == 10
        && parts[1].bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() })
}

/// A config's text with the calibration written into `[map]`, `[classical]` and `[ground_speed]` under its
/// label (a header comment, an earlier station header replaced, not stacked).
fn calibrated_text(old_text: &str, label: &str, c: &Calibration) -> String {
    let mut text = old_text.to_string();
    let dist = c.dist.iter().map(|d| format!("{d:.6}")).collect::<Vec<_>>().join(", ");
    let n2 = |v: f64| format!("{v:.2}");
    let sets: Vec<(&str, &str, String)> = vec![
        ("map", "lens_dfov", "0".into()),
        ("map", "lens_fov_x", n2(c.fov_x)),
        ("map", "lens_fov_y", n2(c.fov_y)),
        ("map", "lens_cx", n2(c.cx)),
        ("map", "lens_cy", n2(c.cy)),
        ("classical", "fx", n2(c.fx)),
        ("classical", "fy", n2(c.fy)),
        ("classical", "cx", n2(c.cx)),
        ("classical", "cy", n2(c.cy)),
        ("classical", "dist", dist.clone()),
        ("classical", "image_w", c.width.to_string()),
        ("classical", "image_h", c.height.to_string()),
        ("ground_speed", "fx", n2(c.fx)),
        ("ground_speed", "fy", n2(c.fy)),
        ("ground_speed", "cx", n2(c.cx)),
        ("ground_speed", "cy", n2(c.cy)),
        ("ground_speed", "dist", dist),
    ];
    for (sec, key, v) in &sets {
        text = cfg::set_value(&text, sec, key, v);
    }
    // the label goes first among the comments, so the probe reads it as this config's label
    let method = if c.method == "ro" { "object-releasing" } else { "plain" };
    let sigma = c.sigma_px.map(|s| format!(" (+-{s:.1} px)")).unwrap_or_default();
    let header = format!(
        "# Camera calibration {label} (calibrated {}): this board's own camera, {} views, {method} calibration, RMS {:.2} px;\n# fx {:.2} fy {:.2} cx {:.2} cy {:.2}{sigma}, HFOV {:.2} / VFOV {:.2}. Written by BASIR Station into [map], [classical] and [ground_speed].\n",
        c.date, c.views, c.rms, c.fx, c.fy, c.cx, c.cy, c.fov_x, c.fov_y
    );
    // an earlier station header (two comment lines) is replaced, not stacked
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut body = String::new();
    let mut i = 0;
    while i < lines.len() {
        if lines[i].starts_with("# Camera calibration ") && lines.get(i + 1).is_some_and(|n| n.starts_with("# fx ") && n.contains("Written by BASIR Station")) {
            i += 2;
            continue;
        }
        body.push_str(lines[i]);
        i += 1;
    }
    format!("{header}{body}")
}

fn plan_calibration(r: &ProbeReport, p: &mut Plan, config: &str, label: &str, c: &Calibration, files: &[FileText]) -> Result<()> {
    if !valid_label(label) {
        return Err(Error::Other(format!("label {label}: expected NAME_YYYY-MM-DD_TAG, e.g. TAKI_2026-10-27_HADI1")));
    }
    let finite = [c.fx, c.fy, c.cx, c.cy, c.rms, c.fov_x, c.fov_y].iter().chain(c.dist.iter()).all(|v| v.is_finite());
    if !finite || c.dist.len() != 5 || c.fx < 200.0 || c.fy < 200.0 || c.width == 0 || c.height == 0 || c.cx <= 0.0 || c.cy <= 0.0 || c.cx >= f64::from(c.width) || c.cy >= f64::from(c.height) {
        return Err(Error::Other("the calibration is not usable (values out of range)".into()));
    }
    let f = file(files, config)?;
    let old_text = f.text.clone().unwrap_or_default();
    let old = cfg::parse(&old_text).kv;
    let owner = r.builds().iter().find(|b| b.alias_of.is_none() && b.configs.iter().any(|c| c.path == config));
    let text = fix_link(r, p, calibrated_text(&old_text, label, c), owner);
    let was = |k: &str| old.get(k).and_then(|v| v.trim().parse::<f64>().ok());
    p.notes.push(note(
        "calib.change",
        json!({"label": label, "cx_old": was("map.lens_cx"), "cy_old": was("map.lens_cy"), "cx": c.cx, "cy": c.cy, "fx_old": was("ground_speed.fx"), "fx": c.fx, "rms": c.rms}),
    ));
    if let Some(prev) = r.builds().iter().flat_map(|b| b.configs.iter()).find(|x| x.path == config).and_then(|x| x.label.clone()) {
        if prev != label {
            p.notes.push(note("calib.relabel", json!({"old": prev, "new": label})));
        }
    }
    p.steps.push(edit(config, f, text));
    let mut written = vec![config.to_string()];
    // the board's serial-HIL config is the flight config with recorded frames: the same camera
    if let Some(h) = crate::configs::mirror_target(r, config) {
        let hf = file(files, &h.path)?;
        let ht = fix_link(r, p, calibrated_text(hf.text.as_deref().unwrap_or(""), label, c), owner);
        if hf.text.as_deref() != Some(ht.as_str()) {
            p.steps.push(edit(&h.path, hf, ht));
            p.notes.push(note("sync.calibration", json!({"config": h.name})));
            written.push(h.path.clone());
        }
    }
    if derive::active_build(r).and_then(|a| a.config_real).is_some_and(|a| written.contains(&a)) {
        p.steps.extend(restart_steps(&[SERVICE]));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DiffLine {
    /// ' ' context, '-' removed, '+' added, '~' skipped context
    pub op: char,
    pub old: Option<usize>,
    pub new: Option<usize>,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Step {
    EditFile {
        path: String,
        md5: String,
        diff: Vec<DiffLine>,
        #[serde(skip)]
        content: String,
        /// Where the copy of the old text goes (a config's: the config archive); none: beside the file.
        #[serde(skip_serializing_if = "Option::is_none")]
        backup_dir: Option<String>,
    },
    CopyFile { src: String, dst: String },
    /// A new file the station makes (a config); `preview` is its text as added lines.
    CreateFile {
        path: String,
        preview: Vec<DiffLine>,
        #[serde(skip)]
        content: String,
    },
    /// The recording's frame log in the dataset format BASIR's HIL reads (`timestamps_hil.txt` beside it).
    MakeDataset { run: String, dst: String },
    SwitchLink { link: String, from: String, to: String, history: String },
    /// `what` is a code the UI translates; `command` is shown as it will run.
    Sudo { what: &'static str, command: String },
    /// A file from the station (a driver, an overlay) put in place as root with `mode`; a file it
    /// replaces is kept as `<path>.basir-<time>`. The bytes go to a private temp file first and their
    /// md5 is checked there before anything is replaced.
    InstallFile {
        path: String,
        md5: String,
        size: u64,
        mode: String,
        what: &'static str,
        #[serde(skip)]
        content: Vec<u8>,
    },
    /// A root-owned text file (extlinux.conf) edited as root: refused if it changed since it was
    /// read (md5), kept as `<path>.basir-<time>`, rewritten in place (owner and mode stay).
    SudoEditFile {
        path: String,
        md5: String,
        diff: Vec<DiffLine>,
        #[serde(skip)]
        content: String,
    },
    /// A recording folder deleted for good (`root` is the run root it must sit in). The board refuses
    /// it at run time if anything in it was written in the last `GUARD_S` seconds or a process holds a
    /// file in it open.
    DeleteDir {
        path: String,
        root: String,
        /// `basir` or `logger`
        what: String,
        bytes: u64,
        files: u64,
        images: u64,
        /// The size was measured on the board (false: only the key files were counted).
        measured: bool,
    },
    /// A file moved (renamed) into a backup folder, not deleted.
    TrashFile { path: String, dst: String },
    /// A config, a copy or a folder moved (renamed) into the config archive, or back; never over anything.
    /// `what`: `config`, `backup` or `folder`.
    ArchiveMove { path: String, dst: String, what: &'static str },
    /// An archive folder removed once it is empty (what it held went back); a folder still holding anything stays.
    RemoveEmptyDir { path: String },
}

/// A recording written to within this many seconds counts as being written.
pub const GUARD_S: f64 = 30.0;

#[derive(Debug, Clone, Serialize)]
pub struct Note {
    pub code: &'static str,
    pub params: BTreeMap<String, Value>,
}

pub(crate) fn note(code: &'static str, params: Value) -> Note {
    let params = match params {
        Value::Object(m) => m.into_iter().collect(),
        _ => BTreeMap::new(),
    };
    Note { code, params }
}

#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub id: String,
    pub action: Action,
    pub serial: Option<String>,
    pub hostname: Option<String>,
    pub needs_sudo: bool,
    pub steps: Vec<Step>,
    pub notes: Vec<Note>,
    /// The login user's home on the board: the audit log goes there when no step names a
    /// `Basir_HIL` folder (a new board has none yet).
    #[serde(skip)]
    pub home: Option<String>,
}

/// A file the plan read, as the probe's `--file` returned it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FileText {
    pub path: String,
    pub exists: bool,
    pub text: Option<String>,
    pub md5: Option<String>,
    pub real: Option<String>,
    pub error: Option<String>,
}

// ─────────────────────────────── diff ───────────────────────────────

/// Line diff with `ctx` lines of context around each change; long unchanged runs collapse to '~'.
pub fn line_diff(a: &str, b: &str, ctx: usize) -> Vec<DiffLine> {
    let al: Vec<&str> = a.lines().collect();
    let bl: Vec<&str> = b.lines().collect();
    let mut pre = 0;
    while pre < al.len() && pre < bl.len() && al[pre] == bl[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < al.len() - pre && suf < bl.len() - pre && al[al.len() - 1 - suf] == bl[bl.len() - 1 - suf] {
        suf += 1;
    }
    let am = &al[pre..al.len() - suf];
    let bm = &bl[pre..bl.len() - suf];
    // LCS on the changed middle (small for the edits the station makes)
    let (n, m) = (am.len(), bm.len());
    let mut dp = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if am[i] == bm[j] { dp[i + 1][j + 1] + 1 } else { dp[i + 1][j].max(dp[i][j + 1]) };
        }
    }
    let mut full: Vec<DiffLine> = Vec::new();
    for (k, l) in al[..pre].iter().enumerate() {
        full.push(DiffLine { op: ' ', old: Some(k + 1), new: Some(k + 1), text: l.to_string() });
    }
    let (mut i, mut j) = (0, 0);
    while i < n || j < m {
        if i < n && j < m && am[i] == bm[j] {
            full.push(DiffLine { op: ' ', old: Some(pre + i + 1), new: Some(pre + j + 1), text: am[i].to_string() });
            i += 1;
            j += 1;
        } else if i < n && (j == m || dp[i + 1][j] >= dp[i][j + 1]) {
            full.push(DiffLine { op: '-', old: Some(pre + i + 1), new: None, text: am[i].to_string() });
            i += 1;
        } else {
            full.push(DiffLine { op: '+', old: None, new: Some(pre + j + 1), text: bm[j].to_string() });
            j += 1;
        }
    }
    for k in 0..suf {
        let oi = al.len() - suf + k;
        let ni = bl.len() - suf + k;
        full.push(DiffLine { op: ' ', old: Some(oi + 1), new: Some(ni + 1), text: al[oi].to_string() });
    }
    // keep context around changes only
    let changed: Vec<usize> = full.iter().enumerate().filter(|(_, d)| d.op != ' ').map(|(k, _)| k).collect();
    let keep = |k: usize| changed.iter().any(|&c| k + ctx >= c && k <= c + ctx);
    let mut out = Vec::new();
    let mut skipping = false;
    for (k, d) in full.into_iter().enumerate() {
        if d.op != ' ' || keep(k) {
            out.push(d);
            skipping = false;
        } else if !skipping {
            out.push(DiffLine { op: '~', old: None, new: None, text: String::new() });
            skipping = true;
        }
    }
    out
}

// ─────────────────────────────── planning ───────────────────────────────

const UNITS: &[&str] = &["basir-hil.service", "basir-bridge.service", "basir-agent.service", "camera_logger.service", "nvargus-daemon.service"];
const OPS: &[&str] = &["start", "stop", "restart"];

/// Only plain absolute paths go into a command line.
pub(crate) fn safe_path(p: &str) -> Result<&str> {
    if p.starts_with('/') && !p.contains("..") && p.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+@".contains(c)) {
        Ok(p)
    } else {
        Err(Error::Other(format!("refusing an unusual path: {p}")))
    }
}

fn unit_name(u: &str) -> String {
    if u.ends_with(".service") { u.to_string() } else { format!("{u}.service") }
}

/// The files a plan for `action` needs to read first.
pub fn files_needed(r: &ProbeReport, action: &Action) -> Vec<String> {
    match action {
        Action::AddNoViz { build } | Action::SelectConfig { build, .. } => r
            .build(build)
            .and_then(|b| b.run_script.as_ref())
            .map(|rs| vec![rs.path.clone()])
            .unwrap_or_default(),
        Action::SetConfigValues { config, sync, .. } => {
            let mut v = vec![config.clone()];
            if *sync != Some(false) {
                v.extend(crate::configs::mirror_target(r, config).map(|h| h.path));
            }
            v
        }
        Action::ApplyCalibration { config, .. } => {
            let mut v = vec![config.clone()];
            v.extend(crate::configs::mirror_target(r, config).map(|h| h.path));
            v
        }
        Action::MakeSerialHil { activate, .. } => crate::configs::make_hil_files(r, *activate),
        Action::SwitchHilDataset { .. } => crate::configs::board_roles(r).and_then(|x| x.hil).map(|h| vec![h.path]).unwrap_or_default(),
        Action::Activate { config } => owner_build(r, config)
            .and_then(|b| b.run_script.as_ref())
            .map(|rs| vec![rs.path.clone()])
            .unwrap_or_default(),
        Action::PrepareHil { base_config, .. } => {
            let mut v = Vec::new();
            if let Some(rs) = service_build(r).and_then(|b| b.run_script.as_ref()) {
                v.push(rs.path.clone());
            }
            if let Some(b) = base_config.clone().or_else(|| pick_base_config(r)) {
                v.push(b);
            }
            v
        }
        _ => vec![],
    }
}

/// The (real) build whose config folder holds `config`.
fn owner_build<'a>(r: &'a ProbeReport, config: &str) -> Option<&'a Build> {
    r.builds().iter().find(|b| b.alias_of.is_none() && b.configs.iter().any(|c| c.path == config))
}

/// The build the service runs, as a real directory.
fn service_build(r: &ProbeReport) -> Option<&Build> {
    let name = derive::active_build(r)?.unit_build?;
    real_build(r, &name).ok()
}

/// The config a HIL is made from: the service build's calibrated camera config (live camera on, a
/// calibration label in it), else the config the service runs now.
pub fn pick_base_config(r: &ProbeReport) -> Option<String> {
    if let Some(f) = crate::configs::board_roles(r).and_then(|x| x.flight) {
        return Some(f.path);
    }
    let b = service_build(r)?;
    let camera = |c: &&crate::model::ConfigSummary| c.camera;
    let mut cands: Vec<&crate::model::ConfigSummary> = b.configs.iter().filter(camera).filter(|c| !c.name.starts_with("HIL_")).collect();
    cands.sort_by_key(|c| (c.label.is_none(), std::cmp::Reverse(c.mtime.unwrap_or(0))));
    cands
        .first()
        .map(|c| c.path.clone())
        .or_else(|| derive::active_build(r).and_then(|a| a.config_real))
}

/// A name a config file can safely have: letters, digits, dot, dash, underscore.
pub fn valid_config_name(n: &str) -> bool {
    (3..=96).contains(&n.len())
        && n.chars().next().map(|c| c.is_ascii_alphanumeric()).unwrap_or(false)
        && n.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        && !n.contains("..")
}

fn real_build<'a>(r: &'a ProbeReport, name: &str) -> Result<&'a Build> {
    let b = r.build(name).ok_or_else(|| Error::NotFound(format!("build {name}")))?;
    match &b.alias_of {
        Some(target) => r.build(target).ok_or_else(|| Error::NotFound(format!("build {target}"))),
        None => Ok(b),
    }
}

pub(crate) fn file<'a>(files: &'a [FileText], path: &str) -> Result<&'a FileText> {
    let f = files.iter().find(|f| f.path == path).ok_or_else(|| Error::NotFound(path.to_string()))?;
    if let Some(e) = &f.error {
        return Err(Error::Other(format!("{path}: {e}")));
    }
    Ok(f)
}

/// An edit of `path` from the text it was read with; a config's copy of the old text goes to the archive.
pub(crate) fn edit(path: &str, f: &FileText, new_text: String) -> Step {
    let old = f.text.clone().unwrap_or_default();
    Step::EditFile { path: path.to_string(), md5: f.md5.clone().unwrap_or_default(), diff: line_diff(&old, &new_text, 2), content: new_text, backup_dir: crate::configs::backups_dir(path) }
}

/// A plan with no step yet, for this board.
pub(crate) fn empty_plan(r: &ProbeReport, action: Action) -> Plan {
    let id = r.identity.as_ref();
    Plan {
        id: crate::fleet::new_id(),
        action,
        serial: id.and_then(|i| i.serial.clone()),
        hostname: id.and_then(|i| i.hostname.clone()),
        needs_sudo: false,
        steps: vec![],
        notes: vec![],
        home: id.and_then(|i| i.home.clone()),
    }
}

/// The web UI bridge of older BASIR builds (`tools/masih_web_bridge.py`) deadlocks on SIGTERM: its handler
/// calls `server.shutdown()` in the thread that runs `serve_forever()`, so `systemctl stop` waits out
/// TimeoutStopSec (90 s). It holds nothing worth a clean stop: after 5 s it is killed.
pub const BRIDGE: &str = "basir-bridge.service";
pub const BRIDGE_STOP: &str = "{ timeout 5 systemctl stop basir-bridge.service || systemctl kill --signal=SIGKILL basir-bridge.service; }";

/// Stop a unit; basir-bridge the way that never waits for its stop timeout.
pub fn stop_command(unit: &str) -> String {
    if unit == BRIDGE { BRIDGE_STOP.to_string() } else { format!("systemctl stop {unit}") }
}

/// Restart a unit; basir-bridge as a bounded stop and a start.
pub fn restart_command(unit: &str) -> String {
    if unit == BRIDGE { format!("{BRIDGE_STOP}; systemctl start {BRIDGE}") } else { format!("systemctl restart {unit}") }
}

/// Restart the bridge (when there is one) and BASIR after a new build: the commands software copies and
/// restores run.
pub fn restart_bridge_and_basir() -> String {
    format!("{{ {BRIDGE_STOP} 2>/dev/null; systemctl start {BRIDGE} 2>/dev/null; }}; systemctl restart {SERVICE}")
}

pub(crate) fn restart_steps(units: &[&str]) -> Vec<Step> {
    units.iter().map(|u| Step::Sudo { what: "restart", command: restart_command(u) }).collect()
}

/// Add ` --no-viz` after "$CONFIG" on the run script's exec line.
pub fn add_no_viz(text: &str) -> Option<String> {
    let mut done = false;
    let lines: Vec<String> = text
        .split_inclusive('\n')
        .map(|l| {
            let t = l.trim_start();
            if !done && t.starts_with("exec ") && !t.contains("--no-viz") {
                for pat in ["\"$CONFIG\"", "$CONFIG", "\"${CONFIG}\""] {
                    if let Some(pos) = l.find(pat) {
                        done = true;
                        return format!("{} --no-viz{}", &l[..pos + pat.len()], &l[pos + pat.len()..]);
                    }
                }
            }
            l.to_string()
        })
        .collect();
    done.then(|| lines.concat())
}

/// Replace the run script's `CONFIG=` line.
pub fn set_config_line(text: &str, path: &str) -> Option<String> {
    let mut done = false;
    let lines: Vec<String> = text
        .split_inclusive('\n')
        .map(|l| {
            if !done && l.trim_start().starts_with("CONFIG=") {
                done = true;
                let indent = &l[..l.len() - l.trim_start().len()];
                let nl = if l.ends_with('\n') { "\n" } else { "" };
                return format!("{indent}CONFIG=\"{path}\"{nl}");
            }
            l.to_string()
        })
        .collect();
    done.then(|| lines.concat())
}

/// Point a build's run script at `config` (and add `--no-viz` it lacks), restarting the service
/// if that build is the one it runs.
fn plan_select(r: &ProbeReport, p: &mut Plan, build: &str, config: &str, files: &[FileText]) -> Result<()> {

        let b = real_build(r, build)?;
        let c = b.configs.iter().find(|c| c.path == *config).ok_or_else(|| Error::NotFound(config.to_string()))?;
        let rs = b.run_script.as_ref().ok_or_else(|| Error::NotFound(format!("{build}/run_basir_hil.sh")))?;
        let f = file(files, &rs.path)?;
        // the build's own real path: a later symlink flip cannot swap this config out
        let new = set_config_line(f.text.as_deref().unwrap_or(""), &c.path).ok_or_else(|| Error::Other("no CONFIG= line in the run script".into()))?;
        let (n, paths) = c.missing_required();
        if n > 0 {
            p.notes.push(note("config.missing_inputs", json!({"count": n, "paths": paths})));
        }
        if let (Some(bin), Some(kv)) = (b.main_binary().filter(|x| x.scanned()), c.kv.as_ref()) {
            let compat = cfg::compatibility(kv, bin);
            if !compat.unknown_keys.is_empty() {
                p.notes.push(note("config.unknown_keys", json!({"count": compat.unknown_keys.len(), "keys": compat.unknown_keys})));
            }
        }
        p.steps.push(edit(&rs.path, f, new));
        let active = derive::active_build(r);
        if active.and_then(|a| a.unit_build) == Some(b.name.clone()) {
            p.steps.extend(restart_steps(&[SERVICE]));
        } else {
            p.notes.push(note("config.not_service_build", json!({"build": b.name})));
        }
    
    Ok(())
}

/// Make the service run another build: flip the `Basir_HIL` link, or rewrite the unit, and restart.
fn plan_switch(r: &ProbeReport, p: &mut Plan, to_build: &str) -> Result<()> {

        let to = real_build(r, to_build)?;
        let bin = to.main_binary().ok_or_else(|| Error::NotFound(format!("{}/build/basir", to.name)))?;
        if !bin.exec {
            return Err(Error::Other(format!("{}/{} is not executable", to.name, bin.rel)));
        }
        let a = derive::active_build(r).ok_or_else(|| Error::NotFound("basir-hil.service".into()))?;
        if a.unit_build.as_deref() == Some(to.name.as_str()) {
            return Err(Error::Other(format!("the service already runs {}", to.name)));
        }
        // what the target build will load, and how well its binary reads it
        if let Some(cfg_path) = to.run_script.as_ref().and_then(|rs| rs.vars.get("CONFIG")) {
            let real = derive::resolve_alias(cfg_path, r.builds());
            p.notes.push(note("switch.config", json!({"config": real})));
            if let Some(c) = to.configs.iter().find(|c| c.path == real) {
                let (n, paths) = c.missing_required();
                if n > 0 {
                    p.notes.push(note("config.missing_inputs", json!({"count": n, "paths": paths})));
                }
            }
        }
        if let Some(cur) = a.config_real.as_deref() {
            let cur_kv = r.builds().iter().flat_map(|b| b.configs.iter()).find(|c| c.path == cur).and_then(|c| c.kv.clone());
            if let (Some(kv), Some(bin)) = (cur_kv, to.main_binary().filter(|b| b.scanned())) {
                let compat = cfg::compatibility(&kv, bin);
                if !compat.unknown_keys.is_empty() {
                    p.notes.push(note("switch.current_config_ignored", json!({"count": compat.unknown_keys.len(), "keys": compat.unknown_keys})));
                }
            }
        }
        match (&a.via_symlink, &a.unit_dir) {
            (Some(_), Some(link)) => {
                let parent = link.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
                let from = r.build(a.via_symlink.as_deref().unwrap_or("")).and_then(|b| b.link_target.clone()).unwrap_or_default();
                p.steps.push(Step::SwitchLink { link: link.clone(), from, to: to.name.clone(), history: format!("{parent}/basir_symlink_history.txt") });
                let bridge = r.unit("basir-bridge.service").map(|u| u.installed()).unwrap_or(false);
                p.steps.extend(restart_steps(if bridge { &["basir-bridge.service", SERVICE] } else { &[SERVICE] }));
            }
            (None, Some(_)) => {
                let d = safe_path(to.real.as_deref().unwrap_or(&to.path))?;
                let unit = r.unit(SERVICE).and_then(|u| u.fragment.clone()).unwrap_or_else(|| "/etc/systemd/system/basir-hil.service".into());
                let unit = safe_path(&unit)?.to_string();
                p.steps.push(Step::Sudo {
                    what: "unit_rewrite",
                    command: format!(
                        "cp -p {unit} {unit}.station.bak.$(date +%Y%m%d-%H%M%S) && sed -i 's#^WorkingDirectory=.*#WorkingDirectory={d}#; s#^ExecStart=.*#ExecStart={d}/run_basir_hil.sh#' {unit} && systemctl daemon-reload"
                    ),
                });
                p.steps.extend(restart_steps(&[SERVICE]));
            }
            _ => return Err(Error::Other("cannot tell how the service picks its build".into())),
        }
    
    Ok(())
}

/// A HIL on a recording: the dataset (made for a BASIR run, already there for a logger session), a
/// new config from the board's calibrated one, the run script pointed at it, and the restart.
fn plan_prepare_hil(r: &ProbeReport, p: &mut Plan, recording: &str, name: &str, base_config: Option<&str>, files: &[FileText], station_unix: f64) -> Result<()> {
    let rec = safe_path(recording)?.trim_end_matches('/').to_string();
    if !valid_config_name(name) {
        return Err(Error::Other(format!("not a usable config name: {name}")));
    }
    let b = service_build(r).ok_or_else(|| Error::NotFound("the service's build".into()))?;
    let rs = b.run_script.as_ref().ok_or_else(|| Error::NotFound(format!("{}/run_basir_hil.sh", b.name)))?;
    let entry = r
        .runs
        .iter()
        .flatten()
        .flat_map(|root| root.runs.iter())
        .find(|e| e.path == rec)
        .ok_or_else(|| Error::NotFound(rec.clone()))?;
    let (dataset, images_dir) = if entry.kind == "logger" {
        if entry.files.get("timestamps.txt").copied().unwrap_or(0) < 400 || entry.images == 0 {
            return Err(Error::Other(format!("{rec}: no timestamps.txt or no images")));
        }
        (format!("{rec}/timestamps.txt"), rec.clone())
    } else {
        if !entry.files.contains_key("frames_log.tsv") || entry.images == 0 {
            return Err(Error::Other(format!("{rec}: no frames_log.tsv or no frames/ (a run made without the live camera cannot be replayed)")));
        }
        let ds = format!("{rec}/timestamps_hil.txt");
        p.steps.push(Step::MakeDataset { run: rec.clone(), dst: ds.clone() });
        (ds, format!("{rec}/frames"))
    };
    let base = base_config.map(|s| s.to_string()).or_else(|| pick_base_config(r)).ok_or_else(|| Error::NotFound("a config to make the HIL from".into()))?;
    let bf = file(files, &base)?;
    let base_name = base.rsplit('/').next().unwrap_or(&base).to_string();
    let label = b.configs.iter().find(|c| c.path == base).and_then(|c| c.label.clone());
    let new_path = safe_path(&format!("{}/config/{}.cfg", b.real.as_deref().unwrap_or(&b.path), name))?.to_string();
    if b.configs.iter().any(|c| c.path == new_path) {
        return Err(Error::Other(format!("{new_path} already exists")));
    }
    let mut text = bf.text.clone().unwrap_or_default();
    for (sec, key, val) in [("data", "file", dataset.as_str()), ("data", "images_dir", images_dir.as_str()), ("data", "format", "new"),
                            ("data", "min_frame_index", "0"), ("hil_camera_serial", "enabled", "false")] {
        text = cfg::set_value(&text, sec, key, val);
    }
    let header = format!(
        "# HIL on the recording {} ({}), made by BASIR Station at {} from {} (md5 {}):\n# [data] on the recording, the live camera off. Before a real flight, select the flight config again.\n",
        rec.rsplit('/').next().unwrap_or(&rec),
        entry.kind,
        chrono_stamp(station_unix),
        base_name,
        bf.md5.as_deref().unwrap_or("?").chars().take(8).collect::<String>()
    );
    text = fix_link(r, p, format!("{header}{text}"), Some(b));
    let mut preview = line_diff("", &text, 0);
    if preview.len() > 40 {
        preview.truncate(40);
        preview.push(DiffLine { op: '~', old: None, new: None, text: String::new() });
    }
    p.steps.push(Step::CreateFile { path: new_path.clone(), preview, content: text });
    let rf = file(files, &rs.path)?;
    let mut script = set_config_line(rf.text.as_deref().unwrap_or(""), &new_path).ok_or_else(|| Error::Other("no CONFIG= line in the run script".into()))?;
    if let Some(n) = add_no_viz(&script) {
        script = n;
    }
    p.steps.push(edit(&rs.path, rf, script));
    p.steps.extend(restart_steps(&[SERVICE]));
    p.notes.push(note("hil.base", json!({"base": base_name, "label": label})));
    if label.is_none() {
        p.notes.push(note("hil.base_unlabeled", json!({"base": base_name})));
    }
    let live = r.unit(SERVICE).map(|u| u.is_active()).unwrap_or(false) && r.runtime.as_ref().and_then(|x| x.mohajer_pkts).unwrap_or(0) > 0;
    if live {
        p.notes.push(note("hil.mohajer_live", json!({})));
    }
    Ok(())
}

/// Put a config's link on the board's 40-pin header UART at the protocol's speed (`cfg_settings::link_fix`):
/// every config the station writes talks to the autopilot on that UART, MOHAJER or Poori. A note lists
/// what changed.
pub(crate) fn fix_link(r: &ProbeReport, p: &mut Plan, text: String, owner: Option<&Build>) -> String {
    let fix = crate::cfg_settings::link_fix(r, &cfg::parse(&text).kv, owner.and_then(|b| b.main_binary()).filter(|b| b.scanned()));
    if fix.is_empty() {
        return text;
    }
    let mut text = text;
    for ch in &fix {
        if let Some((section, key)) = ch.key.rsplit_once('.') {
            text = cfg::set_value(&text, section, key, &ch.value);
        }
    }
    let uart = crate::setup::header_uart(r).port;
    let keys: Vec<String> = fix.iter().map(|c| format!("{} = {}", c.key, c.value)).collect();
    // the same fix in both of the board's configs is said once
    if !p.notes.iter().any(|n| n.code == "config.link_fixed" && n.params.get("keys") == Some(&json!(keys))) {
        p.notes.push(note("config.link_fixed", json!({"keys": keys, "uart": uart})));
    }
    text
}

/// The config keys that name the autopilot's serial port.
pub const PORT_KEYS: &[&str] = &["streamer.port", "hil_serial.port", "poori.port"];

/// Shut down or restart the board: BASIR's units stop first (cleanly, their logs closed), then the
/// power command runs a few seconds later from systemd, so the station gets its answer before the link goes.
fn plan_power(r: &ProbeReport, p: &mut Plan, op: &str) -> Result<()> {
    let verb = match op {
        "poweroff" | "reboot" => op,
        other => return Err(Error::Other(format!("unknown power operation {other}"))),
    };
    let running: Vec<&str> = ["basir-hil.service", "basir-bridge.service", "camera_logger.service"]
        .into_iter()
        .filter(|u| r.unit(u).map(|x| x.is_active()).unwrap_or(false))
        .collect();
    p.notes.push(note(if verb == "poweroff" { "power.poweroff" } else { "power.reboot" }, json!({"units": running})));
    let live = r.unit(SERVICE).map(|u| u.is_active()).unwrap_or(false) && r.runtime.as_ref().and_then(|x| x.mohajer_pkts).unwrap_or(0) > 0;
    if live {
        p.notes.push(note("power.mohajer_live", json!({})));
    }
    if !running.is_empty() {
        // BASIR stops cleanly (its logs close); the bridge never holds the shutdown up for 90 s
        p.steps.push(Step::Sudo { what: "stop_basir", command: running.iter().map(|u| stop_command(u)).collect::<Vec<_>>().join("; ") });
    }
    p.steps.push(Step::Sudo {
        what: if verb == "poweroff" { "poweroff" } else { "reboot" },
        // systemd runs it 3 s later, after this answer is home; without systemd-run, a detached shell does
        command: format!("sync; systemd-run --on-active=3 --unit=basir-station-{verb}-$(date +%s) systemctl {verb} || {{ nohup sh -c 'sleep 3; systemctl {verb}' >/dev/null 2>&1 & }}"),
    });
    Ok(())
}

/// Recordings that are being written now, with who writes them: the run folder of a running BASIR, the
/// session of a running camera logger, and the recording a running HIL replays.
pub fn busy_recordings(r: &ProbeReport) -> Vec<(String, &'static str)> {
    let mut out = Vec::new();
    let active = |u: &str| r.unit(u).map(|x| x.is_active()).unwrap_or(false);
    if active(SERVICE) {
        if let Some(d) = r.runtime.as_ref().and_then(|x| x.run_dir.clone()) {
            out.push((d, "basir"));
        }
        // a HIL replays a recording: its [data] files are inside it
        let kv = derive::active_build(r).and_then(|a| crate::warnings::active_config(r, Some(&a)).and_then(|c| c.kv.clone()));
        for k in ["data.file", "data.images_dir"] {
            if let Some(v) = kv.as_ref().and_then(|kv| kv.get(k)).filter(|v| v.starts_with('/')) {
                for e in r.runs.iter().flatten().flat_map(|x| x.runs.iter()) {
                    if v == &e.path || v.starts_with(&format!("{}/", e.path)) {
                        out.push((e.path.clone(), "replay"));
                    }
                }
            }
        }
    }
    if let Some(l) = r.logger.as_ref().filter(|l| l.active) {
        if let Some(s) = &l.session {
            out.push((s.clone(), "logger"));
        }
    }
    out
}

fn plan_delete_recordings(r: &ProbeReport, p: &mut Plan, paths: &[String]) -> Result<()> {
    if paths.is_empty() {
        return Err(Error::Other("no recording chosen".into()));
    }
    let busy = busy_recordings(r);
    let (mut bytes, mut images, mut n) = (0u64, 0u64, 0usize);
    let mut seen = Vec::new();
    for path in paths {
        let path = safe_path(path)?.trim_end_matches('/').to_string();
        if seen.contains(&path) {
            continue;
        }
        seen.push(path.clone());
        // only a folder the board listed as a recording, directly under one of its run roots
        let (root, e) = r
            .runs
            .iter()
            .flatten()
            .find_map(|root| root.runs.iter().find(|e| e.path == path).map(|e| (root, e)))
            .ok_or_else(|| Error::NotFound(format!("{path} is not a recording the board listed")))?;
        if root.root.trim_end_matches('/').len() < 2 || !path.starts_with(&format!("{}/", root.root.trim_end_matches('/'))) || path[root.root.trim_end_matches('/').len() + 1..].contains('/') {
            return Err(Error::Other(format!("{path} is not directly in {}", root.root)));
        }
        if let Some((_, who)) = busy.iter().find(|(b, _)| b == &path || b.starts_with(&format!("{path}/"))) {
            let code = match *who {
                "logger" => "delete.skipped_logger",
                "replay" => "delete.skipped_replay",
                _ => "delete.skipped_basir",
            };
            p.notes.push(note(code, json!({"path": path})));
            continue;
        }
        let size = r.sizes.iter().flatten().find(|s| s.path == path);
        if let Some(age) = size.and_then(|s| s.newest_age_s).filter(|a| *a < GUARD_S) {
            p.notes.push(note("delete.skipped_recent", json!({"path": path, "age_s": age})));
            continue;
        }
        let (b, files, imgs, measured) = match size {
            Some(s) if s.exists => (s.bytes, s.files, s.images, s.complete),
            _ => (e.total_file_bytes(), e.files.len() as u64 + e.images, e.images + e.ir_images, false),
        };
        bytes += b;
        images += imgs;
        n += 1;
        p.steps.push(Step::DeleteDir { path: path.clone(), root: root.root.clone(), what: e.kind.clone(), bytes: b, files, images: imgs, measured });
    }
    if n == 0 {
        return Err(Error::Other("every chosen recording is being written now; nothing to delete".into()));
    }
    p.notes.insert(0, note("delete.permanent", json!({"count": n, "bytes": bytes, "images": images})));
    Ok(())
}

fn plan_delete_configs(r: &ProbeReport, p: &mut Plan, configs: &[String], station_unix: f64) -> Result<()> {
    if configs.is_empty() {
        return Err(Error::Other("no config chosen".into()));
    }
    let active = derive::active_build(r);
    let active_real = active.as_ref().and_then(|a| a.config_real.clone());
    let stamp = chrono_stamp(station_unix);
    let mut dirs: Vec<String> = Vec::new();
    for c in configs {
        let c = safe_path(c)?.to_string();
        let owner = owner_build(r, &c).ok_or_else(|| Error::NotFound(format!("{c} is not a config the board listed")))?;
        if crate::configs::board_roles(r).is_some_and(|x| [x.flight, x.hil].iter().flatten().any(|p| p.path == c)) {
            p.notes.push(note("configs.role_deleted", json!({"config": c.rsplit('/').next()})));
        }
        if active_real.as_deref() == Some(c.as_str()) {
            return Err(Error::Other(format!("{c} is the config basir-hil runs; it cannot be deleted")));
        }
        // a build's run script that names it would no longer start
        for b in r.builds().iter().filter(|b| b.alias_of.is_none()) {
            if let Some(cfg_path) = b.run_script.as_ref().and_then(|rs| rs.vars.get("CONFIG")) {
                if derive::resolve_alias(cfg_path, r.builds()) == c {
                    return Err(Error::Other(format!("{c} is the config {}'s run script starts; it cannot be deleted", b.name)));
                }
            }
        }
        let name = c.rsplit_once('/').map(|(_, n)| n).ok_or_else(|| Error::Other(format!("not a path: {c}")))?;
        // into the config archive beside the builds, so the config folder keeps only what runs
        let trash = crate::configs::fresh_archive_dir(r, owner, &stamp);
        if !dirs.contains(&trash) {
            dirs.push(trash.clone());
        }
        p.steps.push(Step::ArchiveMove { path: c.clone(), dst: format!("{trash}/{name}"), what: "config" });
    }
    p.notes.insert(0, note("configs.trash", json!({"count": p.steps.len(), "dirs": dirs})));
    Ok(())
}

pub fn plan(r: &ProbeReport, action: &Action, files: &[FileText], station_unix: f64) -> Result<Plan> {
    let mut p = empty_plan(r, action.clone());
    match action {
        Action::Service { unit, op } => {
            let u = unit_name(unit);
            if !UNITS.contains(&u.as_str()) || !OPS.contains(&op.as_str()) {
                return Err(Error::Other(format!("not allowed: {op} {u}")));
            }
            if u == SERVICE && op == "stop" {
                p.notes.push(note("service.stop_tx", json!({})));
            }
            let command = match op.as_str() {
                "stop" => stop_command(&u),
                "restart" => restart_command(&u),
                _ => format!("systemctl {op} {u}"),
            };
            p.steps.push(Step::Sudo { what: "service", command });
        }
        Action::AddNoViz { build } => {
            let b = real_build(r, build)?;
            let rs = b.run_script.as_ref().ok_or_else(|| Error::NotFound(format!("{build}/run_basir_hil.sh")))?;
            let f = file(files, &rs.path)?;
            let new = add_no_viz(f.text.as_deref().unwrap_or("")).ok_or_else(|| Error::Other("no exec line with $CONFIG in the run script".into()))?;
            p.steps.push(edit(&rs.path, f, new));
            p.steps.extend(restart_steps(&[SERVICE]));
        }
        Action::SelectConfig { build, config } => plan_select(r, &mut p, build, config, files)?,
        Action::SetConfigValues { config, changes, restart, sync } => {
            let f = file(files, config)?;
            let mut text = f.text.clone().unwrap_or_default();
            let parsed = cfg::parse(&text);
            if changes.is_empty() {
                return Err(Error::Other("no change to make".into()));
            }
            let mut values: Vec<(String, String)> = Vec::new();
            // the autopilot's port is the 40-pin header's UART, a hardware fact: no edit names another one
            let uart = crate::setup::header_uart(r).port;
            for ch in changes {
                if PORT_KEYS.contains(&ch.key.as_str()) {
                    if let Some(u) = uart.as_deref().filter(|u| *u != ch.value.trim()) {
                        return Err(Error::Other(format!("{}: the autopilot's port is fixed to the 40-pin header UART {u}", ch.key)));
                    }
                }
            }
            for ch in changes {
                let (section, key) = ch.key.rsplit_once('.').ok_or_else(|| Error::Other(format!("not section.key: {}", ch.key)))?;
                if section.is_empty() || key.is_empty() || !ch.key.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) {
                    return Err(Error::Other(format!("not section.key: {}", ch.key)));
                }
                if ch.value.contains(['#', ';', '\n', '\r']) {
                    return Err(Error::Other(format!("{}: a value cannot hold # ; or a line break", ch.key)));
                }
                // the settings form's limits hold for any editor
                let value = crate::cfg_settings::validate_value(&ch.key, &ch.value)
                    .map_err(|e| Error::Other(format!("{}: {} ({})", ch.key, e.code, serde_json::to_string(&e.params).unwrap_or_default())))?;
                if let Some(old) = parsed.kv.get(&ch.key) {
                    let was_num = old.parse::<f64>().is_ok();
                    let was_bool = matches!(old.to_ascii_lowercase().as_str(), "true" | "false");
                    if was_num && ch.value.trim().parse::<f64>().is_err() {
                        p.notes.push(note("config.type_change", json!({"key": ch.key, "old": old, "new": ch.value})));
                    }
                    if was_bool && !matches!(ch.value.trim().to_ascii_lowercase().as_str(), "true" | "false" | "1" | "0") {
                        p.notes.push(note("config.type_change", json!({"key": ch.key, "old": old, "new": ch.value})));
                    }
                } else if !cfg::parse(&text).sections.iter().any(|x| x == section) {
                    p.notes.push(note("config.new_section", json!({"key": ch.key, "section": section})));
                } else {
                    p.notes.push(note("config.new_key", json!({"key": ch.key})));
                }
                text = cfg::set_value(&text, section, key, &value);
                values.push((ch.key.clone(), value));
            }
            let owner = r.builds().iter().find(|b| b.configs.iter().any(|c| c.path == *config));
            // every write leaves the link on the header UART at the protocol's speed, for MOHAJER and Poori
            text = fix_link(r, &mut p, text, owner);
            if let Some(bin) = owner.and_then(|b| b.main_binary()).filter(|b| b.scanned()) {
                let compat = cfg::compatibility(&cfg::parse(&text).kv, bin);
                let unknown: Vec<&String> = compat.unknown_keys.iter().filter(|k| changes.iter().any(|c| &c.key == *k)).collect();
                if !unknown.is_empty() {
                    p.notes.push(note("config.unknown_keys", json!({"count": unknown.len(), "keys": unknown})));
                }
            }
            p.steps.push(edit(config, f, text));
            let mut written = vec![config.clone()];
            // the board's flight config: the same keys go into its serial-HIL config, all but the data source
            let target = if *sync == Some(false) { None } else { crate::configs::mirror_target(r, config) };
            if let Some(h) = target {
                let (same, own): (Vec<&(String, String)>, Vec<&(String, String)>) = values.iter().partition(|(k, _)| !crate::configs::is_data_source_key(k));
                let hf = file(files, &h.path)?;
                let mut ht = hf.text.clone().unwrap_or_default();
                for (k, v) in &same {
                    if let Some((section, key)) = k.rsplit_once('.') {
                        ht = cfg::set_value(&ht, section, key, v);
                    }
                }
                ht = fix_link(r, &mut p, ht, owner);
                if hf.text.as_deref() != Some(ht.as_str()) {
                    p.steps.push(edit(&h.path, hf, ht));
                    written.push(h.path.clone());
                }
                if !same.is_empty() {
                    p.notes.push(note("sync.mirrored", json!({"config": h.name, "keys": same.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>()})));
                }
                if !own.is_empty() {
                    p.notes.push(note("sync.data_source_kept", json!({"config": h.name, "keys": own.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>()})));
                }
            } else if let Some(roles) = crate::configs::board_roles(r).filter(|x| x.hil.as_ref().is_some_and(|h| h.path == *config)) {
                // the serial-HIL config alone: the flight config keeps its values
                let differs: Vec<&str> = values.iter().map(|(k, _)| k.as_str()).filter(|k| !crate::configs::is_data_source_key(k)).collect();
                if !differs.is_empty() {
                    p.notes.push(note("sync.hil_only", json!({"flight": roles.flight.map(|f| f.name), "keys": differs})));
                }
            }
            if derive::active_build(r).and_then(|a| a.config_real).is_some_and(|a| written.contains(&a)) {
                if *restart == Some(false) {
                    p.notes.push(note("config.restart_later", json!({})));
                } else {
                    p.steps.extend(restart_steps(&[SERVICE]));
                }
            }
        }
        Action::CarryConfig { config, to_build } => {
            let to = real_build(r, to_build)?;
            let name = config.rsplit('/').next().unwrap_or(config);
            let dst = format!("{}/config/{}", to.real.as_deref().unwrap_or(&to.path), name);
            if to.configs.iter().any(|c| c.path == dst) {
                return Err(Error::Other(format!("{dst} already exists")));
            }
            let src_kv = r.builds().iter().flat_map(|b| b.configs.iter()).find(|c| c.path == *config).and_then(|c| c.kv.clone());
            if let (Some(kv), Some(bin)) = (src_kv, to.main_binary().filter(|b| b.scanned())) {
                let compat = cfg::compatibility(&kv, bin);
                if !compat.unknown_keys.is_empty() {
                    p.notes.push(note("config.unknown_keys", json!({"count": compat.unknown_keys.len(), "keys": compat.unknown_keys})));
                }
            }
            p.steps.push(Step::CopyFile { src: config.clone(), dst });
        }
        Action::SwitchBuild { to_build } => plan_switch(r, &mut p, to_build)?,
        Action::Activate { config } => {
            let owner = owner_build(r, config).ok_or_else(|| Error::NotFound(config.clone()))?;
            if let Some(roles) = crate::configs::board_roles(r).filter(|x| x.hil.as_ref().is_some_and(|h| h.path == *config)) {
                p.notes.push(note("hil.activated", json!({"flight": roles.flight.map(|f| f.name)})));
            }
            let a = derive::active_build(r).ok_or_else(|| Error::NotFound("basir-hil.service".into()))?;
            if a.unit_build.as_deref() == Some(owner.name.as_str()) {
                plan_select(r, &mut p, &owner.name, config, files)?;
            } else {
                // the new build's run script first (it is not live yet), then the switch and the restart
                plan_select(r, &mut p, &owner.name, config, files)?;
                plan_switch(r, &mut p, &owner.name)?;
                // what the switch says about the build's own config no longer applies: this one is chosen
                p.notes.retain(|n| !matches!(n.code, "switch.config" | "switch.current_config_ignored" | "config.not_service_build"));
            }
        }
        Action::PrepareHil { recording, name, base_config } => plan_prepare_hil(r, &mut p, recording, name, base_config.as_deref(), files, station_unix)?,
        Action::ApplyCalibration { config, label, calibration } => plan_calibration(r, &mut p, config, label, calibration, files)?,
        Action::SetPowerMode { mode } => {
            let pm = r.health.as_ref().map(|h| &h.power_mode).ok_or_else(|| Error::NotFound("power mode".into()))?;
            let id = pm.modes.iter().find(|m| &m.name == mode).map(|m| m.id).ok_or_else(|| Error::Other(format!("no power mode {mode} on this board")))?;
            if pm.name.as_deref() == Some(mode.as_str()) {
                return Err(Error::Other(format!("the board is already in {mode}")));
            }
            p.steps.push(Step::Sudo { what: "power", command: format!("echo NO | nvpmodel -m {id}") });
        }
        Action::SetClock => {
            p.notes.push(note("clock.station_time", json!({"station_unix": station_unix.round()})));
            p.steps.push(Step::Sudo { what: "clock", command: "date -u -s @{STATION_UNIX}".into() });
        }
        Action::DisableLegacyAgent => {
            p.steps.push(Step::Sudo { what: "disable_agent", command: "systemctl disable --now basir-agent.service".into() });
        }
        Action::SetMode { mode } => {
            let now = derive::board_mode(r);
            if now == mode.as_str() {
                return Err(Error::Other(format!("the board is already in {mode} mode")));
            }
            let installed = |u: &str| r.unit(u).map(|x| x.installed()).unwrap_or(false);
            match mode.as_str() {
                "logger" => {
                    if !installed("camera_logger.service") {
                        return Err(Error::Other("camera_logger is not installed on this board".into()));
                    }
                    p.notes.push(note("mode.logger", json!({})));
                    let ir = if installed("ir-camera-up.service") { " && systemctl enable ir-camera-up.service" } else { "" };
                    p.steps.push(Step::Sudo {
                        what: "mode",
                        command: format!("systemctl disable basir-hil.service basir-bridge.service; systemctl stop basir-hil.service; {BRIDGE_STOP}; systemctl enable --now camera_logger.service{ir}"),
                    });
                }
                "hil" => {
                    if !installed(SERVICE) {
                        return Err(Error::Other("basir-hil is not installed on this board".into()));
                    }
                    let cfg = derive::active_build(r).and_then(|a| a.config_name);
                    p.notes.push(note("mode.hil", json!({"config": cfg})));
                    let bridge = if installed("basir-bridge.service") { "basir-bridge.service " } else { "" };
                    p.steps.push(Step::Sudo {
                        what: "mode",
                        command: format!("systemctl disable --now camera_logger.service; systemctl enable --now {bridge}basir-hil.service"),
                    });
                }
                other => return Err(Error::Other(format!("unknown mode {other}"))),
            }
        }
        Action::EnableServices => {
            p.steps.push(Step::Sudo { what: "enable", command: "systemctl daemon-reload && systemctl enable basir-bridge.service basir-hil.service".into() });
        }
        Action::PrepareUart => {
            let user = r.identity.as_ref().and_then(|i| i.user.clone()).unwrap_or_else(|| "vns".into());
            if !user.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
                return Err(Error::Other(format!("unexpected user name {user}")));
            }
            p.notes.push(note("uart.relogin", json!({"user": user})));
            // a login prompt on the MOHAJER pins would eat its packets: the serial getty on that line goes,
            // and whatever other unit runs one there (nvgetty on the Nano); a console elsewhere (ttyTCU0) stays
            let header = crate::setup::header_uart(r);
            let port = header.port.clone().ok_or_else(|| Error::Other(format!("the 40-pin header UART of this board is not known ({}); the station does not guess one", header.reason)))?;
            let tty = port.trim_start_matches("/dev/").to_string();
            if !tty.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return Err(Error::Other(format!("unexpected serial port {port}")));
            }
            let mut units = vec![format!("serial-getty@{tty}.service")];
            for g in r.devices.as_ref().map(|d| d.gettys.as_slice()).unwrap_or_default() {
                if g.tty == port {
                    if let Some(u) = g.unit.as_ref().filter(|u| u.bytes().all(|b| b.is_ascii_alphanumeric() || b"@._-".contains(&b))) {
                        if !units.contains(u) {
                            units.push(u.clone());
                        }
                    }
                }
            }
            p.notes.push(note("uart.port", json!({"port": port})));
            p.steps.push(Step::Sudo { what: "uart", command: format!("systemctl disable --now {} 2>/dev/null; usermod -aG dialout {user}", units.join(" ")) });
        }
        // planned from the board's boot set-up (`camera_driver::plan`), which the station reads first
        Action::InstallCameraDriver { .. } => return Err(Error::Other("the camera driver plan needs the board's boot facts".into())),
        Action::Power { op } => plan_power(r, &mut p, op)?,
        Action::DeleteRecordings { paths } => plan_delete_recordings(r, &mut p, paths)?,
        Action::DeleteConfigs { configs } => plan_delete_configs(r, &mut p, configs, station_unix)?,
        Action::TidyConfigs { builds } => crate::configs::plan_tidy(r, &mut p, builds, station_unix)?,
        Action::RestoreConfigs { archive } => crate::configs::plan_restore(r, &mut p, archive)?,
        Action::MakeSerialHil { recording, data_file, images_dir, tiles_root, dem_path, activate } => {
            let req = crate::configs::HilRequest {
                recording: recording.as_deref(),
                data_file: data_file.as_deref(),
                images_dir: images_dir.as_deref(),
                tiles_root: tiles_root.as_deref(),
                dem_path: dem_path.as_deref(),
                activate: *activate,
            };
            crate::configs::plan_make_hil(r, &mut p, &req, files)?
        }
        Action::SwitchHilDataset { data_file, tiles_root, dem_path, .. } => {
            let req = crate::field::SwitchRequest { data_file: data_file.clone(), tiles_root: tiles_root.clone(), dem_path: dem_path.clone() };
            crate::field::plan_switch(r, &mut p, &req, files)?
        }
    }
    p.needs_sudo = p.steps.iter().any(|s| matches!(s, Step::Sudo { .. }));
    Ok(p)
}

// ─────────────────────────────── running ───────────────────────────────

#[derive(Debug, Clone, Default, Serialize)]
pub struct StepResult {
    pub ok: bool,
    pub detail: Value,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Outcome {
    pub ok: bool,
    pub results: Vec<StepResult>,
    pub error: Option<String>,
}

/// Told which step of a plan starts now: `(index, total)`.
#[derive(Clone)]
pub struct StepProgress(pub std::sync::Arc<dyn Fn(usize, usize) + Send + Sync>);

impl std::fmt::Debug for StepProgress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StepProgress")
    }
}

#[derive(Debug, Clone, Default)]
pub struct RunOptions {
    /// Run the file operations under this root (tests).
    pub root: Option<String>,
    /// Record sudo commands instead of running them (tests).
    pub dry_sudo: bool,
    /// Called as each step (or batch of file steps) starts, so the UI can say what is happening.
    pub progress: Option<StepProgress>,
}

fn b64(s: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(s.len().div_ceil(3) * 4);
    for c in s.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18 & 63) as usize] as char);
        out.push(T[(n >> 12 & 63) as usize] as char);
        out.push(if c.len() > 1 { T[(n >> 6 & 63) as usize] as char } else { '=' });
        out.push(if c.len() > 2 { T[(n & 63) as usize] as char } else { '=' });
    }
    out
}

async fn file_ops(session: &Session, ops: Vec<Value>, stamp: &str, opts: &RunOptions) -> Result<Value> {
    // deleting a logger session (tens of thousands of images) takes a while
    let deletes = ops.iter().filter(|o| o["op"] == "delete_dir").count() as u64;
    let req = json!({"ops": ops, "stamp": stamp});
    let mut cmd = format!("python3 -I -B - --request {}", b64(req.to_string().as_bytes()));
    if let Some(root) = &opts.root {
        cmd.push_str(&format!(" --root {}", shell_quote(root)));
    }
    let out = session.exec(&cmd, Some(SCRIPT.as_bytes()), std::time::Duration::from_secs((30 + 180 * deletes).min(1800))).await?;
    serde_json::from_slice::<Value>(&out.stdout).map_err(|_| Error::Other(format!("actions script: {}", out.stderr_text().trim())))
}

async fn sudo(session: &Session, command: &str, password: Option<&str>, opts: &RunOptions) -> Result<String> {
    if opts.dry_sudo {
        return Ok(format!("dry-run: {command}"));
    }
    let wrapped = format!("sudo -S -p '' -- sh -c {}", shell_quote(command));
    let input = password.map(|p| format!("{p}\n"));
    let out = session.exec(&wrapped, input.as_deref().map(|s| s.as_bytes()), std::time::Duration::from_secs(60)).await?;
    if out.ok() {
        return Ok(out.stdout_text());
    }
    let err = out.stderr_text();
    if err.contains("incorrect password") || err.contains("Sorry, try again") || err.contains("a password is required") || err.contains("no password was provided") {
        return Err(Error::SudoRejected);
    }
    Err(Error::Other(format!("`{command}` failed: {}", err.trim())))
}

/// Run a plan. Consecutive file edits go to the board together; sudo steps one by one; the
/// first failure stops the rest. An audit line is written either way.
pub async fn run(session: &Session, plan: &Plan, sudo_password: Option<&str>, station_unix: f64, who: &str, opts: &RunOptions) -> Outcome {
    let stamp = chrono_stamp(station_unix);
    let mut out = Outcome { ok: true, ..Default::default() };
    let mut batch: Vec<Value> = Vec::new();
    let mut i = 0;
    let steps = &plan.steps;
    let tell = |k: usize| {
        if let Some(p) = &opts.progress {
            (p.0)(k, steps.len());
        }
    };
    while i <= steps.len() {
        let flush = i == steps.len() || matches!(steps[i], Step::Sudo { .. } | Step::InstallFile { .. } | Step::SudoEditFile { .. });
        if flush && !batch.is_empty() {
            let n = batch.len();
            tell(i - n);
            match file_ops(session, std::mem::take(&mut batch), &stamp, opts).await {
                Ok(v) if v["ok"].as_bool() == Some(true) => {
                    for r in v["results"].as_array().cloned().unwrap_or_default() {
                        out.results.push(StepResult { ok: true, detail: r, error: None });
                    }
                }
                Ok(v) => {
                    for r in v["results"].as_array().cloned().unwrap_or_default() {
                        out.results.push(StepResult { ok: true, detail: r, error: None });
                    }
                    let e = v["error"].as_str().unwrap_or("failed").to_string();
                    out.results.push(StepResult { ok: false, detail: Value::Null, error: Some(e.clone()) });
                    out.ok = false;
                    out.error = Some(e);
                    let _ = n;
                    break;
                }
                Err(e) => {
                    out.ok = false;
                    out.error = Some(e.to_string());
                    break;
                }
            }
        }
        if i == steps.len() {
            break;
        }
        match &steps[i] {
            Step::EditFile { path, md5, content, backup_dir, .. } => {
                let mut op = json!({"op": "write_file", "path": path, "content_b64": b64(content.as_bytes()), "expect_md5": md5});
                if let Some(d) = backup_dir {
                    op["backup_dir"] = json!(d);
                }
                batch.push(op);
            }
            Step::ArchiveMove { path, dst, .. } => batch.push(json!({"op": "archive_move", "path": path, "dst": dst})),
            Step::RemoveEmptyDir { path } => batch.push(json!({"op": "rmdir_empty", "path": path})),
            Step::CopyFile { src, dst } => batch.push(json!({"op": "copy_file", "src": src, "dst": dst})),
            Step::CreateFile { path, content, .. } => batch.push(json!({"op": "create_file", "path": path, "content_b64": b64(content.as_bytes())})),
            Step::MakeDataset { run, .. } => batch.push(json!({"op": "make_dataset", "run": run})),
            Step::DeleteDir { path, root, .. } => batch.push(json!({"op": "delete_dir", "path": path, "root": root, "guard_s": GUARD_S})),
            Step::TrashFile { path, dst } => batch.push(json!({"op": "trash_file", "path": path, "dst": dst})),
            Step::SwitchLink { link, to, history, .. } => {
                batch.push(json!({"op": "switch_symlink", "link": link, "target": to, "history": history}))
            }
            Step::InstallFile { path, md5, mode, content, .. } => {
                tell(i);
                let r = sudo_put(session, path, content, md5, Some(mode), None, &stamp, sudo_password, opts).await;
                if !step_result(&mut out, path, r) {
                    break;
                }
            }
            Step::SudoEditFile { path, md5, content, .. } => {
                tell(i);
                let want = format!("{:x}", md5::compute(content.as_bytes()));
                let r = sudo_put(session, path, content.as_bytes(), &want, None, Some(md5), &stamp, sudo_password, opts).await;
                if !step_result(&mut out, path, r) {
                    break;
                }
            }
            Step::Sudo { command, .. } => {
                tell(i);
                let cmd = command.replace("{STATION_UNIX}", &format!("{}", station_unix.round() as i64));
                match sudo(session, &cmd, sudo_password, opts).await {
                    Ok(s) => out.results.push(StepResult { ok: true, detail: json!({"command": cmd, "output": s.trim()}), error: None }),
                    Err(e) => {
                        out.results.push(StepResult { ok: false, detail: json!({"command": cmd}), error: Some(e.to_string()) });
                        out.ok = false;
                        out.error = Some(e.to_string());
                        if matches!(e, Error::SudoRejected) {
                            out.error = Some("sudo.rejected".into());
                        }
                        break;
                    }
                }
            }
        }
        i += 1;
    }
    // the board's own record of what the station did
    if let Some(home) = audit_home(plan) {
        let line = format!(
            "{} {} {} {} {}",
            stamp,
            who,
            serde_json::to_string(&plan.action).unwrap_or_default(),
            if out.ok { "ok" } else { "FAILED" },
            out.error.clone().unwrap_or_default()
        );
        let _ = file_ops(session, vec![json!({"op": "append_line", "path": home, "line": line})], &stamp, opts).await;
    }
    out
}

fn audit_home(plan: &Plan) -> Option<String> {
    // next to the build history files, in the folder that holds the Basir_HIL directories
    for s in &plan.steps {
        let p = match s {
            Step::EditFile { path, .. } => path,
            Step::CopyFile { dst, .. } => dst,
            Step::CreateFile { path, .. } => path,
            Step::SwitchLink { link, .. } => link,
            Step::TrashFile { path, .. } => path,
            // the build's side of a move (the archive lies beside the builds, its names start with theirs)
            Step::ArchiveMove { path, dst, .. } => {
                if path.contains(&format!("/{}/", crate::configs::ARCHIVE_DIR)) { dst } else { path }
            }
            Step::RemoveEmptyDir { path } => path,
            Step::MakeDataset { .. } | Step::Sudo { .. } | Step::InstallFile { .. } | Step::SudoEditFile { .. } | Step::DeleteDir { .. } => continue,
        };
        if p.contains(&format!("/{}/", crate::configs::ARCHIVE_DIR)) {
            if let Some(pos) = p.find(&format!("/{}/", crate::configs::ARCHIVE_DIR)) {
                return Some(format!("{}/basir_station_audit.log", &p[..pos]));
            }
        }
        if let Some(pos) = p.find("/Basir_HIL") {
            return Some(format!("{}/basir_station_audit.log", &p[..pos]));
        }
    }
    // a board with no BASIR yet: the login user's home
    plan.home.as_deref().filter(|h| h.starts_with('/') && !h.contains("..")).map(|h| format!("{}/basir_station_audit.log", h.trim_end_matches('/')))
}

/// Record one root file step; false stops the run.
fn step_result(out: &mut Outcome, path: &str, r: Result<String>) -> bool {
    match r {
        Ok(s) => {
            out.results.push(StepResult { ok: true, detail: json!({"path": path, "output": s.trim()}), error: None });
            true
        }
        Err(e) => {
            out.results.push(StepResult { ok: false, detail: json!({"path": path}), error: Some(e.to_string()) });
            out.ok = false;
            out.error = Some(if matches!(e, Error::SudoRejected) { "sudo.rejected".into() } else { e.to_string() });
            false
        }
    }
}

/// Put `content` at `path` as root. The bytes go to a private temp file as the login user first
/// (so a sudo that asks no password can never swallow them), their md5 is checked there, then one
/// sudo command checks the file it replaces (`expect_md5`), keeps it as `<path>.basir-<stamp>` and
/// writes the new one: `install -m mode` for a station file, in place (owner, mode kept) for an edit.
#[allow(clippy::too_many_arguments)]
async fn sudo_put(
    session: &Session,
    path: &str,
    content: &[u8],
    md5: &str,
    mode: Option<&str>,
    expect_md5: Option<&str>,
    stamp: &str,
    password: Option<&str>,
    opts: &RunOptions,
) -> Result<String> {
    let path = safe_path(path)?;
    if let Some(m) = mode {
        if !(m.len() == 4 && m.bytes().all(|b| (b'0'..=b'7').contains(&b))) {
            return Err(Error::Other(format!("unusual mode {m}")));
        }
    }
    if !md5.bytes().all(|b| b.is_ascii_hexdigit()) || expect_md5.is_some_and(|e| !e.bytes().all(|b| b.is_ascii_hexdigit())) {
        return Err(Error::Other("not an md5".into()));
    }
    let up = session.exec("umask 077; t=$(mktemp \"${TMPDIR:-/tmp}/.basir-put.XXXXXX\") && cat > \"$t\" && echo \"$t\"", Some(content), std::time::Duration::from_secs(60)).await?;
    let tmp = up.stdout_text().trim().to_string();
    if !up.ok() || tmp.is_empty() {
        return Err(Error::Other(format!("upload of {path}: {}", up.stderr_text().trim())));
    }
    let tmp = safe_path(&tmp)?.to_string();
    let dst = match &opts.root {
        Some(r) => format!("{}{path}", r.trim_end_matches('/')),
        None => path.to_string(),
    };
    let q = shell_quote;
    let mut script = format!("set -e; t={}; d={}; trap 'rm -f \"$t\"' EXIT; ", q(&tmp), q(&dst));
    script.push_str(&format!("[ \"$(md5sum < \"$t\" | cut -d' ' -f1)\" = {md5} ] || {{ echo 'the file arrived damaged' >&2; exit 3; }}; "));
    if let Some(e) = expect_md5.filter(|e| !e.is_empty()) {
        script.push_str(&format!("[ \"$(md5sum < \"$d\" | cut -d' ' -f1)\" = {e} ] || {{ echo \"$d changed since it was read\" >&2; exit 4; }}; "));
    }
    script.push_str(&format!("if [ -e \"$d\" ]; then cp -a \"$d\" \"$d.basir-{stamp}\"; fi; mkdir -p \"$(dirname \"$d\")\"; "));
    match mode {
        Some(m) => script.push_str(&format!("install -m {m} \"$t\" \"$d\"; ")),
        None => script.push_str("cat \"$t\" > \"$d\"; "),
    }
    script.push_str("sync; echo written");
    if opts.dry_sudo {
        // tests: run it as this user under the test root
        let out = session.exec(&format!("sh -c {}", q(&script)), None, std::time::Duration::from_secs(60)).await?;
        return if out.ok() { Ok(out.stdout_text()) } else { Err(Error::Other(out.stderr_text().trim().to_string())) };
    }
    sudo(session, &script, password, opts).await
}

pub(crate) fn chrono_stamp(unix: f64) -> String {
    // YYYYmmdd-HHMMSS in UTC, without a date library
    let secs = unix.max(0.0) as i64;
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (h, m, s) = (rem / 3600, rem % 3600 / 60, rem % 60);
    // civil from days (Howard Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    format!("{y:04}{mo:02}{d:02}-{h:02}{m:02}{s:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> ProbeReport {
        let p = format!("{}/../../fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        ProbeReport::parse(&std::fs::read(p).unwrap()).unwrap()
    }

    #[test]
    fn diff_shows_only_the_change() {
        let a = "a\nb\nc\nd\ne\nf\ng\nh\n";
        let b = "a\nb\nc\nd\nE\nf\ng\nh\n";
        let d = line_diff(a, b, 1);
        let ops: String = d.iter().map(|x| x.op).collect();
        assert_eq!(ops, "~ -+ ~");
        assert_eq!(d.iter().find(|x| x.op == '+').unwrap().new, Some(5));
    }

    #[test]
    fn run_script_edits() {
        let s = "BASE_DIR=\"/x\"\nCONFIG=\"$BASE_DIR/config/a.cfg\"\nexec \"$BINARY\" \"$CONFIG\" >> \"$LOGFILE\" 2>&1\n";
        let n = add_no_viz(s).unwrap();
        assert!(n.contains("exec \"$BINARY\" \"$CONFIG\" --no-viz >> \"$LOGFILE\" 2>&1\n"), "{n}");
        assert!(add_no_viz(&n).is_none(), "added twice");
        let c = set_config_line(s, "/home/vns/Desktop/moj/Basir_HIL_06314e5/config/b.cfg").unwrap();
        assert!(c.contains("CONFIG=\"/home/vns/Desktop/moj/Basir_HIL_06314e5/config/b.cfg\"\n"));
        assert_eq!(c.lines().count(), 3);
    }

    #[test]
    fn stamp() {
        assert_eq!(chrono_stamp(1_792_600_000.0), "20261021-162640");
        assert_eq!(chrono_stamp(0.0), "19700101-000000");
    }

    #[test]
    fn switch_plan_through_the_symlink() {
        let r = fixture("probe_vns_full.json");
        let p = plan(&r, &Action::SwitchBuild { to_build: "Basir_HIL_8244240".into() }, &[], 0.0).unwrap();
        assert!(p.needs_sudo);
        match &p.steps[0] {
            Step::SwitchLink { link, from, to, history } => {
                assert_eq!(link, "/home/vns/Desktop/moj/Basir_HIL");
                assert_eq!(from, "Basir_HIL_06314e5");
                assert_eq!(to, "Basir_HIL_8244240");
                assert_eq!(history, "/home/vns/Desktop/moj/basir_symlink_history.txt");
            }
            s => panic!("{s:?}"),
        }
        let cmds: Vec<String> = p.steps.iter().filter_map(|s| match s { Step::Sudo { command, .. } => Some(command.clone()), _ => None }).collect();
        assert_eq!(cmds, vec![format!("{BRIDGE_STOP}; systemctl start basir-bridge.service"), "systemctl restart basir-hil.service".to_string()]);
        let codes: Vec<&str> = p.notes.iter().map(|n| n.code).collect();
        assert!(codes.contains(&"switch.current_config_ignored"), "{codes:?}");
        let ign = p.notes.iter().find(|n| n.code == "switch.current_config_ignored").unwrap();
        assert_eq!(ign.params["keys"], json!(["classical.mosaic_source"]));
        assert!(plan(&r, &Action::SwitchBuild { to_build: "Basir_HIL_06314e5".into() }, &[], 0.0).is_err(), "already running");
    }

    #[test]
    fn power_stops_basir_first_and_answers_before_the_link_goes() {
        let r = fixture("probe_vns_full.json");
        for (op, verb) in [("poweroff", "poweroff"), ("reboot", "reboot")] {
            let p = plan(&r, &Action::Power { op: op.into() }, &[], 0.0).unwrap();
            assert!(p.needs_sudo);
            // two steps the UI can name: BASIR stops (cleanly; the bridge within 5 s), then the power command
            let Step::Sudo { what, command } = &p.steps[0] else { panic!() };
            assert_eq!(*what, "stop_basir");
            assert_eq!(command, "systemctl stop basir-hil.service; { timeout 5 systemctl stop basir-bridge.service || systemctl kill --signal=SIGKILL basir-bridge.service; }");
            let Step::Sudo { what, command } = &p.steps[1] else { panic!() };
            assert_eq!(*what, verb);
            assert!(command.starts_with("sync; systemd-run --on-active=3"), "{command}");
            assert!(command.contains(&format!("systemctl {verb} || {{ nohup sh -c 'sleep 3; systemctl {verb}'")), "{command}");
            assert!(p.notes.iter().any(|n| n.code == format!("power.{verb}")), "{:?}", p.notes);
            assert!(p.notes.iter().any(|n| n.code == "power.mohajer_live"), "MOHAJER is sending on the fixture board");
        }
        assert!(plan(&r, &Action::Power { op: "halt; rm -rf /".into() }, &[], 0.0).is_err());
    }

    #[test]
    fn deleting_recordings_never_touches_one_being_written() {
        let mut r = fixture("probe_vns_full.json");
        let root = "/home/vns/Desktop/Important_temp/run_outputs";
        let old = format!("{root}/run_20260907_101912_150");
        let live = format!("{root}/run_20260907_101912_155");
        r.runtime.as_mut().unwrap().run_dir = Some(live.clone());
        let p = plan(&r, &Action::DeleteRecordings { paths: vec![old.clone(), live.clone(), old.clone()] }, &[], 0.0).unwrap();
        assert_eq!(p.steps.len(), 1, "the run BASIR writes now is left out, a repeat counted once");
        let Step::DeleteDir { path, root: rr, measured, .. } = &p.steps[0] else { panic!() };
        assert_eq!((path.as_str(), rr.as_str(), *measured), (old.as_str(), root, false));
        assert!(p.notes.iter().any(|n| n.code == "delete.skipped_basir" && n.params["path"] == json!(live)));
        assert_eq!(p.notes[0].code, "delete.permanent");
        assert!(!p.needs_sudo, "the login user owns the recordings");
        // measured sizes come with the plan; a folder written seconds ago is left out too
        r.sizes = Some(vec![
            crate::model::DirSize { path: old.clone(), exists: true, bytes: 5_000_000, files: 40, images: 30, newest_age_s: Some(4000.0), complete: true },
        ]);
        let p = plan(&r, &Action::DeleteRecordings { paths: vec![old.clone()] }, &[], 0.0).unwrap();
        assert!(matches!(&p.steps[0], Step::DeleteDir { bytes: 5_000_000, images: 30, measured: true, .. }));
        assert_eq!(p.notes[0].params["bytes"], json!(5_000_000));
        r.sizes.as_mut().unwrap()[0].newest_age_s = Some(3.0);
        assert!(plan(&r, &Action::DeleteRecordings { paths: vec![old.clone()] }, &[], 0.0).is_err(), "nothing left to delete");
        // only listed recordings, nothing else on the board
        for bad in [root.to_string(), "/home/vns".into(), format!("{root}/run_x"), "/home/vns/Desktop/moj/Basir_HIL_06314e5".into(), format!("{old}/frames")] {
            assert!(plan(&r, &Action::DeleteRecordings { paths: vec![bad.clone()] }, &[], 0.0).is_err(), "{bad}");
        }
        // the session a running logger writes
        let mut r = fixture("probe_vns_full.json");
        let sess = "/home/vns/Camera_logger/16_2023-11-21_22-10-00";
        r.logger = Some(crate::model::LoggerRuntime { active: true, session: Some(sess.into()), ..Default::default() });
        assert!(busy_recordings(&r).iter().any(|(p, w)| p == sess && *w == "logger"));
        assert!(plan(&r, &Action::DeleteRecordings { paths: vec![sess.into()] }, &[], 0.0).is_err());
    }

    #[test]
    fn deleted_configs_are_kept_and_the_running_one_stays() {
        let r = fixture("probe_vns_full.json");
        let active = derive::active_build(&r).and_then(|a| a.config_real).unwrap();
        assert!(plan(&r, &Action::DeleteConfigs { configs: vec![active.clone()] }, &[], 0.0).is_err());
        let b = r.build("Basir_HIL_06314e5").unwrap();
        let other = b.configs.iter().find(|c| c.path != active).unwrap().path.clone();
        let p = plan(&r, &Action::DeleteConfigs { configs: vec![other.clone()] }, &[], 1_792_600_000.0).unwrap();
        let Step::ArchiveMove { path, dst, what } = &p.steps[0] else { panic!() };
        assert_eq!((path, *what), (&other, "config"));
        let name = other.rsplit('/').next().unwrap();
        // into the archive beside the builds, not a folder in config/
        assert_eq!(dst, &format!("/home/vns/Desktop/moj/.config_archive/Basir_HIL_06314e5_20261021-162640/{name}"));
        assert_eq!(p.notes[0].code, "configs.trash");
        assert!(plan(&r, &Action::DeleteConfigs { configs: vec!["/etc/passwd".into()] }, &[], 0.0).is_err());
    }

    #[test]
    fn the_autopilot_port_is_fixed_to_the_header_uart() {
        let r = fixture("probe_vns_full.json");
        let cfg_path = "/home/vns/Desktop/moj/Basir_HIL_06314e5/config/serial_hil_imx_flight.cfg";
        let hil_path = "/home/vns/Desktop/moj/Basir_HIL_06314e5/config/serial_hil_dataset.cfg";
        let files = [ft(cfg_path, "[streamer]\nport = /dev/ttyTHS2\nbaud_rate = 115200\n[map]\nmax_zoom = 18\n"), ft(hil_path, "[streamer]\nport = /dev/ttyUSB1\n[hil_camera_serial]\nenabled = false\n")];
        // naming another port is refused
        let a = Action::SetConfigValues { config: cfg_path.into(), changes: vec![KeyChange { key: "streamer.port".into(), value: "/dev/ttyUSB0".into() }], restart: Some(false), sync: None };
        assert!(plan(&r, &a, &files, 0.0).is_err());
        // any other write puts the link on the header UART at MOHAJER's speed, and says so
        let a = Action::SetConfigValues { config: cfg_path.into(), changes: vec![KeyChange { key: "map.max_zoom".into(), value: "19".into() }], restart: Some(false), sync: None };
        let p = plan(&r, &a, &files, 0.0).unwrap();
        let Step::EditFile { content, .. } = &p.steps[0] else { panic!() };
        let kv = cfg::parse(content).kv;
        assert_eq!((kv["streamer.port"].as_str(), kv["streamer.baud_rate"].as_str(), kv["map.max_zoom"].as_str()), ("/dev/ttyTHS1", "921600", "19"));
        // the serial HIL config gets the change and the same port, the fix said once
        let Step::EditFile { path, content, .. } = &p.steps[1] else { panic!("{:?}", p.steps) };
        let hk = cfg::parse(content).kv;
        assert_eq!((path.as_str(), hk["streamer.port"].as_str(), hk["map.max_zoom"].as_str()), (hil_path, "/dev/ttyTHS1", "19"));
        assert!(p.notes.iter().any(|n| n.code == "config.link_fixed"), "{:?}", p.notes);
        // PrepareUart frees exactly that UART
        let p = plan(&r, &Action::PrepareUart, &[], 0.0).unwrap();
        let Step::Sudo { command, .. } = &p.steps[0] else { panic!() };
        assert!(command.starts_with("systemctl disable --now serial-getty@ttyTHS1.service"), "{command}");
        let mut r2 = r.clone();
        r2.identity.as_mut().unwrap().model = Some("Unknown carrier".into());
        assert!(plan(&r2, &Action::PrepareUart, &[], 0.0).is_err(), "an unknown 40-pin UART is never guessed");
    }

    /// basir-bridge of older builds deadlocks on SIGTERM: no plan waits its 90 s stop timeout for it.
    #[test]
    fn the_bridge_is_never_waited_for() {
        let r = fixture("probe_vns_full.json");
        let cmd = |a: Action| -> Vec<String> {
            plan(&r, &a, &[], 0.0).unwrap().steps.iter().filter_map(|s| match s { Step::Sudo { command, .. } => Some(command.clone()), _ => None }).collect()
        };
        let svc = |op: &str, unit: &str| cmd(Action::Service { unit: unit.into(), op: op.into() });
        assert_eq!(svc("stop", "basir-bridge.service"), vec![BRIDGE_STOP.to_string()]);
        assert_eq!(svc("restart", "basir-bridge"), vec![format!("{BRIDGE_STOP}; systemctl start basir-bridge.service")]);
        assert_eq!(svc("start", "basir-bridge.service"), vec!["systemctl start basir-bridge.service".to_string()]);
        assert_eq!(svc("stop", "basir-hil.service"), vec!["systemctl stop basir-hil.service".to_string()], "BASIR itself stops cleanly");
        // every command a plan, a copy or a restore runs for the bridge is bounded, and is valid sh
        let mut all: Vec<String> = Vec::new();
        for op in ["poweroff", "reboot"] {
            all.extend(cmd(Action::Power { op: op.into() }));
        }
        all.extend(cmd(Action::SwitchBuild { to_build: "Basir_HIL_8244240".into() }));
        all.extend(cmd(Action::SetMode { mode: "logger".into() }));
        all.extend([svc("stop", "basir-bridge"), svc("restart", "basir-bridge")].concat());
        all.push(restart_bridge_and_basir());
        for c in &all {
            if c.contains("basir-bridge") && (c.contains("stop basir-bridge") || c.contains("restart basir-bridge")) {
                assert!(!c.contains("systemctl restart basir-bridge") && c.contains("timeout 5 systemctl stop basir-bridge.service"), "{c}");
            }
            #[cfg(unix)]
            {
                let ok = std::process::Command::new("sh").args(["-n", "-c", c]).status().map(|s| s.success()).unwrap_or(true);
                assert!(ok, "not valid sh: {c}");
            }
        }
    }

    #[test]
    fn service_whitelist() {
        let r = fixture("probe_vns_full.json");
        assert!(plan(&r, &Action::Service { unit: "basir-hil".into(), op: "restart".into() }, &[], 0.0).is_ok());
        assert!(plan(&r, &Action::Service { unit: "ssh".into(), op: "stop".into() }, &[], 0.0).is_err());
        assert!(plan(&r, &Action::Service { unit: "basir-hil".into(), op: "mask".into() }, &[], 0.0).is_err());
    }

    fn ft(path: &str, text: &str) -> FileText {
        FileText { path: path.into(), exists: true, text: Some(text.into()), md5: Some("0123456789abcdef".into()), real: None, error: None }
    }

    const SCRIPT: &str = "BASE_DIR=\"/x\"\nCONFIG=\"/home/vns/Desktop/moj/Basir_HIL_06314e5/config/serial_hil_imx_flight.cfg\"\nexec \"$BINARY\" \"$CONFIG\" >> \"$LOGFILE\" 2>&1\n";
    const FLIGHT_CFG: &str = "# Camera calibration TAKI_2026-10-18_HADI1\n[data]\nfile = /home/vns/Desktop/moj/data/Kashan_2/timestamps.txt   # old\nimages_dir = /home/vns/Desktop/moj/data/Kashan_2\nformat = new\n\n[map]\nlens_cx = 745.47\n\n[hil_camera_serial]\nenabled = true\nframe_log = true\n";

    fn service_files(r: &ProbeReport) -> Vec<FileText> {
        let b = r.build("Basir_HIL_06314e5").unwrap();
        vec![
            ft(&b.run_script.as_ref().unwrap().path, SCRIPT),
            ft("/home/vns/Desktop/moj/Basir_HIL_06314e5/config/serial_hil_imx_flight.cfg", FLIGHT_CFG),
        ]
    }

    #[test]
    fn prepare_hil_on_a_logger_session() {
        let r = fixture("probe_vns_full.json");
        let rec = "/home/vns/Camera_logger/15_2023-11-21_20-57-20";
        let a = Action::PrepareHil { recording: rec.into(), name: "HIL_TAKI_1405-07-28_Hadi1_Test2".into(), base_config: None };
        assert_eq!(files_needed(&r, &a).len(), 2, "the run script and the base config");
        let p = plan(&r, &a, &service_files(&r), 1_792_600_000.0).unwrap();
        // [CreateFile, EditFile(run script), restart]: a logger session needs no dataset made
        let kinds: Vec<&str> = p.steps.iter().map(|s| match s { Step::MakeDataset { .. } => "dataset", Step::CreateFile { .. } => "create", Step::EditFile { .. } => "edit", Step::Sudo { .. } => "sudo", _ => "other" }).collect();
        assert_eq!(kinds, vec!["create", "edit", "sudo"], "{kinds:?}");
        let Step::CreateFile { path, content, .. } = &p.steps[0] else { panic!() };
        assert_eq!(path, "/home/vns/Desktop/moj/Basir_HIL_06314e5/config/HIL_TAKI_1405-07-28_Hadi1_Test2.cfg");
        let parsed = cfg::parse(content);
        assert_eq!(parsed.kv["data.file"], format!("{rec}/timestamps.txt"));
        assert_eq!(parsed.kv["data.images_dir"], rec);
        assert_eq!(parsed.kv["hil_camera_serial.enabled"], "false");
        assert_eq!(parsed.kv["map.lens_cx"], "745.47", "the camera's own calibration is kept");
        assert_eq!(parsed.kv["hil_camera_serial.frame_log"], "true");
        assert!(content.starts_with("# HIL on the recording 15_2023-11-21_20-57-20 (logger)"), "{content}");
        assert!(content.contains("TAKI_2026-10-18_HADI1"), "the calibration label stays in the file");
        let Step::EditFile { content: script, .. } = &p.steps[1] else { panic!() };
        assert!(script.contains("CONFIG=\"/home/vns/Desktop/moj/Basir_HIL_06314e5/config/HIL_TAKI_1405-07-28_Hadi1_Test2.cfg\""), "{script}");
        assert!(script.contains("--no-viz"));
        assert!(p.needs_sudo);
        assert!(p.notes.iter().any(|n| n.code == "hil.base"), "{:?}", p.notes);
    }

    #[test]
    fn prepare_hil_on_a_basir_run_makes_the_dataset_first() {
        let r = fixture("probe_vns_full.json");
        let rec = "/home/vns/Desktop/Important_temp/run_outputs/run_20260907_123456_170";
        let a = Action::PrepareHil { recording: rec.into(), name: "HIL_run170".into(), base_config: None };
        let p = plan(&r, &a, &service_files(&r), 0.0).unwrap();
        let Step::MakeDataset { run, dst } = &p.steps[0] else { panic!("{:?}", p.steps[0]) };
        assert_eq!((run.as_str(), dst.as_str()), (rec, format!("{rec}/timestamps_hil.txt").as_str()));
        let Step::CreateFile { content, .. } = &p.steps[1] else { panic!() };
        let kv = cfg::parse(content).kv;
        assert_eq!(kv["data.file"], format!("{rec}/timestamps_hil.txt"));
        assert_eq!(kv["data.images_dir"], format!("{rec}/frames"));
    }

    #[test]
    fn prepare_hil_refuses_what_cannot_be_replayed() {
        let r = fixture("probe_vns_full.json");
        let files = service_files(&r);
        let go = |rec: &str, name: &str| plan(&r, &Action::PrepareHil { recording: rec.into(), name: name.into(), base_config: None }, &files, 0.0);
        // a run made without the live camera has no frames
        assert!(go("/home/vns/Desktop/Important_temp/run_outputs/run_20260907_101912_161", "HIL_x1").is_err());
        // a logger session that saved no timestamps
        assert!(go("/home/vns/Camera_logger/99_nothing", "HIL_x2").is_err());
        // names a file cannot have
        let ok = "/home/vns/Camera_logger/15_2023-11-21_20-57-20";
        for bad in ["", "a", "../x", "has space", "نام", "a/b", ".hidden", "x..y"] {
            assert!(go(ok, bad).is_err(), "{bad:?}");
        }
        // an existing config is never overwritten
        assert!(go(ok, "serial_hil_imx_flight").is_err());
        // a path with something odd in it never reaches a config file
        assert!(go("/home/vns/Camera_logger/15 x;rm", "HIL_x3").is_err());
    }

    #[test]
    fn activate_a_config_of_another_build_switches_to_it() {
        let r = fixture("probe_vns_full.json");
        let other = r.build("Basir_HIL_8244240").unwrap();
        let cfg_path = other.configs.first().expect("a config in the other build").path.clone();
        let script = other.run_script.as_ref().unwrap().path.clone();
        let a = Action::Activate { config: cfg_path.clone() };
        assert_eq!(files_needed(&r, &a), vec![script.clone()]);
        let p = plan(&r, &a, &[ft(&script, SCRIPT)], 0.0).unwrap();
        let kinds: Vec<&str> = p.steps.iter().map(|s| match s { Step::EditFile { .. } => "edit", Step::SwitchLink { .. } => "link", Step::Sudo { .. } => "sudo", _ => "other" }).collect();
        assert_eq!(kinds, vec!["edit", "link", "sudo", "sudo"], "the new build's script first, then the switch, then the restarts");
        let Step::EditFile { path, content, .. } = &p.steps[0] else { panic!() };
        assert_eq!(path, &script);
        assert!(content.contains(&format!("CONFIG=\"{cfg_path}\"")), "{content}");
        assert!(p.notes.iter().all(|n| n.code != "switch.config"), "{:?}", p.notes.iter().map(|n| n.code).collect::<Vec<_>>());
    }

    #[test]
    fn activate_a_config_of_the_running_build_only_edits() {
        let r = fixture("probe_vns_full.json");
        let b = r.build("Basir_HIL_06314e5").unwrap();
        let c = b.configs.iter().find(|c| c.path.ends_with("serial_hil_python_like.cfg")).expect("the dataset config");
        let p = plan(&r, &Action::Activate { config: c.path.clone() }, &service_files(&r), 0.0).unwrap();
        let kinds: Vec<&str> = p.steps.iter().map(|s| match s { Step::EditFile { .. } => "edit", Step::Sudo { .. } => "sudo", _ => "other" }).collect();
        assert_eq!(kinds, vec!["edit", "sudo"]);
    }

    #[test]
    fn power_mode_by_name() {
        let r = fixture("probe_troubled_full.json");
        let modes: Vec<String> = r.health.as_ref().unwrap().power_mode.modes.iter().map(|m| m.name.clone()).collect();
        let best = modes.iter().find(|n| n.contains("MAXN")).expect("MAXN in the fixture").clone();
        let p = plan(&r, &Action::SetPowerMode { mode: best }, &[], 0.0).unwrap();
        let Step::Sudo { command, what } = &p.steps[0] else { panic!() };
        assert_eq!(*what, "power");
        assert!(command.starts_with("echo NO | nvpmodel -m "), "{command}");
        assert!(plan(&r, &Action::SetPowerMode { mode: "TURBO".into() }, &[], 0.0).is_err());
        // already there: nothing to do
        let cur = r.health.as_ref().unwrap().power_mode.name.clone().unwrap();
        assert!(plan(&r, &Action::SetPowerMode { mode: cur }, &[], 0.0).is_err());
    }

    #[test]
    fn calibration_goes_into_three_sections_under_its_label() {
        let r = fixture("probe_vns_full.json");
        let cfg = "/home/vns/Desktop/moj/Basir_HIL_06314e5/config/serial_hil_imx_flight.cfg";
        let text = "# the flight config\n# Camera calibration TAKI_2026-10-18_HADI1 (old)\n[map]\nlens_cx = 745.47\nlens_cy = 579.29\n\n[ground_speed]\nfx = 950.48\n";
        let c = Calibration { fx: 951.2, fy: 950.9, cx: 744.1, cy: 580.3, dist: vec![0.07, -0.09, 0.0, 0.0, 0.03], rms: 0.27, fov_x: 74.9, fov_y: 59.6, method: "ro".into(), views: 31, width: 1456, height: 1088, sigma_px: Some(1.2), date: "2026-10-27".into() };
        let a = Action::ApplyCalibration { config: cfg.into(), label: "TAKI_2026-10-27_HADI2".into(), calibration: c.clone() };
        let hil = "/home/vns/Desktop/moj/Basir_HIL_06314e5/config/serial_hil_dataset.cfg";
        let hil_text = "# BASIR Station: serial HIL config, made from serial_hil_imx_flight.cfg.\n[map]\nlens_cx = 745.47\n[hil_camera_serial]\nenabled = false\n";
        let p = plan(&r, &a, &[ft(cfg, text), ft(hil, hil_text)], 0.0).unwrap();
        let Step::EditFile { content, .. } = &p.steps[0] else { panic!() };
        assert!(content.starts_with("# Camera calibration TAKI_2026-10-27_HADI2 (calibrated 2026-10-27)"), "{content}");
        // the board's serial HIL config: the same camera, the same keys
        let Step::EditFile { path, content: hc, .. } = &p.steps[1] else { panic!() };
        assert_eq!((path.as_str(), cfg::parse(hc).kv["map.lens_cx"].as_str()), (hil, "744.10"));
        let kv = cfg::parse(content).kv;
        for (k, v) in [("map.lens_cx", "744.10"), ("map.lens_cy", "580.30"), ("map.lens_dfov", "0"), ("map.lens_fov_x", "74.90"), ("ground_speed.fx", "951.20"), ("classical.cy", "580.30"), ("classical.image_w", "1456")] {
            assert_eq!(kv.get(k).map(String::as_str), Some(v), "{k}");
        }
        assert_eq!(kv.get("classical.dist").map(String::as_str), Some("0.070000, -0.090000, 0.000000, 0.000000, 0.030000"));
        assert!(p.notes.iter().any(|n| n.code == "calib.change"));
        // applied again: one station header, not two
        let p2 = plan(&r, &a, &[ft(cfg, content), ft(hil, hil_text)], 0.0).unwrap();
        let Step::EditFile { content: c2, .. } = &p2.steps[0] else { panic!() };
        assert_eq!(c2.matches("Written by BASIR Station").count(), 1);
        assert!(plan(&r, &Action::ApplyCalibration { config: cfg.into(), label: "taki".into(), calibration: c.clone() }, &[ft(cfg, text), ft(hil, hil_text)], 0.0).is_err());
        let bad = Calibration { cx: 5000.0, ..c };
        assert!(plan(&r, &Action::ApplyCalibration { config: cfg.into(), label: "TAKI_2026-10-27_HADI2".into(), calibration: bad }, &[ft(cfg, text), ft(hil, hil_text)], 0.0).is_err());
        assert!(valid_label("2PORT_2026-10-18_HADI1") && !valid_label("TAKI_2026-1-18_HADI1"));
    }

    #[test]
    fn mode_switch_one_way_or_the_other() {
        let r = fixture("probe_vns_full.json");
        assert_eq!(derive::board_mode(&r), "hil");
        let p = plan(&r, &Action::SetMode { mode: "logger".into() }, &[], 0.0).unwrap();
        let Step::Sudo { command, .. } = &p.steps[0] else { panic!() };
        assert!(command.starts_with("systemctl disable basir-hil.service basir-bridge.service; systemctl stop basir-hil.service; { timeout 5 systemctl stop basir-bridge.service || systemctl kill --signal=SIGKILL basir-bridge.service; }; systemctl enable --now camera_logger.service"), "{command}");
        assert!(plan(&r, &Action::SetMode { mode: "hil".into() }, &[], 0.0).is_err(), "already HIL");
        assert!(plan(&r, &Action::SetMode { mode: "fly".into() }, &[], 0.0).is_err());
    }

    /// What the settings form sends: several keys at once, one of them in a section the file lacks.
    #[test]
    fn settings_change_in_one_plan() {
        let r = fixture("probe_vns_full.json");
        let cfg = "/home/vns/Desktop/moj/Basir_HIL_06314e5/config/serial_hil_imx_flight.cfg";
        let text = "# flight\n[hil_serial]\nenabled = true   # MOHAJER\ntx_rate_hz = 10.0\n\n# the matchers\n[matcher.4]\nname = loma_trt\ntype = loma_trt\nenabled = true\n[streamer]\nport = /dev/ttyTHS1\n";
        let changes = vec![
            KeyChange { key: "matcher.4.enabled".into(), value: "false".into() },
            KeyChange { key: "classical.enabled".into(), value: "on".into() },
            KeyChange { key: "classical.mosaic_source".into(), value: "tiles".into() },
            KeyChange { key: "hil_serial.tx_rate_hz".into(), value: "20".into() },
        ];
        // the service runs this config: by default BASIR restarts on it, the form asks for no restart
        // (the board's serial HIL config is left out here: `configs` tests the write into both)
        let a = Action::SetConfigValues { config: cfg.into(), changes: changes.clone(), restart: Some(false), sync: Some(false) };
        let p = plan(&r, &a, &[ft(cfg, text)], 0.0).unwrap();
        assert_eq!(p.steps.len(), 1, "one edit, no restart");
        assert!(p.notes.iter().any(|n| n.code == "config.restart_later"));
        assert_eq!(p.notes.iter().filter(|n| n.code == "config.new_section").count(), 1, "classical.enabled opens [classical]");
        assert_eq!(p.notes.iter().filter(|n| n.code == "config.new_key").count(), 1, "mosaic_source joins it");
        let Step::EditFile { content, diff, .. } = &p.steps[0] else { panic!() };
        assert!(content.starts_with("# flight\n[hil_serial]\nenabled = true   # MOHAJER\ntx_rate_hz = 20\n\n# the matchers\n[matcher.4]\n"), "{content}");
        assert!(content.ends_with("enabled = false\n[streamer]\nport = /dev/ttyTHS1\n\n[classical]\nenabled           = true\nmosaic_source     = tiles\n"), "{content}");
        let kv = cfg::parse(content).kv;
        assert_eq!((kv["classical.enabled"].as_str(), kv["matcher.4.enabled"].as_str()), ("true", "false"));
        assert_eq!(diff.iter().filter(|d| d.op == '+').count(), 6, "{diff:?}");
        // without the flag the restart is part of the plan, as for any edit of the running config
        let p = plan(&r, &Action::SetConfigValues { config: cfg.into(), changes: changes.clone(), restart: None, sync: Some(false) }, &[ft(cfg, text)], 0.0).unwrap();
        assert!(matches!(&p.steps[1], Step::Sudo { command, .. } if command == "systemctl restart basir-hil.service"));
        // a value outside the form's limits is refused, whoever sends it
        let bad = vec![KeyChange { key: "classical.gate_c".into(), value: "12".into() }];
        let e = plan(&r, &Action::SetConfigValues { config: cfg.into(), changes: bad, restart: None, sync: None }, &[ft(cfg, text)], 0.0).unwrap_err();
        assert!(e.to_string().contains("value.out_of_range"), "{e}");
        let bad = vec![KeyChange { key: "map.x y".into(), value: "1".into() }];
        assert!(plan(&r, &Action::SetConfigValues { config: cfg.into(), changes: bad, restart: None, sync: None }, &[ft(cfg, text)], 0.0).is_err());
        assert!(plan(&r, &Action::SetConfigValues { config: cfg.into(), changes: vec![], restart: None, sync: None }, &[ft(cfg, text)], 0.0).is_err());
        // the action as JSON: `restart` only when it is set (older plans keep their exact form)
        let j = serde_json::to_value(Action::SetConfigValues { config: "c".into(), changes: vec![], restart: None, sync: None }).unwrap();
        assert_eq!(j, json!({"kind": "set_config_values", "config": "c", "changes": []}));
        let back: Action = serde_json::from_value(json!({"kind": "set_config_values", "config": "c", "changes": [], "restart": false})).unwrap();
        assert!(matches!(back, Action::SetConfigValues { restart: Some(false), .. }));
    }

    #[test]
    fn b64_matches_python() {
        assert_eq!(b64(b"hello"), "aGVsbG8=");
        assert_eq!(b64(b"hi!"), "aGkh");
        assert_eq!(b64(b""), "");
    }
}
