//! What a run of BASIR was set up to do, from the config it ran with (`config_used.cfg`, the copy
//! BASIR puts in every run folder): the autopilot protocol, the camera or dataset source, the lens
//! and mount, the matchers in their order, and the stages that can produce a fix. The values are
//! read with BASIR's own getters' rules (std::stoi / std::stod / get_bool and their defaults).

use std::collections::BTreeMap;

use serde::Serialize;

use super::geom::{Lens, PatchCfg};
use crate::cfg;

/// `Config::get_double`: std::stod of the value, so a leading number counts ("87.0 deg" is 87).
pub fn cfg_f64(kv: &BTreeMap<String, String>, key: &str, def: f64) -> f64 {
    let Some(v) = kv.get(key) else { return def };
    let t = v.trim();
    if let Ok(x) = t.parse::<f64>() {
        return x;
    }
    // the longest leading prefix that is a number
    let mut best = None;
    for (i, c) in t.char_indices() {
        if !(c.is_ascii_digit() || "+-.eE".contains(c)) {
            break;
        }
        if let Ok(x) = t[..i + c.len_utf8()].parse::<f64>() {
            best = Some(x);
        }
    }
    best.unwrap_or(def)
}

/// `Config::get_int`: std::stoi, the leading integer ("1456.0" is 1456).
pub fn cfg_i32(kv: &BTreeMap<String, String>, key: &str, def: i32) -> i32 {
    let Some(v) = kv.get(key) else { return def };
    let t = v.trim();
    let mut end = 0;
    for (i, c) in t.char_indices() {
        if c.is_ascii_digit() || (i == 0 && (c == '-' || c == '+')) {
            end = i + c.len_utf8();
        } else {
            break;
        }
    }
    t[..end].parse::<i32>().unwrap_or(def)
}

/// `Config::get_bool`: true/1/yes/on, false/0/no/off, anything else keeps the default.
pub fn cfg_bool(kv: &BTreeMap<String, String>, key: &str, def: bool) -> bool {
    match kv.get(key).map(|v| v.trim().to_ascii_lowercase()) {
        Some(v) if ["true", "1", "yes", "on"].contains(&v.as_str()) => true,
        Some(v) if ["false", "0", "no", "off"].contains(&v.as_str()) => false,
        _ => def,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    #[default]
    Mohajer,
    Poori,
}

/// Where the frames come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// The live camera, paired with the autopilot's packets (`[hil_camera_serial]`).
    Camera,
    /// A recorded dataset, its frames picked by the autopilot's packets (`[hil_serial]`).
    Dataset,
    /// An offline replay of a dataset: no autopilot link at all.
    Offline,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct MatcherInfo {
    pub name: String,
    pub kind: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RunConfig {
    pub protocol: Protocol,
    pub source: Source,
    pub lens: Lens,
    #[serde(skip)]
    pub patch: PatchCfg,
    /// `[data] heading_offset_deg`: the image top points at yaw + this (the camera's mount).
    pub heading_offset_deg: f64,
    pub attitude_correction: bool,
    /// `[processing] attitude_correction_use_heading_offset`.
    pub attitude_uses_offset: bool,
    /// The enabled matchers, in the order BASIR tries them for the fix it sends.
    pub matchers: Vec<MatcherInfo>,
    pub classical: bool,
    pub classical_filter: bool,
    /// The classical fix is sent when no matcher has one (`[classical] tx_fallback`).
    pub classical_tx: bool,
    /// A matcher fix with fewer inliers yields to an accepted classical fix (`fallback_min_inliers`).
    pub prefer_over_inliers: i64,
    pub masih: bool,
    /// BASIR writes its JSONL status and Masih telemetry to the bridge (`[ui_serial] enabled`).
    pub ui_serial: bool,
    pub tiles_root: Option<String>,
    /// The autopilot TX clock (Hz): Poori's own, MOHAJER's `[hil_serial] tx_rate_hz` (0 = one per match).
    pub tx_rate_hz: f64,
    /// The calibration label in the config's header (`# label: ...`), when it has one.
    pub label: Option<String>,
}

impl Default for RunConfig {
    fn default() -> Self {
        RunConfig::from_kv(&BTreeMap::new(), None)
    }
}

impl RunConfig {
    pub fn parse(text: &str) -> RunConfig {
        let p = cfg::parse(text);
        let label = text
            .lines()
            .take(40)
            .filter_map(|l| l.trim().strip_prefix('#'))
            .find_map(|l| l.trim().strip_prefix("label:").or_else(|| l.trim().strip_prefix("Label:")).map(|v| v.trim().to_string()))
            .filter(|s| !s.is_empty());
        RunConfig::from_kv(&p.kv, label)
    }

    pub fn from_kv(kv: &BTreeMap<String, String>, label: Option<String>) -> RunConfig {
        let poori = cfg_bool(kv, "poori.enabled", false);
        let camera = cfg_bool(kv, "hil_camera_serial.enabled", false);
        let serial = cfg_bool(kv, "hil_serial.enabled", false) || camera;
        let source = if camera {
            Source::Camera
        } else if serial {
            Source::Dataset
        } else if kv.get("data.file").map(|f| !f.trim().is_empty()).unwrap_or(false) {
            Source::Offline
        } else {
            Source::Unknown
        };
        let mut matchers = Vec::new();
        for i in 1..=8 {
            let prefix = format!("matcher.{i}.");
            let Some(name) = kv.get(&format!("{prefix}name")) else { break };
            if !cfg_bool(kv, &format!("{prefix}enabled"), true) {
                continue;
            }
            matchers.push(MatcherInfo { name: name.clone(), kind: kv.get(&format!("{prefix}type")).cloned().unwrap_or_else(|| "sift_opencv".into()) });
        }
        let classical = cfg_bool(kv, "classical.enabled", false);
        let tx_rate_hz = if poori { cfg_f64(kv, "poori.tx_rate_hz", 10.0) } else { cfg_f64(kv, "hil_serial.tx_rate_hz", 0.0) };
        RunConfig {
            protocol: if poori { Protocol::Poori } else { Protocol::Mohajer },
            source,
            lens: Lens::from_cfg(kv),
            patch: PatchCfg::from_cfg(kv),
            heading_offset_deg: cfg_f64(kv, "data.heading_offset_deg", 0.0),
            attitude_correction: cfg_bool(kv, "processing.attitude_correction", true),
            attitude_uses_offset: cfg_bool(kv, "processing.attitude_correction_use_heading_offset", true),
            matchers,
            classical,
            classical_filter: classical && cfg_bool(kv, "classical.filter", false),
            classical_tx: classical && cfg_bool(kv, "classical.tx_fallback", true),
            prefer_over_inliers: cfg_i32(kv, "classical.fallback_min_inliers", 30) as i64,
            masih: cfg_bool(kv, "masih.enabled", false),
            ui_serial: cfg_bool(kv, "ui_serial.enabled", false),
            tiles_root: kv.get("map.tiles_root").filter(|s| !s.trim().is_empty()).cloned(),
            tx_rate_hz,
            label,
        }
    }

    /// The name a matcher fix is shown with: the matcher's type, which says what it is (`loma_trt`).
    pub fn matcher_kind(&self, name: &str) -> Option<&str> {
        self.matchers.iter().find(|m| m.name == name).map(|m| m.kind.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const POORI_FLIGHT: &str = include_str!("../../../../fixtures/cfg/serial_hil_imx_flight_poori_7948b22.cfg");

    #[test]
    fn the_flight_config_as_basir_reads_it() {
        let c = RunConfig::parse(POORI_FLIGHT);
        assert_eq!(c.protocol, Protocol::Mohajer, "[poori] enabled = false in that file");
        assert_eq!(c.source, Source::Camera);
        assert_eq!(c.heading_offset_deg, 180.0);
        assert!(!c.attitude_uses_offset);
        assert_eq!(c.matchers, vec![MatcherInfo { name: "lightglue_onnx".into(), kind: "lightglue_onnx".into() }]);
        assert!(c.masih);
        assert!(!c.ui_serial);
        assert_eq!(c.lens.width_px, 1456);
        assert!(c.patch.square_crop && c.patch.attitude_footprint_corners);
        assert_eq!(c.patch.crop_margin, 1.0);
        assert_eq!(c.patch.max_patch_side_px, 3072);
        assert_eq!(c.tx_rate_hz, 10.0);
        // the last assignment of a key wins, as in BASIR
        let p = RunConfig::parse(&format!("{POORI_FLIGHT}\n[poori]\nenabled = true\n"));
        assert_eq!(p.protocol, Protocol::Poori);
    }

    #[test]
    fn getters_follow_basir() {
        let kv: BTreeMap<String, String> = [("a", "87.0 deg"), ("b", "1456.0"), ("c", "yes"), ("d", "maybe"), ("e", "-12"), ("f", "x")].into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        assert_eq!(cfg_f64(&kv, "a", 0.0), 87.0);
        assert_eq!(cfg_f64(&kv, "f", 3.5), 3.5);
        assert_eq!(cfg_i32(&kv, "b", 0), 1456);
        assert_eq!(cfg_i32(&kv, "e", 0), -12);
        assert!(cfg_bool(&kv, "c", false));
        assert!(cfg_bool(&kv, "d", true), "an unknown word keeps the default");
        assert!(!cfg_bool(&kv, "d", false));
        let c = RunConfig::parse("[matcher.1]\nname = a\nenabled = false\n[matcher.2]\nname = b\ntype = loma_trt\n[matcher.4]\nname = gap\n[classical]\nenabled = true\n");
        assert_eq!(c.matchers, vec![MatcherInfo { name: "b".into(), kind: "loma_trt".into() }], "the scan stops at the first missing number");
        assert!(c.classical && c.classical_tx && !c.classical_filter);
        assert_eq!(c.prefer_over_inliers, 30);
        assert_eq!(c.source, Source::Unknown);
    }
}
