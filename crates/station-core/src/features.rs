//! What a BASIR build can do, read from its own binary rather than from its name.
//!
//! A deep probe returns, per binary, the class names compiled into it (RTTI/symbols), the
//! config keys it reads (string literals) and the shared libraries it links. A feature is
//! one of those markers; two builds are compared marker by marker, and their config keys
//! are compared key by key, which is how a build switch can say beforehand which settings
//! the other build would silently ignore.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::model::{Binary, Build};

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    Matcher,
    Stage,
    Io,
    Fix,
    Runtime,
}

#[derive(Debug, Clone, Copy)]
enum Marker {
    Class(&'static str),
    Key(&'static str),
    Lib(&'static str),
}

pub struct FeatureDef {
    pub id: &'static str,
    pub group: Group,
    marker: Marker,
}

const fn f(id: &'static str, group: Group, marker: Marker) -> FeatureDef {
    FeatureDef { id, group, marker }
}

/// The features the station knows how to detect, in display order. The UI translates the ids.
pub const FEATURES: &[FeatureDef] = &[
    f("matcher.loma_trt", Group::Matcher, Marker::Class("LomaTrtMatcher")),
    f("matcher.loma_onnx", Group::Matcher, Marker::Class("LomaMatcher")),
    f("matcher.lightglue", Group::Matcher, Marker::Class("LightGlueMatcher")),
    f("matcher.redi_trt", Group::Matcher, Marker::Class("RediTrtMatcher")),
    f("matcher.edm", Group::Matcher, Marker::Class("EDMMatcher")),
    f("matcher.sift", Group::Matcher, Marker::Class("SIFTMatcher")),
    f("stage.classical", Group::Stage, Marker::Class("ClassicalLocalizer")),
    f("stage.grid_filter", Group::Stage, Marker::Class("ClassicalGridFilter")),
    f("stage.tile_mosaic", Group::Stage, Marker::Key("classical.mosaic_source")),
    f("stage.edge_rule", Group::Stage, Marker::Key("classical.edge_reject_m")),
    f("stage.ground_speed", Group::Stage, Marker::Class("GroundSpeedWorker")),
    f("stage.masih", Group::Stage, Marker::Class("MasihController")),
    f("stage.smart_crop", Group::Stage, Marker::Class("SmartCropTracker")),
    f("stage.agl", Group::Stage, Marker::Class("AglTracker")),
    f("io.camera_argus", Group::Io, Marker::Class("nvarguscamerasrc")),
    f("io.frame_log", Group::Io, Marker::Class("FrameLogger")),
    f("io.ui_serial", Group::Io, Marker::Class("UiSerialLink")),
    f("io.tx_fixed_rate", Group::Io, Marker::Key("hil_serial.tx_rate_hz")),
    f("io.strict_live", Group::Io, Marker::Key("hil_serial.strict_live_telemetry")),
    f("fix.principal_point", Group::Fix, Marker::Key("map.lens_cx")),
    f("rt.tensorrt", Group::Runtime, Marker::Lib("libnvinfer.so")),
    f("rt.onnxruntime", Group::Runtime, Marker::Lib("libonnxruntime.so")),
    f("rt.gdal", Group::Runtime, Marker::Lib("libgdal.so")),
    f("rt.gstreamer", Group::Runtime, Marker::Lib("libgstreamer-1.0.so")),
];

fn has(bin: &Binary, m: Marker) -> bool {
    match m {
        Marker::Class(c) => bin.classes.iter().any(|x| x == c),
        Marker::Key(k) => bin.cfg_keys.iter().any(|x| x == k),
        Marker::Lib(l) => bin.libs.iter().any(|x| x.starts_with(l)),
    }
}

/// Feature id -> present, for a scanned binary; `None` when the binary was not scanned.
pub fn detect(bin: &Binary) -> Option<BTreeMap<&'static str, bool>> {
    if !bin.scanned() {
        return None;
    }
    Some(FEATURES.iter().map(|d| (d.id, has(bin, d.marker))).collect())
}

/// The OpenCV a binary was linked against: `libopencv_core.so.4.5d` -> `4.5d`, `.408` -> `4.8`.
pub fn opencv_version(bin: &Binary) -> Option<String> {
    let lib = bin.libs.iter().find(|l| l.starts_with("libopencv_core.so."))?;
    let v = lib.trim_start_matches("libopencv_core.so.");
    if v.len() == 3 && v.chars().all(|c| c.is_ascii_digit()) {
        // OpenCV 4.8 from JetPack names its SONAME by major+minor digits: 408
        let (major, minor) = v.split_at(1);
        return Some(format!("{}.{}", major, minor.trim_start_matches('0')));
    }
    Some(v.to_string())
}

#[derive(Debug, Clone, Serialize)]
pub struct FeatureRow {
    pub id: &'static str,
    pub group: Group,
    /// One entry per compared build; `None` = that build's binary was not scanned.
    pub values: Vec<Option<bool>>,
    pub differs: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct KeyRow {
    pub key: String,
    pub present: Vec<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Comparison {
    pub builds: Vec<String>,
    pub commits: Vec<Option<String>>,
    pub opencv: Vec<Option<String>>,
    pub features: Vec<FeatureRow>,
    /// Config keys read by some of the builds but not all (the ones a switch would change).
    pub key_differences: Vec<KeyRow>,
    pub keys_common: usize,
}

pub fn compare(builds: &[&Build]) -> Comparison {
    let bins: Vec<Option<&Binary>> = builds.iter().map(|b| b.main_binary()).collect();
    let detected: Vec<Option<BTreeMap<&'static str, bool>>> =
        bins.iter().map(|b| b.and_then(detect)).collect();
    let features = FEATURES
        .iter()
        .map(|d| {
            let values: Vec<Option<bool>> =
                detected.iter().map(|m| m.as_ref().map(|m| m[d.id])).collect();
            let known: BTreeSet<bool> = values.iter().flatten().copied().collect();
            FeatureRow { id: d.id, group: d.group, differs: known.len() > 1, values }
        })
        .collect();
    let key_sets: Vec<Option<BTreeSet<&str>>> = bins
        .iter()
        .map(|b| b.filter(|b| b.scanned()).map(|b| b.cfg_keys.iter().map(|k| k.as_str()).collect()))
        .collect();
    let all: BTreeSet<&str> = key_sets.iter().flatten().flat_map(|s| s.iter().copied()).collect();
    let mut key_differences = Vec::new();
    let mut keys_common = 0;
    for k in all {
        let present: Vec<bool> = key_sets.iter().map(|s| s.as_ref().map(|s| s.contains(k)).unwrap_or(false)).collect();
        if present.iter().all(|p| *p) {
            keys_common += 1;
        } else {
            key_differences.push(KeyRow { key: k.to_string(), present });
        }
    }
    Comparison {
        builds: builds.iter().map(|b| b.name.clone()).collect(),
        commits: builds.iter().map(|b| b.commit()).collect(),
        opencv: bins.iter().map(|b| b.and_then(opencv_version)).collect(),
        features,
        key_differences,
        keys_common,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opencv_versions() {
        let b = |l: &str| Binary { libs: vec![l.into()], ..Default::default() };
        assert_eq!(opencv_version(&b("libopencv_core.so.4.5d")).as_deref(), Some("4.5d"));
        assert_eq!(opencv_version(&b("libopencv_core.so.408")).as_deref(), Some("4.8"));
        assert_eq!(opencv_version(&b("libopencv_core.so.410")).as_deref(), Some("4.10"));
    }
}
