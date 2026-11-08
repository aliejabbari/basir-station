//! The settings form of a BASIR config: the settings that matter, offered as choices instead of text.
//!
//! `SCHEMA` lists them, grouped, each with the key BASIR's `src/config.cpp` reads, its kind (a switch, a
//! list of values, a number with limits, a file or device on the board), the default BASIR uses when
//! the key is missing, and whether the build's binary must read the key for the setting to mean anything.
//! `evaluate` fills the schema for one config on one board: the values the config has now, the choices
//! the board offers (serial devices, tile trees, DEM files, engines, recordings), and the cross-checks of
//! the settings as they would be after the operator's pending changes. The form sends every changed value
//! at once as one `set_config_values` action; `validate_value` is the same check the plan applies, so a
//! value the form would refuse cannot reach a board through the free-text editor either.
//!
//! Keys, defaults and allowed values follow BASIR 06314e5/4b72589 (`wt_tile_mosaic`) and the Poori
//! branch (7948b22, which adds `[poori]` and exempts Poori from the ground-speed rule).

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde_json::{Value, json};

use crate::actions::KeyChange;
use crate::cfg;
use crate::maps::Inventory;
use crate::model::{Binary, Build, ConfigSummary, ProbeReport};

/// The form's groups, in display order: the autopilot link, the camera (where frames come from, the speed the
/// camera gives), the map and DEM, the matching (matchers, the classical stage, Masih) and what a run records.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    Link,
    Camera,
    Map,
    Matching,
    Recording,
}

pub const GROUPS: &[Group] = &[Group::Link, Group::Camera, Group::Map, Group::Matching, Group::Recording];

/// What the board can offer for a path setting.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PathWhat {
    Tiles,
    Dem,
    Engine,
    Dataset,
    Dir,
    Serial,
}

#[derive(Debug, Clone, Copy)]
enum KeyDef {
    Fixed(&'static str),
    /// The MOHAJER link's port: `hil_serial.port` when it is set (it overrides), else `streamer.port`.
    MohajerPort,
    /// A key of every `[matcher.N]` section.
    Matcher(&'static str),
}

#[derive(Debug, Clone, Copy)]
enum KindDef {
    Bool,
    /// value, label code (the UI translates `settings.options.<code>`)
    Choice(&'static [(&'static str, &'static str)]),
    Int { min: i64, max: i64, step: i64, unit: &'static str },
    Float { min: f64, max: f64, step: f64, unit: &'static str },
    Path(PathWhat),
    /// The autopilot's serial port: always the 40-pin header's UART (`setup::header_uart`), shown and
    /// never chosen.
    HeaderPort,
}

#[derive(Debug, Clone, Copy)]
struct Def {
    /// Also the i18n code of its label and help (`settings.fields.<id>`).
    id: &'static str,
    key: KeyDef,
    group: Group,
    kind: KindDef,
    /// What BASIR uses when the key is missing.
    default: &'static str,
    /// Without the key in the build's binary the setting does nothing: shown disabled.
    requires_key: bool,
    /// Only matters while this switch has this value (`{m}` = this matcher's section).
    when: Option<(&'static str, bool)>,
    /// A value tested on the whole Kashan route; another value needs its own validation.
    validated: Option<&'static str>,
}

const fn d(id: &'static str, key: KeyDef, group: Group, kind: KindDef, default: &'static str) -> Def {
    Def { id, key, group, kind, default, requires_key: false, when: None, validated: None }
}

impl Def {
    const fn needs_key(mut self) -> Self {
        self.requires_key = true;
        self
    }
    const fn when(mut self, key: &'static str, value: bool) -> Self {
        self.when = Some((key, value));
        self
    }
    const fn validated(mut self, v: &'static str) -> Self {
        self.validated = Some(v);
        self
    }
}

const PROTOCOL: &[(&str, &str)] = &[("false", "mohajer"), ("true", "poori")];
const CRC16: &[(&str, &str)] = &[("auto", "crc_auto"), ("ccitt_false", "crc_ccitt_false"), ("xmodem", "crc_xmodem"), ("modbus", "crc_modbus"), ("ibm", "crc_ibm")];
const CLASSICAL_MODE: &[(&str, &str)] = &[("always", "mode_always"), ("fallback", "mode_fallback")];
const MOSAIC_SOURCE: &[(&str, &str)] = &[("tiles", "mosaic_tiles"), ("file", "mosaic_file")];

use Group as G;
use KeyDef::{Fixed, Matcher, MohajerPort};

/// The settings of the form, in display order.
const SCHEMA: &[Def] = &[
    // the link to the autopilot
    d("link.protocol", Fixed("poori.enabled"), G::Link, KindDef::Choice(PROTOCOL), "false").needs_key(),
    d("link.mohajer_port", MohajerPort, G::Link, KindDef::HeaderPort, "/dev/ttyUSB0").when("poori.enabled", false),
    d("link.tx_rate_hz", Fixed("hil_serial.tx_rate_hz"), G::Link, KindDef::Float { min: 0.0, max: 50.0, step: 0.5, unit: "hz" }, "0").needs_key().when("poori.enabled", false),
    d("link.poori_port", Fixed("poori.port"), G::Link, KindDef::HeaderPort, "/dev/ttyTHS1").needs_key().when("poori.enabled", true),
    d("link.rx_crc16", Fixed("poori.rx_crc16"), G::Link, KindDef::Choice(CRC16), "auto").needs_key().when("poori.enabled", true),
    d("link.tx_crc16", Fixed("poori.tx_crc16"), G::Link, KindDef::Choice(CRC16), "auto").needs_key().when("poori.enabled", true),
    // the camera: where the frames come from, the speed it gives
    d("frames.live_camera", Fixed("hil_camera_serial.enabled"), G::Camera, KindDef::Bool, "false"),
    d("frames.data_file", Fixed("data.file"), G::Camera, KindDef::Path(PathWhat::Dataset), "").when("hil_camera_serial.enabled", false),
    d("stages.ground_speed", Fixed("ground_speed.enabled"), G::Camera, KindDef::Bool, "false").needs_key(),
    // the map
    d("map.tiles_root", Fixed("map.tiles_root"), G::Map, KindDef::Path(PathWhat::Tiles), ""),
    d("map.dem_path", Fixed("map.dem_path"), G::Map, KindDef::Path(PathWhat::Dem), ""),
    d("map.min_zoom", Fixed("map.min_zoom"), G::Map, KindDef::Int { min: 10, max: 21, step: 1, unit: "" }, "0"),
    d("map.max_zoom", Fixed("map.max_zoom"), G::Map, KindDef::Int { min: 10, max: 21, step: 1, unit: "" }, "23"),
    d("map.default_zoom", Fixed("map.default_zoom"), G::Map, KindDef::Int { min: 10, max: 21, step: 1, unit: "" }, "20"),
    // matching: one switch per [matcher.N], the LoMa engine of a LoMa matcher, the classical stage, Masih
    d("matcher.enabled", Matcher("enabled"), G::Matching, KindDef::Bool, "true"),
    d("matcher.loma_engine_path", Matcher("loma_engine_path"), G::Matching, KindDef::Path(PathWhat::Engine), "").when("{m}.enabled", true),
    d("classical.enabled", Fixed("classical.enabled"), G::Matching, KindDef::Bool, "false").needs_key(),
    d("classical.mode", Fixed("classical.mode"), G::Matching, KindDef::Choice(CLASSICAL_MODE), "always").needs_key().when("classical.enabled", true),
    d("classical.filter", Fixed("classical.filter"), G::Matching, KindDef::Bool, "false").needs_key().when("classical.enabled", true),
    d("classical.mosaic_source", Fixed("classical.mosaic_source"), G::Matching, KindDef::Choice(MOSAIC_SOURCE), "file").needs_key().when("classical.enabled", true),
    d("classical.filter_threshold", Fixed("classical.filter_threshold"), G::Matching, KindDef::Float { min: 0.93, max: 0.9999, step: 0.0001, unit: "" }, "0.9696")
        .needs_key()
        .when("classical.filter", true)
        .validated("0.9696"),
    d("classical.filter_threshold_low", Fixed("classical.filter_threshold_low"), G::Matching, KindDef::Float { min: 0.95, max: 0.9999, step: 0.0001, unit: "" }, "0.997")
        .needs_key()
        .when("classical.filter", true)
        .validated("0.997"),
    d("classical.filter_low_agl_m", Fixed("classical.filter_low_agl_m"), G::Matching, KindDef::Float { min: 0.0, max: 500.0, step: 10.0, unit: "m" }, "200")
        .needs_key()
        .when("classical.filter", true)
        .validated("200"),
    d("classical.edge_reject_m", Fixed("classical.edge_reject_m"), G::Matching, KindDef::Float { min: 20.0, max: 200.0, step: 5.0, unit: "m" }, "60")
        .needs_key()
        .when("classical.enabled", true)
        .validated("60"),
    d("classical.gate_c", Fixed("classical.gate_c"), G::Matching, KindDef::Float { min: 90.0, max: 250.0, step: 1.0, unit: "" }, "110")
        .needs_key()
        .when("classical.enabled", true)
        .validated("110"),
    d("stages.masih", Fixed("masih.enabled"), G::Matching, KindDef::Bool, "false").needs_key(),
    // what a run records
    d("logging.frame_log", Fixed("hil_camera_serial.frame_log"), G::Recording, KindDef::Bool, "false").needs_key().when("hil_camera_serial.enabled", true),
    d("logging.frame_log_every", Fixed("hil_camera_serial.frame_log_every"), G::Recording, KindDef::Int { min: 1, max: 20, step: 1, unit: "frames" }, "1")
        .needs_key()
        .when("hil_camera_serial.frame_log", true),
    d("logging.frame_log_quality", Fixed("hil_camera_serial.frame_log_quality"), G::Recording, KindDef::Int { min: 50, max: 100, step: 1, unit: "" }, "92")
        .needs_key()
        .when("hil_camera_serial.frame_log", true),
    d("logging.run_archive_root", Fixed("processing.run_archive_root"), G::Recording, KindDef::Path(PathWhat::Dir), ""),
];

/// BASIR reads `[matcher.1]` … `[matcher.8]` and stops at the first one without a `name`.
const MAX_MATCHERS: u32 = 8;

// ─────────────────────────────── the view ───────────────────────────────

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Info,
    Warn,
    Crit,
}

/// A finding about the settings; `keys` are the settings it concerns (the form shows it beside them).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Check {
    pub code: &'static str,
    pub level: Level,
    pub keys: Vec<String>,
    pub params: BTreeMap<String, Value>,
}

fn check(code: &'static str, level: Level, keys: &[&str], params: Value) -> Check {
    let params = match params {
        Value::Object(m) => m.into_iter().collect(),
        _ => BTreeMap::new(),
    };
    Check { code, level, keys: keys.iter().map(|k| k.to_string()).collect(), params }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Opt {
    pub value: String,
    /// A code the UI translates (choices), or none (a path or device, shown as it is).
    pub label: Option<&'static str>,
    /// Known to exist on the board (`None`: not known).
    pub exists: Option<bool>,
    /// Some detail to show beside it: the zooms of a tile tree, a device's controller, a size.
    pub detail: Option<String>,
    /// Keys that go with this choice (a recording's `data.images_dir`).
    pub with: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Kind {
    Bool,
    Choice { options: Vec<Opt> },
    Int { min: i64, max: i64, step: i64, unit: &'static str },
    Float { min: f64, max: f64, step: f64, unit: &'static str },
    /// Pick one of `options` or type another (an absolute path, a device under `/dev`).
    Path { what: PathWhat, options: Vec<Opt> },
    /// Not a choice: the 40-pin header's UART of this board (`port`), or `None` with the reason the
    /// station cannot know it (`setup::HeaderUart::reason`).
    HeaderPort { port: Option<String>, controller: Option<String>, reason: &'static str },
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct When {
    pub key: String,
    pub value: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Setting {
    pub id: &'static str,
    pub key: String,
    pub group: Group,
    /// For a matcher: `n`, `name`, `type`.
    pub params: BTreeMap<String, String>,
    pub kind: Kind,
    /// What BASIR reads now: the file's value, or its default when the key is missing (a switch as
    /// `true`/`false`).
    pub value: String,
    pub in_file: bool,
    pub default: String,
    /// Why it cannot be changed here (`binary_lacks_key`, `matcher_not_read`).
    pub disabled: Option<&'static str>,
    pub when: Option<When>,
    pub validated: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct GroupView {
    pub id: Group,
    pub settings: Vec<Setting>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Settings {
    pub config: String,
    pub build: Option<String>,
    /// The build's binary was scanned: which keys it reads is known.
    pub binary_scanned: bool,
    /// The service runs this config (a change needs a restart to take effect).
    pub active: bool,
    pub groups: Vec<GroupView>,
    /// The cross-checks of the settings as they would be with the pending changes.
    pub checks: Vec<Check>,
    /// Pending changes the plan would refuse (one per key).
    pub errors: Vec<Check>,
    /// The pending changes that really change something, normalised (trimmed, switches as true/false).
    pub changes: Vec<KeyChange>,
    /// The autopilot's UART on this board (the 40-pin header's), as the station resolved it.
    pub header_uart: crate::setup::HeaderUart,
    /// What a write of this config also changes so its link keys name that UART at the protocol's
    /// speed (`link_fix`), with the pending changes applied. Empty when the config is right already.
    pub link_fix: Vec<KeyChange>,
    /// This config's role on the board (`configs`): the flight config or the serial-HIL config.
    pub role: Option<crate::configs::Role>,
    /// The serial-HIL config a write of this (flight) config also goes into, all but `data_source_keys`.
    pub mirror_to: Option<String>,
    /// The keys in which the serial-HIL config differs from the flight config (never written into both).
    pub data_source_keys: Vec<&'static str>,
    /// The camera calibration this config carries, shown in the camera group (written from the camera page).
    pub calibration: Calib,
}

/// A config's camera calibration as the form shows it: its label and date, the principal point, the focal lengths.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Calib {
    pub label: Option<String>,
    pub date: Option<String>,
    pub cx: Option<f64>,
    pub cy: Option<f64>,
    pub fx: Option<f64>,
    pub fy: Option<f64>,
    pub fov_x: Option<f64>,
    pub fov_y: Option<f64>,
}

fn calib_of(c: &ConfigSummary, kv: &BTreeMap<String, String>) -> Calib {
    let n = |k: &str| kv.get(k).and_then(|v| v.trim().parse::<f64>().ok());
    let date = c
        .text
        .as_deref()
        .and_then(|t| t.lines().take(40).find_map(|l| l.find("(calibrated ").map(|p| l[p + 12..].chars().take(10).collect::<String>())))
        .filter(|d| d.len() == 10)
        .or_else(|| c.label.as_deref().and_then(|l| l.split('_').nth(1)).map(String::from));
    Calib {
        label: c.label.clone(),
        date,
        cx: n("map.lens_cx"),
        cy: n("map.lens_cy"),
        fx: n("ground_speed.fx").or_else(|| n("classical.fx")),
        fy: n("ground_speed.fy").or_else(|| n("classical.fy")),
        fov_x: n("map.lens_fov_x"),
        fov_y: n("map.lens_fov_y"),
    }
}

/// MOHAJER's line speed; Poori is defined at 115200 (BASIR forces it).
pub const MOHAJER_BAUD: &str = "921600";
pub const POORI_BAUD: &str = "115200";

/// The changes that make `kv` talk to the autopilot on the board's 40-pin header UART: `streamer.port`
/// (and `hil_serial.port`, which overrides it when set) for MOHAJER, `poori.port` for Poori, both set
/// to that UART whatever the protocol, and a speed key that the config sets to something else back to
/// the protocol's speed. Nothing when the UART is not known (the station never guesses one).
pub fn link_fix(r: &ProbeReport, kv: &BTreeMap<String, String>, bin: Option<&Binary>) -> Vec<KeyChange> {
    let Some(port) = crate::setup::header_uart(r).port else { return vec![] };
    let reads = |k: &str| binary_reads(bin, k);
    let poori_on = reads("poori.enabled") != Some(false) && read_bool(kv, "poori.enabled", false);
    let get = |k: &str| kv.get(k).map(|v| v.trim().to_string());
    let mut out = Vec::new();
    let mut want = |k: &str, v: &str| {
        if get(k).as_deref() != Some(v) {
            out.push(KeyChange { key: k.to_string(), value: v.to_string() });
        }
    };
    want("streamer.port", &port);
    if get("hil_serial.port").is_some_and(|v| !v.is_empty()) {
        want("hil_serial.port", &port);
    }
    if poori_on || kv.contains_key("poori.port") {
        want("poori.port", &port);
    }
    if poori_on {
        if kv.contains_key("poori.baud_rate") {
            want("poori.baud_rate", POORI_BAUD);
        }
    } else {
        for k in ["streamer.baud_rate", "hil_serial.baud_rate"] {
            if kv.contains_key(k) {
                want(k, MOHAJER_BAUD);
            }
        }
    }
    out
}

// ─────────────────────────────── validation ───────────────────────────────

fn matcher_section(key: &str) -> Option<(u32, &str)> {
    let rest = key.strip_prefix("matcher.")?;
    let (n, leaf) = rest.split_once('.')?;
    let n: u32 = n.parse().ok().filter(|n| *n >= 1)?;
    Some((n, leaf))
}

fn def_for_key(key: &str) -> Option<&'static Def> {
    if let Some((_, leaf)) = matcher_section(key) {
        return SCHEMA.iter().find(|d| matches!(d.key, Matcher(l) if l == leaf));
    }
    if key == "streamer.port" || key == "hil_serial.port" {
        return SCHEMA.iter().find(|d| matches!(d.key, MohajerPort));
    }
    SCHEMA.iter().find(|d| matches!(d.key, Fixed(k) if k == key))
}

fn bool_word(v: &str) -> Option<bool> {
    match v.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// A switch as BASIR's `get_bool` reads it: a word it does not know is the default.
fn read_bool(kv: &BTreeMap<String, String>, key: &str, default: bool) -> bool {
    kv.get(key).and_then(|v| bool_word(v)).unwrap_or(default)
}

fn fmt_num(v: f64) -> String {
    let s = format!("{v}");
    if s.contains('e') { format!("{v:.6}") } else { s }
}

/// Is `value` acceptable for `key`? Keys the form does not know are left to the plan's own checks.
/// The value comes back normalised: trimmed, a switch as `true`/`false`.
pub fn validate_value(key: &str, value: &str) -> Result<String, Check> {
    let v = value.trim();
    let Some(def) = def_for_key(key) else { return Ok(v.to_string()) };
    let bad = |code: &'static str, params: Value| Err(check(code, Level::Crit, &[key], params));
    match def.kind {
        KindDef::Bool => match bool_word(v) {
            Some(b) => Ok(b.to_string()),
            None => bad("value.not_bool", json!({"value": v})),
        },
        KindDef::Choice(opts) => {
            if opts.iter().any(|(o, _)| *o == v) {
                Ok(v.to_string())
            } else if let (Some(b), true) = (bool_word(v), opts.iter().all(|(o, _)| bool_word(o).is_some())) {
                Ok(b.to_string())
            } else {
                bad("value.not_a_choice", json!({"value": v, "choices": opts.iter().map(|(o, _)| *o).collect::<Vec<_>>()}))
            }
        }
        KindDef::Int { min, max, .. } => match v.parse::<i64>() {
            Ok(n) if (min..=max).contains(&n) => Ok(n.to_string()),
            Ok(_) => bad("value.out_of_range", json!({"value": v, "min": min, "max": max})),
            Err(_) => bad("value.not_int", json!({"value": v})),
        },
        KindDef::Float { min, max, .. } => match v.parse::<f64>() {
            Ok(x) if x.is_finite() && x >= min - 1e-12 && x <= max + 1e-12 => Ok(v.to_string()),
            Ok(_) => bad("value.out_of_range", json!({"value": v, "min": fmt_num(min), "max": fmt_num(max)})),
            Err(_) => bad("value.not_number", json!({"value": v})),
        },
        KindDef::Path(what) => {
            if v.is_empty() {
                // BASIR reads an empty path as "none"; the frames setting and the run archive allow it
                return if matches!(what, PathWhat::Dataset | PathWhat::Dir | PathWhat::Engine) { Ok(String::new()) } else { bad("value.empty", json!({})) };
            }
            let safe = v.starts_with('/') && !v.contains("..") && !v.chars().any(|c| c.is_control() || c == '#' || c == ';' || c == '"' || c == '\'');
            if !safe {
                return bad("value.not_absolute", json!({"value": v}));
            }
            if what == PathWhat::Serial && !v.starts_with("/dev/") {
                return bad("value.not_device", json!({"value": v}));
            }
            Ok(v.to_string())
        }
        KindDef::HeaderPort => {
            let safe = v.starts_with("/dev/") && !v.contains("..") && !v.chars().any(|c| c.is_control() || c.is_whitespace() || "#;\"'".contains(c));
            if safe { Ok(v.to_string()) } else { bad("value.not_device", json!({"value": v})) }
        }
    }
}

// ─────────────────────────────── the board's facts ───────────────────────────────

/// The keys a binary reads, as `cfg::compatibility` decides it.
pub(crate) fn binary_reads(bin: Option<&Binary>, key: &str) -> Option<bool> {
    let bin = bin?;
    if let Some((_, leaf)) = matcher_section(key) {
        return Some(["name", "type", "enabled"].contains(&leaf) || bin.matcher_keys.iter().any(|k| k == leaf));
    }
    Some(
        bin.cfg_keys.iter().any(|k| k == key)
            || bin.cfg_keys.iter().filter(|k| k.ends_with('_')).any(|p| key.strip_prefix(p.as_str()).map(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit())).unwrap_or(false)),
    )
}

fn owner<'a>(r: &'a ProbeReport, path: &str) -> Option<&'a Build> {
    r.builds().iter().find(|b| b.alias_of.is_none() && b.configs.iter().any(|c| c.path == path))
}

fn push_opt(v: &mut Vec<Opt>, value: &str, exists: Option<bool>, detail: Option<String>) -> usize {
    if let Some(i) = v.iter().position(|o| o.value == value) {
        if v[i].exists.is_none() {
            v[i].exists = exists;
        }
        if v[i].detail.is_none() {
            v[i].detail = detail;
        }
        return i;
    }
    v.push(Opt { value: value.to_string(), label: None, exists, detail, with: BTreeMap::new() });
    v.len() - 1
}

fn zooms_of_root<'a>(r: &'a ProbeReport, inv: Option<&'a Inventory>, root: &str) -> Option<BTreeSet<u32>> {
    if let Some(i) = inv.filter(|i| i.index.root == root && i.index.ok) {
        return Some(i.index.zooms.iter().filter(|(_, z)| z.n > 0).map(|(z, _)| *z).collect());
    }
    let t = r.data.as_ref()?.tiles.iter().find(|t| t.root == root && t.exists)?;
    Some(t.zooms.iter().filter(|(_, z)| z.columns > 0).filter_map(|(z, _)| z.parse().ok()).collect())
}

fn zlist(z: &BTreeSet<u32>) -> String {
    z.iter().map(|z| z.to_string()).collect::<Vec<_>>().join(",")
}

/// The board's offer for a path setting, with the config's current value among it.
fn options(r: &ProbeReport, inv: Option<&Inventory>, what: PathWhat, key: &str) -> Vec<Opt> {
    let mut v = Vec::new();
    let data = r.data.as_ref();
    match what {
        PathWhat::Serial => {
            if let Some(dv) = &r.devices {
                for s in &dv.serial {
                    push_opt(&mut v, &s.path, Some(true), s.controller.clone());
                }
                for l in &dv.serial_by_id {
                    let detail = l.target.clone();
                    push_opt(&mut v, &l.link, Some(true), detail);
                }
            }
        }
        PathWhat::Tiles => {
            for t in data.map(|d| d.tiles.as_slice()).unwrap_or_default() {
                let z = zooms_of_root(r, inv, &t.root).filter(|z| !z.is_empty()).map(|z| format!("z{}", zlist(&z)));
                push_opt(&mut v, &t.root, Some(t.exists), z);
            }
            if let Some(i) = inv.filter(|i| i.index.ok && !i.index.root.is_empty()) {
                let z = zooms_of_root(r, inv, &i.index.root).map(|z| format!("z{}", zlist(&z)));
                push_opt(&mut v, &i.index.root, Some(true), z);
            }
        }
        PathWhat::Dem => {
            for dm in data.map(|d| d.dem.as_slice()).unwrap_or_default() {
                push_opt(&mut v, &dm.path, Some(dm.exists), None);
            }
            for dm in inv.map(|i| i.dem.as_slice()).unwrap_or_default() {
                let detail = dm.bbox.map(|b| format!("{:.2}–{:.2}°E {:.2}–{:.2}°N", b[0], b[2], b[1], b[3]));
                push_opt(&mut v, &dm.path, Some(dm.ok), detail);
            }
        }
        PathWhat::Engine => {
            for m in data.map(|d| d.moj.as_slice()).unwrap_or_default() {
                for e in &m.engines {
                    push_opt(&mut v, &e.path, Some(true), e.size.map(|s| format!("{:.1} MB", s as f64 / 1e6)));
                }
            }
            for m in data.map(|d| d.models.as_slice()).unwrap_or_default().iter().filter(|m| m.key.ends_with(".loma_engine_path")) {
                push_opt(&mut v, &m.path, Some(m.exists), None);
            }
        }
        PathWhat::Dataset => {
            for ds in data.map(|d| d.datasets.as_slice()).unwrap_or_default() {
                let i = push_opt(&mut v, &ds.file, Some(ds.exists), ds.images.map(|n| format!("{n} img")));
                if let Some(dir) = &ds.images_dir {
                    v[i].with.insert("data.images_dir".into(), dir.clone());
                }
            }
        }
        PathWhat::Dir => {
            for root in r.runs.iter().flatten().filter(|x| x.kind == "basir") {
                push_opt(&mut v, &root.root, Some(root.exists), None);
            }
        }
    }
    let _ = key;
    v
}

// ─────────────────────────────── evaluation ───────────────────────────────

struct Ctx<'a> {
    r: &'a ProbeReport,
    header: crate::setup::HeaderUart,
    c: &'a ConfigSummary,
    inv: Option<&'a Inventory>,
    bin: Option<&'a Binary>,
    /// The config's keys as they are.
    now: BTreeMap<String, String>,
    /// … and as they would be with the pending changes.
    next: BTreeMap<String, String>,
}

impl Ctx<'_> {
    fn reads(&self, key: &str) -> Option<bool> {
        binary_reads(self.bin, key)
    }
    fn on(&self, key: &str, default: bool) -> bool {
        read_bool(&self.next, key, default)
    }
    fn get(&self, key: &str) -> Option<&str> {
        self.next.get(key).map(|s| s.trim())
    }
    /// Poori is on only when the build knows it (a build without `[poori]` never reads the switch).
    fn poori(&self) -> bool {
        self.reads("poori.enabled") != Some(false) && self.on("poori.enabled", false)
    }
    fn mohajer_port_key(&self, kv: &BTreeMap<String, String>) -> &'static str {
        if kv.get("hil_serial.port").map(|v| !v.trim().is_empty()).unwrap_or(false) { "hil_serial.port" } else { "streamer.port" }
    }
    /// What the board says about a path: from the config's own path list, else from the offer.
    fn path_exists(&self, key: &str, value: &str, opts: &[Opt]) -> Option<bool> {
        if let Some(o) = opts.iter().find(|o| o.value == value).and_then(|o| o.exists) {
            return Some(o);
        }
        self.c.paths.iter().flatten().find(|p| p.key == key && p.value == value).map(|p| p.exists)
    }
}

/// The matchers of a config: `(n, name, type, read by BASIR)`, in order.
fn matchers(kv: &BTreeMap<String, String>) -> Vec<(u32, String, String, bool)> {
    let ns: BTreeSet<u32> = kv.keys().filter_map(|k| matcher_section(k)).map(|(n, _)| n).collect();
    let mut chain = true;
    let mut out = Vec::new();
    for n in 1..=ns.iter().max().copied().unwrap_or(0) {
        let name = kv.get(&format!("matcher.{n}.name")).cloned();
        if name.is_none() || n > MAX_MATCHERS {
            chain = false;
        }
        if ns.contains(&n) {
            let ty = kv.get(&format!("matcher.{n}.type")).cloned().unwrap_or_else(|| "sift_opencv".into());
            out.push((n, name.unwrap_or_default(), ty, chain));
        }
    }
    out
}

fn kind_of(cx: &Ctx, def: &Def, key: &str) -> Kind {
    match def.kind {
        KindDef::Bool => Kind::Bool,
        KindDef::Choice(o) => Kind::Choice { options: o.iter().map(|(v, l)| Opt { value: v.to_string(), label: Some(*l), exists: None, detail: None, with: BTreeMap::new() }).collect() },
        KindDef::Int { min, max, step, unit } => Kind::Int { min, max, step, unit },
        KindDef::Float { min, max, step, unit } => Kind::Float { min, max, step, unit },
        KindDef::Path(what) => Kind::Path { what, options: options(cx.r, cx.inv, what, key) },
        KindDef::HeaderPort => Kind::HeaderPort { port: cx.header.port.clone(), controller: cx.header.controller.clone(), reason: cx.header.reason },
    }
}

fn effective(def: &Def, kv: &BTreeMap<String, String>, key: &str) -> String {
    let raw = kv.get(key).map(|s| s.trim().to_string());
    match def.kind {
        KindDef::Bool => read_bool(kv, key, def.default == "true").to_string(),
        KindDef::Choice(o) if o.iter().all(|(v, _)| bool_word(v).is_some()) => read_bool(kv, key, def.default == "true").to_string(),
        _ => raw.filter(|s| !s.is_empty() || matches!(def.kind, KindDef::Path(_))).unwrap_or_else(|| def.default.to_string()),
    }
}

fn setting(cx: &Ctx, def: &'static Def, key: String, params: BTreeMap<String, String>, section: Option<&str>) -> Setting {
    let mut kind = kind_of(cx, def, &key);
    let value = effective(def, &cx.now, &key);
    // the current value is always among the choices, marked as missing when the board says so
    if let Kind::Path { options, .. } = &mut kind {
        if !value.is_empty() {
            let exists = cx.c.paths.iter().flatten().find(|p| p.key == key).map(|p| p.exists);
            push_opt(options, &value, exists, None);
        }
    }
    let disabled = if def.requires_key && cx.reads(&key) == Some(false) { Some("binary_lacks_key") } else { None };
    let when = def.when.map(|(k, v)| When { key: section.map(|s| k.replace("{m}", s)).unwrap_or_else(|| k.to_string()), value: v });
    Setting {
        id: def.id,
        in_file: cx.now.contains_key(&key),
        key,
        group: def.group,
        params,
        kind,
        value,
        default: def.default.to_string(),
        disabled,
        when,
        validated: def.validated,
    }
}

/// Fill the form for config `c` (read with its text) on the board `r`. `inv` is the board's scanned map
/// (the map page's inventory), when there is one; `changes` are the operator's pending values.
pub fn evaluate(r: &ProbeReport, c: &ConfigSummary, inv: Option<&Inventory>, changes: &[KeyChange]) -> Settings {
    let now = c.kv.clone().unwrap_or_else(|| cfg::parse(c.text.as_deref().unwrap_or("")).kv);
    let build = owner(r, &c.path);
    let bin = build.and_then(|b| b.main_binary()).filter(|b| b.scanned());
    let mut next = now.clone();
    let mut errors = Vec::new();
    let mut norm: Vec<KeyChange> = Vec::new();
    for ch in changes {
        match validate_value(&ch.key, &ch.value) {
            Ok(v) => {
                // a form setting changes when BASIR would read something else; any other key when its text changes
                let differs = match def_for_key(&ch.key) {
                    Some(d) => effective(d, &now, &ch.key) != v,
                    None => now.get(&ch.key).map(|o| o.trim()) != Some(v.as_str()),
                };
                if differs {
                    next.insert(ch.key.clone(), v.clone());
                    norm.retain(|x| x.key != ch.key);
                    norm.push(KeyChange { key: ch.key.clone(), value: v });
                }
            }
            Err(e) => errors.push(e),
        }
    }
    let cx = Ctx { r, header: crate::setup::header_uart(r), c, inv, bin, now, next };

    let mut settings: Vec<Setting> = Vec::new();
    for def in SCHEMA {
        match def.key {
            Fixed(k) => settings.push(setting(&cx, def, k.to_string(), BTreeMap::new(), None)),
            MohajerPort => {
                let k = cx.mohajer_port_key(&cx.now);
                settings.push(setting(&cx, def, k.to_string(), BTreeMap::new(), None));
            }
            Matcher(leaf) => {
                for (n, name, ty, read) in matchers(&cx.now) {
                    if leaf != "enabled" && !(ty.starts_with("loma") || cx.now.contains_key(&format!("matcher.{n}.{leaf}"))) {
                        continue;
                    }
                    let section = format!("matcher.{n}");
                    let params = BTreeMap::from([("n".to_string(), n.to_string()), ("name".to_string(), name), ("type".to_string(), ty)]);
                    let mut s = setting(&cx, def, format!("{section}.{leaf}"), params, Some(&section));
                    if !read {
                        s.disabled = Some("matcher_not_read");
                    }
                    settings.push(s);
                }
            }
        }
    }
    // a matcher's engine goes right after its switch
    let mut ordered: Vec<Setting> = Vec::new();
    for s in settings.iter().filter(|s| s.id != "matcher.loma_engine_path") {
        ordered.push(s.clone());
        if s.id == "matcher.enabled" {
            let sec = s.key.trim_end_matches(".enabled");
            ordered.extend(settings.iter().filter(|e| e.id == "matcher.loma_engine_path" && e.key.starts_with(&format!("{sec}."))).cloned());
        }
    }
    let checks = cross_checks(&cx, &ordered);
    let groups = GROUPS
        .iter()
        .map(|g| GroupView { id: *g, settings: ordered.iter().filter(|s| s.group == *g).cloned().collect() })
        .filter(|g| !g.settings.is_empty())
        .collect();
    let active = crate::derive::active_build(r).and_then(|a| a.config_real).as_deref() == Some(c.path.as_str());
    let fix = link_fix(r, &cx.next, bin);
    let roles = crate::configs::board_roles(r);
    let role = roles.as_ref().and_then(|x| {
        if x.flight.as_ref().is_some_and(|f| f.path == c.path) {
            Some(crate::configs::Role::Flight)
        } else if x.hil.as_ref().is_some_and(|h| h.path == c.path) {
            Some(crate::configs::Role::SerialHil)
        } else {
            None
        }
    });
    let mirror_to = crate::configs::mirror_target(r, &c.path).map(|h| h.name);
    let calibration = calib_of(c, &cx.now);
    Settings {
        config: c.path.clone(),
        build: build.map(|b| b.name.clone()),
        binary_scanned: bin.is_some(),
        active,
        groups,
        checks,
        errors,
        changes: norm,
        header_uart: cx.header.clone(),
        link_fix: fix,
        role,
        mirror_to,
        data_source_keys: crate::configs::DATA_SOURCE_KEYS.to_vec(),
        calibration,
    }
}

fn num(cx: &Ctx, key: &str, default: f64) -> f64 {
    cx.get(key).and_then(|v| v.parse::<f64>().ok()).unwrap_or(default)
}

/// West, south, east, north of the part of `a` inside `b`, as a fraction of `a`'s area.
fn covered(a: [f64; 4], b: [f64; 4]) -> f64 {
    let w = (a[2].min(b[2]) - a[0].max(b[0])).max(0.0);
    let h = (a[3].min(b[3]) - a[1].max(b[1])).max(0.0);
    let area = (a[2] - a[0]) * (a[3] - a[1]);
    if area <= 0.0 { 1.0 } else { (w * h / area).clamp(0.0, 1.0) }
}

fn dem_box(cx: &Ctx, dem: &str) -> Option<[f64; 4]> {
    if let Some(b) = cx.inv.and_then(|i| i.dem.iter().find(|d| d.path == dem)).and_then(|d| d.bbox) {
        return Some(b);
    }
    // a coverage check carries the DEM's box as south, north, west, east
    let b = cx.r.coverage.iter().flatten().find(|c| c.dem_path == dem).and_then(|c| c.dem_box.clone())?;
    (b.len() == 4).then(|| [b[2], b[0], b[3], b[1]])
}

fn cross_checks(cx: &Ctx, settings: &[Setting]) -> Vec<Check> {
    let mut out = Vec::new();
    let poori = cx.poori();
    let serial_hil = cx.on("hil_serial.enabled", false);
    let gs = cx.on("ground_speed.enabled", false);
    let camera = cx.on("hil_camera_serial.enabled", false);
    let classical = cx.on("classical.enabled", false) && cx.reads("classical.enabled") != Some(false);

    // the link: BASIR refuses a MOHAJER serial HIL without the camera's ground speed
    if serial_hil && !poori {
        if !gs {
            out.push(check("gs_required", Level::Crit, &["ground_speed.enabled", "poori.enabled"], json!({})));
        } else if !(num(cx, "ground_speed.fx", 0.0) > 0.0 && num(cx, "ground_speed.fy", 0.0) > 0.0) {
            out.push(check("gs_no_focal", Level::Crit, &["ground_speed.enabled"], json!({})));
        }
        if num(cx, "hil_serial.tx_rate_hz", 0.0) <= 0.0 && cx.reads("hil_serial.tx_rate_hz") != Some(false) {
            out.push(check("tx_rate_zero", Level::Warn, &["hil_serial.tx_rate_hz"], json!({})));
        }
    }
    if poori && !gs {
        out.push(check("gs_poori_exempt", Level::Info, &["ground_speed.enabled", "poori.enabled"], json!({})));
    }
    if cx.on("poori.enabled", false) && cx.reads("poori.enabled") == Some(false) {
        out.push(check("poori_unsupported", Level::Warn, &["poori.enabled"], json!({})));
    }
    if poori && cx.get("poori.rx_crc16").unwrap_or("auto") == "auto" {
        out.push(check("crc_auto", Level::Info, &["poori.rx_crc16"], json!({})));
    }
    // the port: always the 40-pin header's UART; a config that names another one is put right on write
    let port_key = if poori { "poori.port".to_string() } else { cx.mohajer_port_key(&cx.next).to_string() };
    let port = cx.get(&port_key).map(|s| s.to_string()).unwrap_or_else(|| if poori { "/dev/ttyTHS1".into() } else { "/dev/ttyUSB0".into() });
    let link_used = serial_hil || camera || poori;
    match &cx.header.port {
        Some(uart) if &port != uart => out.push(check("port_not_header", if link_used { Level::Warn } else { Level::Info }, &[&port_key], json!({"port": port, "uart": uart}))),
        Some(_) => {}
        None => {
            out.push(check("header_uart_unknown", Level::Warn, &[&port_key], json!({"port": port, "reason": cx.header.reason, "controller": cx.header.controller})));
            if let Some(dv) = &cx.r.devices {
                let known = dv.serial.iter().any(|s| s.path == port) || dv.serial_by_id.iter().any(|l| l.link == port);
                if !known && link_used {
                    out.push(check("port_missing", Level::Crit, &[&port_key], json!({"port": port})));
                }
            }
        }
    }
    // the speed: MOHAJER runs at 921600, Poori at 115200 (BASIR forces Poori's and says so in its log)
    if poori {
        if cx.get("poori.baud_rate").is_some_and(|b| b != POORI_BAUD) {
            out.push(check("baud_not_protocol", Level::Info, &["poori.port"], json!({"key": "poori.baud_rate", "baud": cx.get("poori.baud_rate"), "want": POORI_BAUD})));
        }
    } else {
        for k in ["streamer.baud_rate", "hil_serial.baud_rate"] {
            if let Some(b) = cx.get(k).filter(|b| *b != MOHAJER_BAUD) {
                out.push(check("baud_not_protocol", Level::Warn, &[&port_key], json!({"key": k, "baud": b, "want": MOHAJER_BAUD})));
            }
        }
    }

    // the frames
    let data_file = cx.get("data.file").unwrap_or("").to_string();
    if camera {
        if !data_file.is_empty() {
            out.push(check("camera_ignores_dataset", Level::Info, &["data.file", "hil_camera_serial.enabled"], json!({})));
        }
        if cx.r.devices.as_ref().map(|d| d.video.iter().all(|v| !v.exists)).unwrap_or(false) {
            out.push(check("no_camera_device", Level::Warn, &["hil_camera_serial.enabled"], json!({})));
        }
        if !cx.on("hil_camera_serial.frame_log", false) && cx.reads("hil_camera_serial.frame_log") != Some(false) {
            out.push(check("frame_log_off", Level::Warn, &["hil_camera_serial.frame_log"], json!({})));
        }
    } else if data_file.is_empty() {
        out.push(check("dataset_none", Level::Crit, &["data.file", "hil_camera_serial.enabled"], json!({})));
    }

    // the matchers
    let ms = matchers(&cx.next);
    for (n, name, _, read) in &ms {
        if !read {
            out.push(check("matcher_not_read", Level::Warn, &[&format!("matcher.{n}.enabled")], json!({"n": n, "name": name})));
        }
    }
    let enabled: Vec<&(u32, String, String, bool)> = ms.iter().filter(|(n, _, _, read)| *read && read_bool(&cx.next, &format!("matcher.{n}.enabled"), true)).collect();
    if enabled.is_empty() && !classical {
        let keys: Vec<String> = ms.iter().map(|(n, ..)| format!("matcher.{n}.enabled")).chain(["classical.enabled".to_string()]).collect();
        out.push(Check { code: "nothing_matches", level: Level::Crit, keys, params: BTreeMap::new() });
    }
    if enabled.len() > 1 {
        let keys: Vec<String> = enabled.iter().map(|(n, ..)| format!("matcher.{n}.enabled")).collect();
        let names: Vec<&str> = enabled.iter().map(|(_, name, ..)| name.as_str()).collect();
        out.push(Check { code: "several_matchers", level: Level::Info, keys, params: [("names".to_string(), json!(names))].into() });
    }

    // the classical stage
    if classical {
        let source = cx.get("classical.mosaic_source").filter(|s| !s.is_empty()).unwrap_or("file").to_string();
        if source == "file" {
            let mp = cx.get("classical.mosaic_path").unwrap_or("");
            let exists = cx.c.paths.iter().flatten().find(|p| p.key == "classical.mosaic_path" && p.value == mp).map(|p| p.exists);
            if mp.is_empty() || exists == Some(false) {
                out.push(check("mosaic_missing", Level::Crit, &["classical.mosaic_source"], json!({"path": mp})));
            }
        } else if let Some(root) = cx.get("map.tiles_root") {
            if let Some(z) = zooms_of_root(cx.r, cx.inv, root) {
                if !z.contains(&18) {
                    out.push(check("mosaic_no_z18", Level::Crit, &["classical.mosaic_source", "map.tiles_root"], json!({"zooms": zlist(&z)})));
                }
            }
        }
        if cx.on("classical.filter", false) {
            let hi = num(cx, "classical.filter_threshold", 0.9696);
            let lo = num(cx, "classical.filter_threshold_low", 0.997);
            if lo < hi {
                out.push(check("filter_low_looser", Level::Warn, &["classical.filter_threshold_low", "classical.filter_threshold"], json!({})));
            }
        }
    }
    // validated values
    for s in settings {
        let Some(v) = s.validated else { continue };
        let Some(next) = cx.get(&s.key) else { continue };
        let relevant = s.when.as_ref().map(|w| read_bool(&cx.next, &w.key, false) == w.value).unwrap_or(true) && classical;
        if relevant && next.parse::<f64>().ok() != v.parse::<f64>().ok() {
            out.push(check("not_validated", Level::Warn, &[&s.key], json!({"value": next, "validated": v})));
        }
    }

    // paths on the board
    for s in settings.iter().filter(|s| s.disabled.is_none()) {
        let Kind::Path { what, options } = &s.kind else { continue };
        if *what == PathWhat::Serial {
            continue;
        }
        let relevant = s.when.as_ref().map(|w| read_bool(&cx.next, &w.key, false) == w.value).unwrap_or(true);
        let Some(v) = cx.get(&s.key).filter(|v| !v.is_empty()) else { continue };
        if relevant && cx.path_exists(&s.key, v, options) == Some(false) {
            out.push(check("path_missing", if *what == PathWhat::Dir { Level::Warn } else { Level::Crit }, &[&s.key], json!({"path": v})));
        }
    }

    // the map
    let root = cx.get("map.tiles_root").unwrap_or("").to_string();
    let zoom = |k: &str, d: i64| cx.get(k).and_then(|v| v.parse::<i64>().ok()).unwrap_or(d);
    let (zmin, zmax, zdef) = (zoom("map.min_zoom", 0), zoom("map.max_zoom", 23), zoom("map.default_zoom", 20));
    if zmin > zmax {
        out.push(check("zoom_order", Level::Crit, &["map.min_zoom", "map.max_zoom"], json!({"min": zmin, "max": zmax})));
    } else if zdef < zmin || zdef > zmax {
        out.push(check("zoom_default_outside", Level::Warn, &["map.default_zoom"], json!({"zoom": zdef, "min": zmin, "max": zmax})));
    }
    let not18: Vec<&str> = [("map.min_zoom", zmin), ("map.max_zoom", zmax), ("map.default_zoom", zdef)].into_iter().filter(|(_, z)| *z != 18).map(|(k, _)| k).collect();
    if !not18.is_empty() {
        out.push(check("zoom_not_18", Level::Warn, &not18, json!({})));
    }
    if let Some(have) = zooms_of_root(cx.r, cx.inv, &root) {
        let missing: BTreeSet<u32> = (zmin.max(0)..=zmax.min(23)).map(|z| z as u32).filter(|z| !have.contains(z)).collect();
        if !missing.is_empty() && zmin <= zmax {
            out.push(check("zoom_no_tiles", Level::Warn, &["map.min_zoom", "map.max_zoom", "map.tiles_root"], json!({"zooms": zlist(&missing), "have": zlist(&have)})));
        }
    }
    if let Some(i) = cx.inv.filter(|i| i.index.root == root) {
        let z = |k: &str| match i.index.meta.as_ref().and_then(|m| m.get(k)) {
            Some(Value::Number(n)) => n.as_i64(),
            Some(Value::String(s)) => s.trim().parse().ok(),
            _ => None,
        };
        if let (Some(mn), Some(mx)) = (z("minzoom"), z("maxzoom")) {
            if zmin < mn || zmax > mx {
                out.push(check("zoom_outside_meta", Level::Warn, &["map.min_zoom", "map.max_zoom"], json!({"meta_min": mn, "meta_max": mx})));
            }
        }
        let dem = cx.get("map.dem_path").unwrap_or("");
        if let (Some(tiles), Some(dbox)) = (crate::maps::extent(&i.index), dem_box(cx, dem)) {
            let pct = covered(tiles, dbox) * 100.0;
            if pct < 99.0 {
                out.push(check("dem_not_covering", if pct < 50.0 { Level::Crit } else { Level::Warn }, &["map.dem_path", "map.tiles_root"], json!({"pct": pct.round()})));
            }
        }
    }

    // the stages
    if cx.on("masih.enabled", false) && cx.on("smart_crop.enabled", false) {
        out.push(check("masih_smart_crop", Level::Info, &["masih.enabled"], json!({})));
    }

    // a changed key the build does not read does nothing
    for (k, _) in cx.next.iter().filter(|(k, v)| cx.now.get(*k) != Some(*v)) {
        if cx.reads(k) == Some(false) && def_for_key(k).map(|d| !d.requires_key).unwrap_or(true) {
            out.push(check("ignored_by_binary", Level::Warn, &[k], json!({"key": k})));
        }
    }
    out.sort_by(|a, b| b.level.cmp(&a.level));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> ProbeReport {
        let p = format!("{}/../../fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        ProbeReport::parse(&std::fs::read(p).unwrap()).unwrap()
    }

    fn flight(r: &ProbeReport) -> ConfigSummary {
        r.configs.iter().flatten().find(|c| c.name == "serial_hil_imx_flight.cfg" && c.text.is_some()).cloned().unwrap()
    }

    fn kc(k: &str, v: &str) -> KeyChange {
        KeyChange { key: k.into(), value: v.into() }
    }

    fn find<'a>(s: &'a Settings, key: &str) -> &'a Setting {
        s.groups.iter().flat_map(|g| g.settings.iter()).find(|x| x.key == key).unwrap_or_else(|| panic!("no setting {key}"))
    }

    fn codes(s: &Settings) -> Vec<&'static str> {
        s.checks.iter().map(|c| c.code).collect()
    }

    /// A probe of a board whose only config is `text`, owned by a build with the fixture's binary
    /// (optionally reading `[poori]` too).
    fn board_with(text: &str, poori: bool) -> (ProbeReport, ConfigSummary) {
        let mut r = fixture("probe_vns_full.json");
        let path = "/home/vns/Desktop/moj/Basir_HIL_06314e5/config/test.cfg".to_string();
        let p = cfg::parse(text);
        let c = ConfigSummary { name: "test.cfg".into(), path: path.clone(), text: Some(text.into()), kv: Some(p.kv), sections: p.sections, ..Default::default() };
        let b = r.builds.as_mut().unwrap().builds.iter_mut().find(|b| b.name == "Basir_HIL_06314e5").unwrap();
        if poori {
            let bin = b.binaries.iter_mut().find(|x| x.rel == "build/basir").unwrap();
            for k in ["poori.enabled", "poori.port", "poori.baud_rate", "poori.tx_rate_hz", "poori.tx_enabled", "poori.rx_enabled", "poori.rx_crc16", "poori.tx_crc16"] {
                bin.cfg_keys.push(k.into());
            }
        }
        b.configs.push(c.clone());
        (r, c)
    }

    fn basir_cfg(name: &str) -> String {
        std::fs::read_to_string(format!("{}/../../fixtures/cfg/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    #[test]
    fn every_schema_key_is_read_by_basir() {
        // the 06314e5 binary of the fixture reads every key of the form except Poori's
        let r = fixture("probe_vns_full.json");
        let bin = r.build("Basir_HIL_06314e5").unwrap().main_binary().unwrap();
        for def in SCHEMA {
            let key = match def.key {
                Fixed(k) => k.to_string(),
                MohajerPort => "streamer.port".into(),
                Matcher(l) => format!("matcher.4.{l}"),
            };
            let expect = !key.starts_with("poori.");
            assert_eq!(binary_reads(Some(bin), &key), Some(expect), "{key}");
        }
        // and the Poori branch's config.cpp reads [poori] with exactly these names and allowed values
        let src = basir_cfg("serial_hil_imx_flight_poori_7948b22.cfg");
        for k in ["enabled", "port", "rx_crc16", "tx_crc16"] {
            assert!(cfg::parse(&src).kv.contains_key(&format!("poori.{k}")), "{k}");
        }
        for (v, _) in CRC16 {
            assert!(validate_value("poori.rx_crc16", v).is_ok());
        }
    }

    #[test]
    fn the_fixture_flight_config() {
        let r = fixture("probe_vns_full.json");
        let c = flight(&r);
        let s = evaluate(&r, &c, None, &[]);
        assert_eq!(s.build.as_deref(), Some("Basir_HIL_06314e5"));
        assert!(s.binary_scanned && s.active, "the service runs it");
        // Poori is not in this build: offered, but disabled
        assert_eq!(find(&s, "poori.enabled").disabled, Some("binary_lacks_key"));
        assert_eq!(find(&s, "poori.enabled").value, "false");
        // MOHAJER's port is streamer.port: not a choice, the 40-pin header's UART (UARTA on Orin), and the
        // config names it already
        let port = find(&s, "streamer.port");
        assert_eq!(port.value, "/dev/ttyTHS1");
        assert_eq!(port.kind, Kind::HeaderPort { port: Some("/dev/ttyTHS1".into()), controller: Some("3100000.serial".into()), reason: "header_uart" });
        assert!(s.link_fix.is_empty() && !codes(&s).contains(&"port_not_header"), "{:?} {:?}", s.link_fix, s.checks);
        // one switch per matcher, the LoMa engine right after its switch
        let m: Vec<&str> = s.groups.iter().find(|g| g.id == Group::Matching).unwrap().settings.iter().map(|x| x.key.as_str()).filter(|k| k.starts_with("matcher.")).collect();
        assert_eq!(m, vec!["matcher.1.enabled", "matcher.2.enabled", "matcher.3.enabled", "matcher.4.enabled", "matcher.4.loma_engine_path"]);
        assert_eq!(find(&s, "matcher.4.enabled").params["type"], "loma_trt");
        assert_eq!(find(&s, "matcher.4.loma_engine_path").when, Some(When { key: "matcher.4.enabled".into(), value: true }));
        let Kind::Path { options, .. } = &find(&s, "matcher.4.loma_engine_path").kind else { panic!() };
        assert!(options.iter().any(|o| o.value.ends_with("loma_e2e_416_1200_m16_typed.engine") && o.exists == Some(true)));
        // the classical stage as validated
        assert_eq!(find(&s, "classical.mode").value, "fallback");
        assert_eq!(find(&s, "classical.mosaic_source").value, "tiles");
        assert_eq!(find(&s, "classical.gate_c").value, "110");
        assert!(!codes(&s).contains(&"not_validated"));
        // the tile tree is offered with its zooms
        let Kind::Path { options, .. } = &find(&s, "map.tiles_root").kind else { panic!() };
        assert_eq!(options[0].detail.as_deref(), Some("z18"));
        // nothing critical on a working flight config
        assert!(s.checks.iter().all(|c| c.level != Level::Crit), "{:?}", s.checks);
        assert!(codes(&s).contains(&"camera_ignores_dataset"));
        assert!(s.errors.is_empty() && s.changes.is_empty());
    }

    #[test]
    fn the_troubled_board_misses_its_dem() {
        let r = fixture("probe_troubled_full.json");
        let s = evaluate(&r, &flight(&r), None, &[]);
        let c = s.checks.iter().find(|c| c.code == "path_missing").expect("DEM missing");
        assert_eq!(c.keys, vec!["map.dem_path"]);
    }

    #[test]
    fn both_basir_flight_configs() {
        for (name, poori) in [("serial_hil_imx_flight_4b72589.cfg", false), ("serial_hil_imx_flight_poori_7948b22.cfg", true)] {
            let (r, c) = board_with(&basir_cfg(name), poori);
            let s = evaluate(&r, &c, None, &[]);
            assert_eq!(find(&s, "poori.enabled").disabled, if poori { None } else { Some("binary_lacks_key") }, "{name}");
            // no [classical] in these files: BASIR's defaults are shown, the key is not in the file
            let ce = find(&s, "classical.enabled");
            assert_eq!((ce.value.as_str(), ce.in_file), ("false", false));
            assert_eq!(find(&s, "classical.mosaic_source").value, "file");
            assert_eq!(find(&s, "hil_camera_serial.frame_log_every").value, "1");
            // three matchers, LightGlue on; MOHAJER on ttyTHS1 at 10 Hz; ground speed on
            let m: Vec<&str> = s.groups.iter().find(|g| g.id == Group::Matching).unwrap().settings.iter().map(|x| x.key.as_str()).filter(|k| k.starts_with("matcher.")).collect();
            assert_eq!(m, vec!["matcher.1.enabled", "matcher.2.enabled", "matcher.3.enabled"], "{name}");
            assert_eq!(find(&s, "matcher.2.enabled").value, "true");
            assert_eq!(find(&s, "hil_serial.tx_rate_hz").value, "10.0");
            assert!(!codes(&s).contains(&"gs_required"), "{name}: {:?}", s.checks);
            if poori {
                assert_eq!(find(&s, "poori.rx_crc16").value, "ccitt_false");
            }
        }
    }

    #[test]
    fn ground_speed_rule_follows_the_protocol() {
        let (r, c) = board_with(&basir_cfg("serial_hil_imx_flight_poori_7948b22.cfg"), true);
        // MOHAJER without ground speed: BASIR refuses to start
        let s = evaluate(&r, &c, None, &[kc("ground_speed.enabled", "false")]);
        assert!(codes(&s).contains(&"gs_required"), "{:?}", s.checks);
        assert_eq!(s.checks[0].level, Level::Crit);
        // Poori has no speed field: allowed
        let s = evaluate(&r, &c, None, &[kc("ground_speed.enabled", "false"), kc("poori.enabled", "true")]);
        assert!(!codes(&s).contains(&"gs_required") && codes(&s).contains(&"gs_poori_exempt"), "{:?}", s.checks);
        // a build without Poori cannot be talked out of the rule
        let (r, c) = board_with(&basir_cfg("serial_hil_imx_flight_4b72589.cfg"), false);
        let s = evaluate(&r, &c, None, &[kc("ground_speed.enabled", "false"), kc("poori.enabled", "true")]);
        assert!(codes(&s).contains(&"gs_required") && codes(&s).contains(&"poori_unsupported"), "{:?}", s.checks);
    }

    #[test]
    fn validation() {
        assert_eq!(validate_value("classical.gate_c", " 120 ").unwrap(), "120");
        assert_eq!(validate_value("classical.gate_c", "20").unwrap_err().code, "value.out_of_range");
        assert_eq!(validate_value("classical.gate_c", "abc").unwrap_err().code, "value.not_number");
        assert_eq!(validate_value("hil_camera_serial.frame_log_every", "0").unwrap_err().code, "value.out_of_range");
        assert_eq!(validate_value("hil_camera_serial.frame_log_every", "2.5").unwrap_err().code, "value.not_int");
        assert_eq!(validate_value("hil_camera_serial.frame_log_quality", "100").unwrap(), "100");
        assert_eq!(validate_value("masih.enabled", "on").unwrap(), "true");
        assert_eq!(validate_value("masih.enabled", "maybe").unwrap_err().code, "value.not_bool");
        assert_eq!(validate_value("classical.mode", "fallback").unwrap(), "fallback");
        assert_eq!(validate_value("classical.mode", "sometimes").unwrap_err().code, "value.not_a_choice");
        assert_eq!(validate_value("poori.enabled", "1").unwrap(), "true");
        assert_eq!(validate_value("poori.tx_crc16", "crc32").unwrap_err().code, "value.not_a_choice");
        assert_eq!(validate_value("streamer.port", "/dev/ttyTHS2").unwrap(), "/dev/ttyTHS2");
        assert_eq!(validate_value("hil_serial.port", "/home/x").unwrap_err().code, "value.not_device");
        assert_eq!(validate_value("map.dem_path", "relative.tif").unwrap_err().code, "value.not_absolute");
        assert_eq!(validate_value("map.tiles_root", "").unwrap_err().code, "value.empty");
        assert_eq!(validate_value("matcher.3.enabled", "false").unwrap(), "false");
        assert_eq!(validate_value("matcher.3.loma_engine_path", "/a/b.engine").unwrap(), "/a/b.engine");
        // keys outside the form pass through
        assert_eq!(validate_value("map.lens_cx", " 713.6").unwrap(), "713.6");
    }

    #[test]
    fn pending_changes_drive_the_checks() {
        let r = fixture("probe_vns_full.json");
        let c = flight(&r);
        let s = evaluate(
            &r,
            &c,
            None,
            &[kc("classical.gate_c", "95"), kc("map.max_zoom", "17"), kc("matcher.4.enabled", "false"), kc("classical.enabled", "false"), kc("masih.enabled", "true"), kc("classical.edge_reject_m", "5")],
        );
        let cs = codes(&s);
        assert!(cs.contains(&"zoom_order") && cs.contains(&"nothing_matches"), "{cs:?}");
        assert_eq!(s.errors.len(), 1, "edge 5 m is below the form's limit");
        assert_eq!(s.errors[0].keys, vec!["classical.edge_reject_m"]);
        // masih is already on: no change; the rest are changes
        let keys: Vec<&str> = s.changes.iter().map(|c| c.key.as_str()).collect();
        assert_eq!(keys, vec!["classical.gate_c", "map.max_zoom", "matcher.4.enabled", "classical.enabled"]);
        // a gate other than the validated one, with the stage on
        let s = evaluate(&r, &c, None, &[kc("classical.gate_c", "95")]);
        let nv = s.checks.iter().find(|c| c.code == "not_validated").unwrap();
        assert_eq!(nv.keys, vec!["classical.gate_c"]);
        // the live camera off: the recording is what feeds BASIR
        let s = evaluate(&r, &c, None, &[kc("hil_camera_serial.enabled", "false")]);
        assert!(!codes(&s).contains(&"camera_ignores_dataset") && !codes(&s).contains(&"dataset_none"));
        let s = evaluate(&r, &c, None, &[kc("hil_camera_serial.enabled", "false"), kc("data.file", "")]);
        assert!(codes(&s).contains(&"dataset_none"));
        // another port than the header's UART: said, and put right by the write
        let s = evaluate(&r, &c, None, &[kc("streamer.port", "/dev/ttyUSB3")]);
        assert!(codes(&s).contains(&"port_not_header"), "{:?}", s.checks);
        assert_eq!(s.link_fix, vec![kc("streamer.port", "/dev/ttyTHS1")]);
    }

    #[test]
    fn the_link_always_uses_the_header_uart() {
        // a Poori build: switching to Poori points poori.port at the same UART, at Poori's speed
        let (r, c) = board_with("[streamer]\nport = /dev/ttyTHS2\nbaud_rate = 115200\n[hil_serial]\nenabled = true\n[poori]\nenabled = false\nbaud_rate = 9600\n", true);
        let s = evaluate(&r, &c, None, &[]);
        assert!(codes(&s).contains(&"port_not_header") && codes(&s).contains(&"baud_not_protocol"), "{:?}", s.checks);
        assert_eq!(s.link_fix, vec![kc("streamer.port", "/dev/ttyTHS1"), kc("streamer.baud_rate", MOHAJER_BAUD)]);
        let s = evaluate(&r, &c, None, &[kc("poori.enabled", "true")]);
        assert_eq!(find(&s, "poori.port").kind, Kind::HeaderPort { port: Some("/dev/ttyTHS1".into()), controller: Some("3100000.serial".into()), reason: "header_uart" });
        assert_eq!(s.link_fix, vec![kc("streamer.port", "/dev/ttyTHS1"), kc("poori.port", "/dev/ttyTHS1"), kc("poori.baud_rate", POORI_BAUD)]);
        // hil_serial.port overrides streamer.port in BASIR: it is set too
        let (r, c) = board_with("[streamer]\nport = /dev/ttyTHS1\n[hil_serial]\nport = /dev/ttyUSB0\n", false);
        let s = evaluate(&r, &c, None, &[]);
        assert_eq!(s.link_fix, vec![kc("hil_serial.port", "/dev/ttyTHS1")]);
        // a board whose 40-pin UART the station cannot tell: nothing is guessed or rewritten
        let (mut r, c) = board_with("[streamer]\nport = /dev/ttyTHS2\n", false);
        r.identity.as_mut().unwrap().model = Some("Some other board".into());
        let s = evaluate(&r, &c, None, &[]);
        assert!(s.link_fix.is_empty() && s.header_uart.port.is_none() && codes(&s).contains(&"header_uart_unknown"), "{:?}", s.checks);
        assert_eq!(find(&s, "streamer.port").kind, Kind::HeaderPort { port: None, controller: None, reason: "unknown_model" });
    }

    #[test]
    fn dem_coverage_from_the_map_inventory() {
        use crate::maps::{DemSource, TileIndex, ZoomIndex};
        let r = fixture("probe_vns_full.json");
        let c = flight(&r);
        let root = "/home/vns/Desktop/moj/data/map/Sattlite/merged_all";
        let dem = "/home/vns/Desktop/moj/data/map/DEM/esfahan.tif";
        let z = 18;
        let (x0, x1) = (crate::maps::lon2tile(51.0, z), crate::maps::lon2tile(52.0, z));
        let (y0, y1) = (crate::maps::lat2tile(33.0, z), crate::maps::lat2tile(32.0, z));
        let zi = ZoomIndex { n: 10, x0, x1, y0, y1, cols: [(x0, vec![[y0, y1]])].into(), ..Default::default() };
        let mk = |bbox: [f64; 4]| Inventory {
            index: TileIndex { root: root.into(), ok: true, zooms: [(18, zi.clone())].into(), meta: Some(json!({"minzoom": 18, "maxzoom": 18})), ..Default::default() },
            dem: vec![DemSource { path: dem.into(), ok: true, bbox: Some(bbox), ..Default::default() }],
            ..Default::default()
        };
        let inv = mk([50.0, 31.0, 53.0, 34.0]);
        let s = evaluate(&r, &c, Some(&inv), &[]);
        assert!(!codes(&s).contains(&"dem_not_covering"), "{:?}", s.checks);
        let inv = mk([51.5, 31.0, 53.0, 34.0]);
        let s = evaluate(&r, &c, Some(&inv), &[]);
        let ch = s.checks.iter().find(|c| c.code == "dem_not_covering").expect("half the tiles have no DEM");
        assert!((ch.params["pct"].as_f64().unwrap() - 50.0).abs() <= 1.0, "{ch:?}");
        // a zoom outside metadata.json
        let s = evaluate(&r, &c, Some(&inv), &[kc("map.max_zoom", "19")]);
        assert!(codes(&s).contains(&"zoom_outside_meta") && codes(&s).contains(&"zoom_no_tiles") && codes(&s).contains(&"zoom_not_18"), "{:?}", s.checks);
    }

    #[test]
    fn a_matcher_after_a_gap_is_not_read() {
        let (r, c) = board_with("[matcher.1]\nname = a\ntype = loma_trt\n[matcher.3]\nname = c\nenabled = true\n[data]\nfile = /x\n", false);
        let s = evaluate(&r, &c, None, &[]);
        assert_eq!(find(&s, "matcher.3.enabled").disabled, Some("matcher_not_read"));
        assert_eq!(find(&s, "matcher.1.enabled").disabled, None);
        assert_eq!(find(&s, "matcher.1.enabled").value, "true", "enabled defaults to true");
        assert!(codes(&s).contains(&"matcher_not_read"));
        // the LoMa matcher gets its engine setting even without the key in the file
        assert!(!find(&s, "matcher.1.loma_engine_path").in_file);
    }
}
