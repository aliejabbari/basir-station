//! BASIR's camera geometry, ported line for line so the ground station draws the camera's ground
//! footprint the way BASIR computes it, not an approximation of it:
//!
//! * `Lens` is `LensParams` (include/basir/types.hpp): `derive_hv_from_dfov_deg`,
//!   `effective_fov_xy_deg`, `ground_footprint_m`; `Lens::from_cfg` is `load_hil_config`'s `[map]`
//!   lens keys (src/config.cpp), defaults included;
//! * `optical_axis_ground_offset_ned_m` and `ned_offset_to_latlon` are src/geo.cpp's;
//! * `attitude_corner_footprint_m` and `compute_patch_size` are src/hil_runner.cpp's: the four
//!   corner rays of the lens rotated by roll, pitch and yaw into NED and cut with the ground.
//!
//! `camera_footprint` adds what BASIR's sizing does not need but a map does: the corners themselves,
//! with the image clocked by the config's `heading_offset_deg` about the boresight (the mount), and
//! the tilt taken with the yaw BASIR's attitude correction uses, so the footprint, the raw match and
//! the corrected match on the map relate exactly as they do inside BASIR.

use std::collections::BTreeMap;
use std::f64::consts::PI;

pub const EARTH_RADIUS_M: f64 = 6378137.0;
pub const MAX_MERCATOR_LAT_DEG: f64 = 85.05112878;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct Lens {
    pub width_px: i32,
    pub height_px: i32,
    pub dfov_deg: f64,
    pub fov_x_deg: f64,
    pub fov_y_deg: f64,
}

impl Default for Lens {
    /// `LensConfig`'s defaults (the parser's, too).
    fn default() -> Self {
        Lens { width_px: 1080, height_px: 1920, dfov_deg: 0.0, fov_x_deg: 85.1, fov_y_deg: 54.7 }
    }
}

/// `derive_hv_from_dfov_deg`: horizontal and vertical FOV from a diagonal one and the image's aspect.
pub fn derive_hv_from_dfov_deg(dfov_deg: f64, w: i32, h: i32) -> (f64, f64) {
    if !(dfov_deg > 1e-6) || w <= 0 || h <= 0 {
        return (0.0, 0.0);
    }
    let tdiag = ((dfov_deg * PI / 180.0) / 2.0).tan();
    if !(tdiag > 1e-12) {
        return (0.0, 0.0);
    }
    let aw = w as f64;
    let ah = h as f64;
    let adiag = aw.hypot(ah);
    if !(adiag > 1e-12) {
        return (0.0, 0.0);
    }
    let tx = tdiag * (aw / adiag);
    let ty = tdiag * (ah / adiag);
    (2.0 * tx.atan() * 180.0 / PI, 2.0 * ty.atan() * 180.0 / PI)
}

use super::run::{cfg_bool, cfg_f64, cfg_i32};

impl Lens {
    /// The `[map]` lens keys as `load_hil_config` reads them: with `lens_dfov` > 0 the horizontal and
    /// vertical FOV are derived from it and the config's image size.
    pub fn from_cfg(kv: &BTreeMap<String, String>) -> Lens {
        let d = Lens::default();
        let mut l = Lens {
            width_px: cfg_i32(kv, "map.lens_width", d.width_px),
            height_px: cfg_i32(kv, "map.lens_height", d.height_px),
            dfov_deg: cfg_f64(kv, "map.lens_dfov", d.dfov_deg),
            fov_x_deg: cfg_f64(kv, "map.lens_fov_x", d.fov_x_deg),
            fov_y_deg: cfg_f64(kv, "map.lens_fov_y", d.fov_y_deg),
        };
        if l.dfov_deg > 0.0 {
            let (h, v) = derive_hv_from_dfov_deg(l.dfov_deg, l.width_px, l.height_px);
            if h > 0.0 && v > 0.0 {
                l.fov_x_deg = h;
                l.fov_y_deg = v;
            }
        }
        l
    }

    /// The lens as `MapLoaderWrapper::load_map` builds it for a frame: the frame's own image size,
    /// the config's FOVs (it passes `dfov_deg` again, so the diagonal is re-split for that size).
    pub fn for_image(&self, w: i32, h: i32) -> Lens {
        Lens { width_px: w, height_px: h, ..*self }
    }

    pub fn effective_fov_xy_deg(&self) -> (f64, f64) {
        if self.dfov_deg > 0.0 {
            let (hx, vy) = derive_hv_from_dfov_deg(self.dfov_deg, self.width_px, self.height_px);
            if hx > 0.0 && vy > 0.0 {
                return (hx, vy);
            }
        }
        (self.fov_x_deg, self.fov_y_deg)
    }

    /// Width and height (m) of the nadir footprint at `altitude_m`.
    pub fn ground_footprint_m(&self, altitude_m: f64) -> (f64, f64) {
        let (fx, fy) = self.effective_fov_xy_deg();
        let w = 2.0 * altitude_m * (fx * PI / 180.0 / 2.0).tan();
        let h = 2.0 * altitude_m * (fy * PI / 180.0 / 2.0).tan();
        (w, h)
    }
}

/// Where the optical axis meets the ground, north and east of the nadir point (m).
pub fn optical_axis_ground_offset_ned_m(roll_deg: f64, pitch_deg: f64, yaw_deg: f64, alt_agl: f64) -> Option<(f64, f64)> {
    if !alt_agl.is_finite() || alt_agl <= 0.1 {
        return None;
    }
    let (roll, pitch, yaw) = (roll_deg * PI / 180.0, pitch_deg * PI / 180.0, yaw_deg * PI / 180.0);
    let (sr, cr) = roll.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    let (sy, cy) = yaw.sin_cos();
    let v_n = cr * sp * cy + sr * sy;
    let v_e = cr * sp * sy - sr * cy;
    let v_d = cr * cp;
    if !v_d.is_finite() || v_d <= 1e-6 {
        return None;
    }
    let t = alt_agl / v_d;
    Some((t * v_n, t * v_e))
}

/// `geo::ned_offset_to_latlon`.
pub fn ned_offset_to_latlon(ref_lat: f64, ref_lon: f64, north_m: f64, east_m: f64) -> (f64, f64) {
    let lat_rad = ref_lat * PI / 180.0;
    let dlat_rad = north_m / EARTH_RADIUS_M;
    let mut clat = lat_rad.cos();
    if clat.abs() < 1e-12 {
        clat = if clat >= 0.0 { 1e-12 } else { -1e-12 };
    }
    let dlon_rad = east_m / (EARTH_RADIUS_M * clat);
    (ref_lat + dlat_rad * 180.0 / PI, ref_lon + dlon_rad * 180.0 / PI)
}

/// North and east metres from `a` to `b`, the inverse of `ned_offset_to_latlon` at `a`.
pub fn ne_between(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    let n = (b.0 - a.0) * PI / 180.0 * EARTH_RADIUS_M;
    let e = (b.1 - a.1) * PI / 180.0 * EARTH_RADIUS_M * (a.0 * PI / 180.0).cos();
    (n, e)
}

/// Ground distance (m) the way BASIR measures `err_from_fusion_m` and Poori's accuracy.
pub fn distance_m(a: (f64, f64), b: (f64, f64)) -> f64 {
    let dn = (b.0 - a.0) * 111320.0;
    let de = (b.1 - a.1) * 111320.0 * ((a.0 + b.0) * 0.5 * PI / 180.0).cos();
    dn.hypot(de)
}

/// `geo::meters_per_pixel` of a web-mercator zoom level.
pub fn meters_per_pixel(lat_deg: f64, zoom: i32, tile_size: i32) -> f64 {
    let r = lat_deg.clamp(-MAX_MERCATOR_LAT_DEG, MAX_MERCATOR_LAT_DEG) * PI / 180.0;
    let world = (tile_size as f64) * 2f64.powi(zoom);
    (2.0 * PI * EARTH_RADIUS_M) / world * r.cos()
}

/// BASIR's body-to-NED rotation of `attitude_corner_footprint_m`: roll about x, pitch about y, yaw about z.
fn rotate_to_ned(roll_deg: f64, pitch_deg: f64, yaw_deg: f64, x: f64, y: f64, z: f64) -> [f64; 3] {
    let (sr, cr) = (roll_deg * PI / 180.0).sin_cos();
    let (sp, cp) = (pitch_deg * PI / 180.0).sin_cos();
    let (sy, cy) = (yaw_deg * PI / 180.0).sin_cos();
    let x1 = x;
    let y1 = cr * y - sr * z;
    let z1 = sr * y + cr * z;
    let x2 = cp * x1 + sp * z1;
    let y2 = y1;
    let z2 = -sp * x1 + cp * z1;
    [cy * x2 - sy * y2, sy * x2 + cy * y2, z2]
}

/// The lens's half-FOV tangents, when BASIR would project its corners at all.
fn corner_tangents(lens: &Lens) -> Option<(f64, f64)> {
    let (fx, fy) = lens.effective_fov_xy_deg();
    if !(fx > 0.0) || !(fy > 0.0) || fx >= 179.0 || fy >= 179.0 {
        return None;
    }
    Some(((fx * PI / 180.0 / 2.0).tan(), (fy * PI / 180.0 / 2.0).tan()))
}

/// The four corners of the camera footprint, north/east of the nadir point (m), in BASIR's loop order
/// (sx = -1, -1, +1, +1; sy = -1, +1, -1, +1). `clock_deg` turns the image about the boresight first.
fn corners_raw(lens: &Lens, agl: f64, roll: f64, pitch: f64, yaw: f64, clock_deg: f64) -> Option<[(f64, f64); 4]> {
    if !(agl > 0.1) {
        return None;
    }
    let (tx, ty) = corner_tangents(lens)?;
    let (sc, cc) = (clock_deg * PI / 180.0).sin_cos();
    let mut out = [(0.0, 0.0); 4];
    let mut k = 0;
    for sx in [-1.0, 1.0] {
        for sy_img in [-1.0, 1.0] {
            let (x, y) = (sy_img * ty, sx * tx);
            let (x, y) = if clock_deg == 0.0 { (x, y) } else { (cc * x - sc * y, sc * x + cc * y) };
            let v = rotate_to_ned(roll, pitch, yaw, x, y, 1.0);
            if !v[2].is_finite() || v[2] <= 1e-6 {
                return None;
            }
            let scale = agl / v[2];
            let (n, e) = (scale * v[0], scale * v[1]);
            if !n.is_finite() || !e.is_finite() {
                return None;
            }
            out[k] = (n, e);
            k += 1;
        }
    }
    Some(out)
}

/// `attitude_corner_footprint_m`: width (east) and height (north) of the box around the projected corners.
pub fn attitude_corner_footprint_m(lens: &Lens, agl: f64, roll: f64, pitch: f64, yaw: f64) -> Option<(f64, f64)> {
    let c = corners_raw(lens, agl, roll, pitch, yaw, 0.0)?;
    let center = optical_axis_ground_offset_ned_m(roll, pitch, yaw, agl)?;
    let (mut min_n, mut max_n, mut min_e, mut max_e) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
    for (n, e) in c {
        let (rn, re) = (n - center.0, e - center.1);
        min_n = min_n.min(rn);
        max_n = max_n.max(rn);
        min_e = min_e.min(re);
        max_e = max_e.max(re);
    }
    let (w, h) = (max_e - min_e, max_n - min_n);
    (w > 0.0 && h > 0.0).then_some((w, h))
}

/// The `[map]` keys BASIR's patch sizing reads.
#[derive(Debug, Clone, Copy)]
pub struct PatchCfg {
    pub patch_width: i32,
    pub patch_height: i32,
    pub square_crop: bool,
    pub crop_margin: f64,
    pub attitude_footprint_corners: bool,
    pub max_patch_side_px: i32,
}

impl Default for PatchCfg {
    fn default() -> Self {
        PatchCfg { patch_width: 0, patch_height: 0, square_crop: false, crop_margin: 1.03, attitude_footprint_corners: false, max_patch_side_px: 4096 }
    }
}

impl PatchCfg {
    pub fn from_cfg(kv: &BTreeMap<String, String>) -> PatchCfg {
        let d = PatchCfg::default();
        PatchCfg {
            patch_width: cfg_i32(kv, "map.patch_width", 0),
            patch_height: cfg_i32(kv, "map.patch_height", 0),
            square_crop: cfg_bool(kv, "map.square_crop", false),
            crop_margin: cfg_f64(kv, "map.crop_margin", d.crop_margin),
            attitude_footprint_corners: cfg_bool(kv, "map.attitude_footprint_corners", false),
            max_patch_side_px: cfg_i32(kv, "map.max_patch_side_px", d.max_patch_side_px),
        }
    }
}

fn round_up_32(v: i32) -> i32 {
    256.max(((v + 31) / 32) * 32)
}

fn max_patch_side(cfg: &PatchCfg) -> i32 {
    const HARD: i32 = 8192;
    if cfg.max_patch_side_px <= 0 { HARD } else { cfg.max_patch_side_px.clamp(256, HARD) }
}

fn safe_ceil_px(v: f64, fallback: i32) -> i32 {
    if !v.is_finite() || v <= 0.0 {
        return fallback;
    }
    if v >= (i32::MAX / 2) as f64 {
        return i32::MAX / 2;
    }
    v.ceil() as i32
}

fn square_and_cap(w: i32, h: i32, cfg: &PatchCfg) -> (i32, i32) {
    let (mut w, mut h) = (w, h);
    if cfg.square_crop {
        let s = w.max(h);
        w = s;
        h = s;
    }
    let max_side = max_patch_side(cfg);
    if w > max_side || h > max_side {
        w = w.min(max_side);
        h = h.min(max_side);
    }
    w = round_up_32(w);
    h = round_up_32(h);
    if w > max_side {
        w = (max_side / 32) * 32;
    }
    if h > max_side {
        h = (max_side / 32) * 32;
    }
    (w.max(256), h.max(256))
}

/// `compute_patch_size`: the map patch (px) BASIR cuts for a frame.
pub fn compute_patch_size(lens: &Lens, altitude: f64, mpp: f64, cfg: &PatchCfg, att: Option<(f64, f64, f64)>) -> (i32, i32) {
    if cfg.patch_width > 0 || cfg.patch_height > 0 {
        let w = if cfg.patch_width > 0 { cfg.patch_width } else { cfg.patch_height };
        let h = if cfg.patch_height > 0 { cfg.patch_height } else { cfg.patch_width };
        return square_and_cap(w, h, cfg);
    }
    let lens_w = lens.width_px.max(1);
    let lens_h = lens.height_px.max(1);
    if !(altitude > 0.1) || !(mpp > 1e-6) {
        return square_and_cap(lens_w, lens_h, cfg);
    }
    let (mut fw, mut fh) = lens.ground_footprint_m(altitude);
    if cfg.attitude_footprint_corners {
        if let Some((r, p, y)) = att {
            if let Some((aw, ah)) = attitude_corner_footprint_m(lens, altitude, r, p, y) {
                fw = fw.max(aw);
                fh = fh.max(ah);
            }
        }
    }
    let margin = if cfg.crop_margin.is_finite() { cfg.crop_margin.clamp(1.0, 5.0) } else { 1.03 };
    let mut tw = (fw * margin).max(64.0);
    let mut th = (fh * margin).max(64.0);
    if cfg.square_crop {
        let s = tw.max(th);
        tw = s;
        th = s;
    }
    let w = safe_ceil_px(tw / mpp, lens_w).max(256);
    let h = safe_ceil_px(th / mpp, lens_h).max(256);
    square_and_cap(w, h, cfg)
}

/// What the camera saw of the ground for one frame.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct Footprint {
    /// Corners north/east of the nadir point (m), in drawing order around the quadrilateral.
    pub corners_ne: [(f64, f64); 4],
    /// The optical axis on the ground, north/east of the nadir point (m).
    pub axis_ne: (f64, f64),
}

/// The camera's ground footprint for a frame, consistent with BASIR's own maths for that frame:
/// the corner rays of `attitude_corner_footprint_m`, the image turned about the boresight by the
/// mount (`heading_offset_deg`: the image top points at yaw + offset, which is the heading BASIR
/// rotates the image by), and the tilt taken with the yaw BASIR's attitude correction uses
/// (`yaw + offset` when `attitude_correction_use_heading_offset`, else the raw yaw). With an offset of
/// 0 or 180 deg the corners are exactly BASIR's.
pub fn camera_footprint(lens: &Lens, agl: f64, roll: f64, pitch: f64, yaw: f64, heading_offset_deg: f64, attitude_uses_offset: bool) -> Option<Footprint> {
    let yaw_att = if attitude_uses_offset { yaw + heading_offset_deg } else { yaw };
    let clock = if attitude_uses_offset { 0.0 } else { heading_offset_deg };
    let c = corners_raw(lens, agl, roll, pitch, yaw_att, clock)?;
    let axis = optical_axis_ground_offset_ned_m(roll, pitch, yaw_att, agl)?;
    // BASIR's loop order is a zig-zag (0,1 one side, 2,3 the other): around the quadrilateral is 0,1,3,2
    Some(Footprint { corners_ne: [c[0], c[1], c[3], c[2]], axis_ne: axis })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    // BASIR's own code, compiled: types.hpp, src/geo.cpp and hil_runner.cpp's sizing copied verbatim
    // (fixtures/ground/footprint_ref.cpp prints this file)
    const REF: &str = include_str!("../../../../fixtures/ground/footprint_ref.json");

    fn close(a: f64, b: f64, what: &str) {
        let tol = 1e-9 * b.abs().max(1.0);
        assert!((a - b).abs() <= tol, "{what}: {a} vs BASIR {b}");
    }

    fn pair(v: &Value) -> Option<(f64, f64)> {
        v.as_array().map(|a| (a[0].as_f64().unwrap(), a[1].as_f64().unwrap()))
    }

    #[test]
    fn the_port_gives_basirs_numbers() {
        let r: Value = serde_json::from_str(REF).unwrap();
        let cases = r["cases"].as_array().unwrap();
        assert!(cases.len() >= 8);
        for c in cases {
            let name = c["name"].as_str().unwrap();
            let lens = Lens {
                width_px: c["w"].as_i64().unwrap() as i32,
                height_px: c["h"].as_i64().unwrap() as i32,
                dfov_deg: c["dfov"].as_f64().unwrap(),
                fov_x_deg: c["fov_x"].as_f64().unwrap(),
                fov_y_deg: c["fov_y"].as_f64().unwrap(),
            };
            let (agl, roll, pitch, yaw, lat) = (c["agl"].as_f64().unwrap(), c["roll"].as_f64().unwrap(), c["pitch"].as_f64().unwrap(), c["yaw"].as_f64().unwrap(), c["lat"].as_f64().unwrap());
            let (ex, ey) = lens.effective_fov_xy_deg();
            let want = pair(&c["eff_fov"]).unwrap();
            close(ex, want.0, &format!("{name} fov x"));
            close(ey, want.1, &format!("{name} fov y"));
            let (gw, gh) = lens.ground_footprint_m(agl);
            let want = pair(&c["ground"]).unwrap();
            close(gw, want.0, &format!("{name} ground w"));
            close(gh, want.1, &format!("{name} ground h"));
            match (optical_axis_ground_offset_ned_m(roll, pitch, yaw, agl), pair(&c["axis"])) {
                (Some(a), Some(b)) => {
                    close(a.0, b.0, &format!("{name} axis n"));
                    close(a.1, b.1, &format!("{name} axis e"));
                }
                (None, None) => {}
                (a, b) => panic!("{name} axis: {a:?} vs BASIR {b:?}"),
            }
            match (attitude_corner_footprint_m(&lens, agl, roll, pitch, yaw), pair(&c["bbox"])) {
                (Some(a), Some(b)) => {
                    close(a.0, b.0, &format!("{name} bbox w"));
                    close(a.1, b.1, &format!("{name} bbox h"));
                }
                (None, None) => {}
                (a, b) => panic!("{name} bbox: {a:?} vs BASIR {b:?}"),
            }
            // the corner rays themselves (BASIR's loop order), where BASIR projects them
            let mine = corners_raw(&lens, agl, roll, pitch, yaw, 0.0);
            match (&mine, c["corners"].as_array()) {
                (Some(m), Some(b)) if agl > 0.1 => {
                    for (i, p) in b.iter().enumerate() {
                        let p = pair(p).unwrap();
                        close(m[i].0, p.0, &format!("{name} corner {i} n"));
                        close(m[i].1, p.1, &format!("{name} corner {i} e"));
                    }
                }
                (None, _) => assert!(c["bbox"].is_null(), "{name}: no corners where BASIR has a box"),
                _ => {}
            }
            let mpp = meters_per_pixel(lat, 18, 256);
            close(mpp, c["mpp"].as_f64().unwrap(), &format!("{name} mpp"));
            let cfg = PatchCfg { square_crop: true, crop_margin: 1.0, attitude_footprint_corners: true, max_patch_side_px: 3072, ..Default::default() };
            let px = compute_patch_size(&lens, agl, mpp, &cfg, Some((roll, pitch, yaw)));
            let want = c["patch_px"].as_array().unwrap();
            assert_eq!((px.0 as i64, px.1 as i64), (want[0].as_i64().unwrap(), want[1].as_i64().unwrap()), "{name} patch px");
        }
        for n in r["ned"].as_array().unwrap() {
            let v: Vec<f64> = n.as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
            let (la, lo) = ned_offset_to_latlon(v[0], v[1], v[2], v[3]);
            close(la, v[4], "ned lat");
            close(lo, v[5], "ned lon");
        }
    }

    #[test]
    fn the_mount_offset_turns_the_image_not_the_tilt() {
        let lens = Lens { width_px: 1456, height_px: 1088, dfov_deg: 87.0, fov_x_deg: 74.5, fov_y_deg: 59.2 };
        let (agl, roll, pitch, yaw) = (812.3, 3.2, -1.7, 274.9);
        let base = corners_raw(&lens, agl, roll, pitch, yaw, 0.0).unwrap();
        // the Kashan flight config: camera turned 180 deg, attitude correction with the raw yaw
        let f = camera_footprint(&lens, agl, roll, pitch, yaw, 180.0, false).unwrap();
        let axis = optical_axis_ground_offset_ned_m(roll, pitch, yaw, agl).unwrap();
        assert_eq!(f.axis_ne, axis, "tilt as BASIR's attitude correction takes it");
        for c in f.corners_ne {
            assert!(base.iter().any(|b| (b.0 - c.0).abs() < 1e-6 && (b.1 - c.1).abs() < 1e-6), "a 180 deg clocking keeps BASIR's corner set: {c:?}");
        }
        // no offset: exactly BASIR's corners, in drawing order
        let f0 = camera_footprint(&lens, agl, roll, pitch, yaw, 0.0, false).unwrap();
        assert_eq!(f0.corners_ne, [base[0], base[1], base[3], base[2]]);
        // a 90 deg mount swaps the long side: nadir, north-up, the 1456 px side then runs north-south
        let n0 = camera_footprint(&lens, 500.0, 0.0, 0.0, 0.0, 0.0, false).unwrap();
        let n90 = camera_footprint(&lens, 500.0, 0.0, 0.0, 0.0, 90.0, false).unwrap();
        let span = |f: &Footprint| {
            let ns: Vec<f64> = f.corners_ne.iter().map(|c| c.0).collect();
            let es: Vec<f64> = f.corners_ne.iter().map(|c| c.1).collect();
            (ns.iter().cloned().fold(f64::MIN, f64::max) - ns.iter().cloned().fold(f64::MAX, f64::min), es.iter().cloned().fold(f64::MIN, f64::max) - es.iter().cloned().fold(f64::MAX, f64::min))
        };
        let (gw, gh) = lens.ground_footprint_m(500.0);
        let (sn, se) = span(&n0);
        assert!((se - gw).abs() < 1e-6 && (sn - gh).abs() < 1e-6, "nadir footprint is ground_footprint_m: {sn} {se} vs {gw} {gh}");
        let (sn, se) = span(&n90);
        assert!((sn - gw).abs() < 1e-6 && (se - gh).abs() < 1e-6);
        // with the offset in the attitude yaw (use_heading_offset = true) the tilt turns with it
        let fo = camera_footprint(&lens, agl, roll, pitch, yaw, 180.0, true).unwrap();
        let ax = optical_axis_ground_offset_ned_m(roll, pitch, yaw + 180.0, agl).unwrap();
        assert!((fo.axis_ne.0 - ax.0).abs() < 1e-9 && (fo.axis_ne.1 - ax.1).abs() < 1e-9);
        // a ray above the horizon: nothing to draw
        assert!(camera_footprint(&lens, 600.0, 80.0, 0.0, 0.0, 0.0, false).is_none());
        assert!(camera_footprint(&lens, 0.05, 0.0, 0.0, 0.0, 0.0, false).is_none());
    }

    #[test]
    fn the_lens_from_a_config_follows_config_cpp() {
        let kv: BTreeMap<String, String> = [("map.lens_width", "1456"), ("map.lens_height", "1088"), ("map.lens_dfov", "87.0"), ("map.lens_fov_x", "74.5"), ("map.lens_fov_y", "59.2")]
            .into_iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect();
        let l = Lens::from_cfg(&kv);
        let (h, v) = derive_hv_from_dfov_deg(87.0, 1456, 1088);
        assert_eq!((l.fov_x_deg, l.fov_y_deg), (h, v), "dfov > 0 replaces fov_x/fov_y");
        assert_eq!(Lens::from_cfg(&BTreeMap::new()), Lens::default());
        let mut kv2 = kv.clone();
        kv2.insert("map.lens_dfov".into(), "0".into());
        assert_eq!(Lens::from_cfg(&kv2).fov_x_deg, 74.5);
    }

    #[test]
    fn distances_and_offsets_round_trip() {
        let a = (33.9, 51.57);
        let b = ned_offset_to_latlon(a.0, a.1, 300.0, -400.0);
        let (n, e) = ne_between(a, b);
        assert!((n - 300.0).abs() < 1e-6 && (e + 400.0).abs() < 1e-6, "{n} {e}");
        assert!((distance_m(a, b) - 500.0).abs() < 2.0, "{}", distance_m(a, b));
    }
}
