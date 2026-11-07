//! What map a board carries, compared exactly with another copy of the map.
//!
//! A board missing tiles does not fail: it flies, matches nothing over the gap and comes back with
//! a track that looks like a bad matcher. A stale `metadata.json` is just as quiet: the loader
//! obeys its minzoom/maxzoom and ignores levels it is carrying. So the map page compares the
//! board's tile tree with another one (a folder on this computer, a disk, another board) and with
//! the route of a recording, and sends exactly what is missing.
//!
//! The comparison works on run-length indexes (`probe/basir_maps.py`, the old station's
//! `map_index.py`): a z18 column is almost always one unbroken run of y values, so 800k tiles fit
//! in ~20 kB and set operations on them are exact. The board scans itself with the Python file;
//! this computer scans with `scan_local`, a port that must give the same index (tested).

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The index layout version both sides share (map_index.FORMAT).
pub const FORMAT: u32 = 1;
pub const TILE_EXT: [&str; 4] = [".png", ".jpg", ".jpeg", ".webp"];

pub type Runs = Vec<[u32; 2]>;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ZoomIndex {
    pub cols: BTreeMap<u32, Runs>,
    /// Bytes per column, for honest size estimates.
    pub colb: BTreeMap<u32, u64>,
    pub n: u64,
    pub bytes: u64,
    pub ext: String,
    pub x0: u32,
    pub x1: u32,
    pub y0: u32,
    pub y1: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TileIndex {
    pub root: String,
    pub ok: bool,
    pub error: String,
    pub zooms: BTreeMap<u32, ZoomIndex>,
    pub n: u64,
    pub bytes: u64,
    pub meta: Option<Value>,
    pub meta_error: String,
    /// metadata.json as text (BASIR searches the text, it does not parse JSON).
    pub meta_raw: Option<String>,
    pub format: u32,
    /// The disk that holds the tree.
    pub free: Option<DiskSpace>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DiskSpace {
    pub total: u64,
    pub free: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DemSource {
    pub path: String,
    pub name: String,
    pub ok: bool,
    pub error: String,
    pub size: Option<u64>,
    pub width: Option<u64>,
    pub height: Option<u64>,
    pub epsg: Option<u32>,
    /// West, south, east, north in degrees.
    pub bbox: Option<[f64; 4]>,
}

/// A fault code from `meta_faults` (`nometa`, `notiles`, `badzoom`, `ghost`, `hidden`) or from the
/// config check (`cfg_missing`, `cfg_meta`), with its zoom list.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct MapFault {
    pub code: String,
    pub z: Option<String>,
    pub text: Option<String>,
}

/// Everything known about one copy of the map.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Inventory {
    pub format: u32,
    pub index: TileIndex,
    pub meta_faults: Vec<MapFault>,
    pub derived_meta: Option<Value>,
    pub dem: Vec<DemSource>,
}

// ───────────────────────────── geometry ─────────────────────────────

pub fn tile2lon(x: f64, z: u32) -> f64 {
    x / f64::from(1u32 << z) * 360.0 - 180.0
}

pub fn tile2lat(y: f64, z: u32) -> f64 {
    let n = std::f64::consts::PI - 2.0 * std::f64::consts::PI * y / f64::from(1u32 << z);
    n.sinh().atan().to_degrees()
}

pub fn lon2tile(lon: f64, z: u32) -> u32 {
    let n = f64::from(1u32 << z);
    ((lon + 180.0) / 360.0 * n).floor().clamp(0.0, n - 1.0) as u32
}

pub fn lat2tile(lat: f64, z: u32) -> u32 {
    let n = f64::from(1u32 << z);
    let r = lat.to_radians();
    ((1.0 - (r.tan() + 1.0 / r.cos()).ln() / std::f64::consts::PI) / 2.0 * n).floor().clamp(0.0, n - 1.0) as u32
}

/// Metres per pixel at a zoom and latitude.
pub fn gsd(z: u32, lat: f64) -> f64 {
    156_543.033_928 * lat.to_radians().cos() / f64::from(1u32 << z)
}

// ───────────────────────────── run lengths ─────────────────────────────

pub fn rl_from(mut vals: Vec<u32>) -> Runs {
    vals.sort_unstable();
    vals.dedup();
    let mut out: Runs = Vec::new();
    for v in vals {
        match out.last_mut() {
            Some(r) if r[1] + 1 == v => r[1] = v,
            _ => out.push([v, v]),
        }
    }
    out
}

pub fn rl_len(rs: &[[u32; 2]]) -> u64 {
    rs.iter().map(|r| u64::from(r[1] - r[0]) + 1).sum()
}

pub fn rl_and(a: &[[u32; 2]], b: &[[u32; 2]]) -> Runs {
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < a.len() && j < b.len() {
        let lo = a[i][0].max(b[j][0]);
        let hi = a[i][1].min(b[j][1]);
        if lo <= hi {
            out.push([lo, hi]);
        }
        if a[i][1] < b[j][1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

/// a minus b.
pub fn rl_sub(a: &[[u32; 2]], b: &[[u32; 2]]) -> Runs {
    let mut out = Vec::new();
    let mut j = 0;
    for r in a {
        let (mut lo, hi) = (r[0], r[1]);
        while j < b.len() && b[j][1] < lo {
            j += 1;
        }
        let mut k = j;
        while k < b.len() && b[k][0] <= hi {
            if b[k][0] > lo {
                out.push([lo, b[k][0] - 1]);
            }
            if b[k][1] >= hi {
                lo = hi + 1;
                break;
            }
            lo = b[k][1] + 1;
            k += 1;
        }
        if lo <= hi {
            out.push([lo, hi]);
        }
    }
    out
}

pub fn rl_clip(rs: &[[u32; 2]], lo: u32, hi: u32) -> Runs {
    rl_and(rs, &[[lo, hi]])
}

// ───────────────────────────── comparisons ─────────────────────────────

/// Which part of the map an operation is about.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Region {
    All,
    /// West, south, east, north in degrees.
    Box { bbox: [f64; 4] },
    /// The tiles under a route plus `ring` tiles around every point, at each zoom.
    Route { points: Vec<[f64; 2]>, ring: u32 },
}

/// Column -> runs of the tiles a region holds at zoom z (None = no limit).
pub fn region_tiles(region: &Region, z: u32) -> Option<BTreeMap<u32, Runs>> {
    match region {
        Region::All => None,
        Region::Box { bbox } => {
            let (x0, x1) = (lon2tile(bbox[0], z), lon2tile(bbox[2], z));
            let (y0, y1) = (lat2tile(bbox[3], z), lat2tile(bbox[1], z));
            Some((x0.min(x1)..=x0.max(x1)).map(|x| (x, vec![[y0.min(y1), y0.max(y1)]])).collect())
        }
        Region::Route { points, ring } => {
            let r = *ring as i64;
            let mut cols: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
            let max = (1i64 << z) - 1;
            let mut last: Option<(i64, i64)> = None;
            for p in points {
                let (tx, ty) = (i64::from(lon2tile(p[1], z)), i64::from(lat2tile(p[0], z)));
                // fill between samples so a sparse track still makes a continuous corridor: one step
                // per tile along the longer axis, however long the leg (a 100 km leg at z18 is
                // ~800 tiles, the whole world 2^18)
                let steps = last.map(|(lx, ly)| (tx - lx).abs().max((ty - ly).abs())).unwrap_or(0);
                for s in 0..=steps {
                    let (cx, cy) = match last {
                        Some((lx, ly)) if steps > 0 => (lx + (tx - lx) * s / steps, ly + (ty - ly) * s / steps),
                        _ => (tx, ty),
                    };
                    for x in (cx - r).max(0)..=(cx + r).min(max) {
                        let e = cols.entry(x as u32).or_default();
                        e.push((cy - r).max(0) as u32);
                        e.push((cy + r).min(max) as u32);
                    }
                }
                last = Some((tx, ty));
            }
            Some(
                cols.into_iter()
                    .map(|(x, ends)| {
                        let mut runs: Runs = ends.chunks(2).map(|c| [c[0], c[1]]).collect();
                        runs.sort_unstable();
                        let mut merged: Runs = Vec::new();
                        for r in runs {
                            match merged.last_mut() {
                                Some(m) if r[0] <= m[1] + 1 => m[1] = m[1].max(r[1]),
                                _ => merged.push(r),
                            }
                        }
                        (x, merged)
                    })
                    .collect(),
            )
        }
    }
}

fn clip_cols(cols: &BTreeMap<u32, Runs>, region: Option<&BTreeMap<u32, Runs>>) -> BTreeMap<u32, Runs> {
    match region {
        None => cols.clone(),
        Some(reg) => cols
            .iter()
            .filter_map(|(x, rs)| reg.get(x).map(|r| (*x, rl_and(rs, r))))
            .filter(|(_, rs)| !rs.is_empty())
            .collect(),
    }
}

/// One zoom of a two-sided comparison.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ZoomCompare {
    pub z: u32,
    /// Tiles the region needs (only for a box or a route).
    pub wanted: Option<u64>,
    pub source: u64,
    pub target: u64,
    pub both: u64,
    /// On the source and not on the target: what a copy would send.
    pub missing: u64,
    /// Estimated bytes of `missing`, from the source's per-column sizes.
    pub missing_bytes: u64,
    /// On the target only.
    pub extra: u64,
    /// For a region: wanted tiles neither side has.
    pub nowhere: Option<u64>,
}

fn count(cols: &BTreeMap<u32, Runs>) -> u64 {
    cols.values().map(|r| rl_len(r)).sum()
}

fn and_cols(a: &BTreeMap<u32, Runs>, b: &BTreeMap<u32, Runs>) -> BTreeMap<u32, Runs> {
    a.iter()
        .filter_map(|(x, ra)| b.get(x).map(|rb| (*x, rl_and(ra, rb))))
        .filter(|(_, r)| !r.is_empty())
        .collect()
}

fn sub_cols(a: &BTreeMap<u32, Runs>, b: &BTreeMap<u32, Runs>) -> BTreeMap<u32, Runs> {
    a.iter()
        .map(|(x, ra)| (*x, b.get(x).map(|rb| rl_sub(ra, rb)).unwrap_or_else(|| ra.clone())))
        .filter(|(_, r)| !r.is_empty())
        .collect()
}

/// Per zoom: how much of `source` the `target` carries, inside `region`. `target` may be empty
/// (`None`) when only the region matters: then everything is "missing" from it.
pub fn compare(source: &TileIndex, target: Option<&TileIndex>, region: &Region) -> Vec<ZoomCompare> {
    let mut zs: BTreeSet<u32> = source.zooms.keys().copied().collect();
    if let Some(t) = target {
        zs.extend(t.zooms.keys().copied());
    }
    let empty = ZoomIndex::default();
    zs.into_iter()
        .map(|z| {
            let reg = region_tiles(region, z);
            let s = source.zooms.get(&z).unwrap_or(&empty);
            let t = target.and_then(|t| t.zooms.get(&z)).unwrap_or(&empty);
            let sc = clip_cols(&s.cols, reg.as_ref());
            let tc = clip_cols(&t.cols, reg.as_ref());
            let miss = sub_cols(&sc, &tc);
            let mean = if s.n > 0 { s.bytes as f64 / s.n as f64 } else { 0.0 };
            let missing_bytes: u64 = miss
                .iter()
                .map(|(x, r)| {
                    let col_n = s.cols.get(x).map(|c| rl_len(c)).unwrap_or(0);
                    let per = match (s.colb.get(x), col_n) {
                        (Some(b), n) if n > 0 => *b as f64 / n as f64,
                        _ => mean,
                    };
                    (per * rl_len(r) as f64) as u64
                })
                .sum();
            let (wanted, nowhere) = match &reg {
                Some(r) => {
                    let w = count(r);
                    let have = count(&sc) + count(&sub_cols(&tc, &sc));
                    (Some(w), Some(w.saturating_sub(have)))
                }
                None => (None, None),
            };
            ZoomCompare {
                z,
                wanted,
                source: count(&sc),
                target: count(&tc),
                both: count(&and_cols(&sc, &tc)),
                missing: count(&miss),
                missing_bytes,
                extra: count(&sub_cols(&tc, &sc)),
                nowhere,
            }
        })
        .collect()
}

/// Exactly the tiles the target is short of, as paths relative to the tile root (`18/x/y.png`).
pub fn missing_paths(source: &TileIndex, target: Option<&TileIndex>, zooms: &[u32], region: &Region) -> Vec<String> {
    let empty = ZoomIndex::default();
    let mut out = Vec::new();
    for (z, s) in &source.zooms {
        if !zooms.is_empty() && !zooms.contains(z) {
            continue;
        }
        let reg = region_tiles(region, *z);
        let t = target.and_then(|t| t.zooms.get(z)).unwrap_or(&empty);
        let miss = sub_cols(&clip_cols(&s.cols, reg.as_ref()), &t.cols);
        let ext = if s.ext.is_empty() { ".png" } else { s.ext.as_str() };
        for (x, runs) in miss {
            for r in runs {
                for y in r[0]..=r[1] {
                    out.push(format!("{z}/{x}/{y}{ext}"));
                }
            }
        }
    }
    out
}

/// West, south, east, north over all zooms.
pub fn extent(idx: &TileIndex) -> Option<[f64; 4]> {
    let mut e: Option<[f64; 4]> = None;
    for (z, zi) in &idx.zooms {
        if zi.cols.is_empty() {
            continue;
        }
        let b = [tile2lon(f64::from(zi.x0), *z), tile2lat(f64::from(zi.y1) + 1.0, *z), tile2lon(f64::from(zi.x1) + 1.0, *z), tile2lat(f64::from(zi.y0), *z)];
        e = Some(match e {
            None => b,
            Some(o) => [o[0].min(b[0]), o[1].min(b[1]), o[2].max(b[2]), o[3].max(b[3])],
        });
    }
    e
}

/// The metadata.json this tree should have (map_index.derive_meta): minzoom/maxzoom and bounds
/// from what is on disk, never carried over.
pub fn derive_meta(idx: &TileIndex) -> Option<Value> {
    let zs: Vec<u32> = idx.zooms.iter().filter(|(_, z)| z.n > 0).map(|(z, _)| *z).collect();
    let (lo, hi) = (*zs.first()?, *zs.last()?);
    let mut m: Map<String, Value> = idx.meta.as_ref().and_then(|v| v.as_object().cloned()).unwrap_or_default();
    let fmt = idx.zooms[&lo].ext.trim_start_matches('.').to_string();
    for (k, v) in [("name", "merged-map"), ("format", fmt.as_str()), ("profile", "mercator"), ("scheme", "xyz"), ("type", "overlay")] {
        m.entry(k.to_string()).or_insert_with(|| Value::String(v.to_string()));
    }
    // an integer: BASIR reads the number after `"tilesize":`, and a quoted "256" reads as none
    m.insert("tilesize".into(), Value::from(crate::tilecheck::TILE));
    m.insert("minzoom".into(), Value::from(lo));
    m.insert("maxzoom".into(), Value::from(hi));
    if let Some([w, s, e, n]) = extent(idx) {
        m.insert("bounds".into(), Value::String(format!("{w:.14},{s:.14},{e:.14},{n:.14}")));
        m.insert("center".into(), Value::String(format!("{:.14},{:.14}", (w + e) / 2.0, (s + n) / 2.0)));
    }
    m.insert("derived_note".into(), Value::String("minzoom/maxzoom/bounds derived from the tiles present on this unit by BASIR Station".into()));
    Some(Value::Object(m))
}

fn zoom_of(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn zlist(zs: impl IntoIterator<Item = u32>) -> String {
    zs.into_iter().map(|z| z.to_string()).collect::<Vec<_>>().join(",")
}

/// Where metadata.json disagrees with the tiles beside it (map_index.meta_faults).
pub fn meta_faults(idx: &TileIndex) -> Vec<MapFault> {
    let Some(m) = &idx.meta else {
        return vec![MapFault { code: "nometa".into(), text: Some(idx.meta_error.clone()), ..Default::default() }];
    };
    let have: BTreeSet<u32> = idx.zooms.iter().filter(|(_, z)| z.n > 0).map(|(z, _)| *z).collect();
    if have.is_empty() {
        return vec![MapFault { code: "notiles".into(), ..Default::default() }];
    }
    let (Some(mn), Some(mx)) = (zoom_of(m.get("minzoom")), zoom_of(m.get("maxzoom"))) else {
        return vec![MapFault { code: "badzoom".into(), ..Default::default() }];
    };
    let mut out = Vec::new();
    let ghost: Vec<u32> = (mn.max(0)..=mx.max(0)).map(|z| z as u32).filter(|z| !have.contains(z)).collect();
    let hidden: Vec<u32> = have.iter().copied().filter(|&z| i64::from(z) < mn || i64::from(z) > mx).collect();
    if !ghost.is_empty() {
        out.push(MapFault { code: "ghost".into(), z: Some(zlist(ghost)), ..Default::default() });
    }
    if !hidden.is_empty() {
        out.push(MapFault { code: "hidden".into(), z: Some(zlist(hidden)), ..Default::default() });
    }
    out
}

/// Where the config's zoom range disagrees with the tiles or with metadata.json.
pub fn config_faults(idx: &TileIndex, min_zoom: Option<u32>, max_zoom: Option<u32>) -> Vec<MapFault> {
    let (Some(lo), Some(hi)) = (min_zoom, max_zoom) else { return Vec::new() };
    let mut out = Vec::new();
    let missing: Vec<u32> = (lo..=hi).filter(|z| idx.zooms.get(z).map(|zi| zi.n == 0).unwrap_or(true)).collect();
    if !missing.is_empty() {
        out.push(MapFault { code: "cfg_missing".into(), z: Some(zlist(missing)), ..Default::default() });
    }
    if let Some(m) = &idx.meta {
        if let (Some(mn), Some(mx)) = (zoom_of(m.get("minzoom")), zoom_of(m.get("maxzoom"))) {
            if i64::from(lo) < mn || i64::from(hi) > mx {
                out.push(MapFault { code: "cfg_meta".into(), ..Default::default() });
            }
        }
    }
    out
}

// ───────────────────────────── after a copy ─────────────────────────────

/// What BASIR's TilesetMetadata::load reads for `key` (map_tiles.cpp): the first `"key"` in the
/// text, then the next `:`, then std::stoi of what follows (leading blanks, a sign, digits); -1
/// when any of that fails. Not JSON: a quoted number, or the key appearing first inside another
/// value, reads differently from what a JSON parser sees, and this is what the board will see.
pub fn basir_meta_int(text: &str, key: &str) -> i64 {
    let Some(at) = text.find(&format!("\"{key}\"")) else { return -1 };
    let Some(colon) = text[at..].find(':') else { return -1 };
    let rest = text[at + colon + 1..].trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
    let (sign, digits) = match rest.as_bytes().first() {
        Some(b'-') => (-1i64, &rest[1..]),
        Some(b'+') => (1, &rest[1..]),
        _ => (1, rest),
    };
    let n: String = digits.chars().take_while(char::is_ascii_digit).collect();
    match n.parse::<i64>() {
        Ok(v) if v <= i64::from(i32::MAX) => sign * v,
        _ => -1,
    }
}

/// The zoom keys of the board's active config (BASIR's defaults when a key is absent).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CfgZoom {
    pub min_zoom: Option<u32>,
    pub max_zoom: Option<u32>,
    pub default_zoom: Option<u32>,
}

/// BASIR's MapTilesLoader zoom range for a tree and a config: the config range narrowed by
/// metadata.json (or metadata.json's when they do not overlap), then by the zoom folders present.
/// Returns (lo, hi, disjoint).
pub fn basir_zoom_range(idx: &TileIndex, cfg: &CfgZoom) -> (i64, i64, bool) {
    let raw = idx.meta_raw.as_deref().unwrap_or("");
    let (cmin, cmax) = (cfg.min_zoom.map(i64::from).unwrap_or(0), cfg.max_zoom.map(i64::from).unwrap_or(23));
    let (mmin, mmax) = if idx.meta_raw.is_some() { (basir_meta_int(raw, "minzoom"), basir_meta_int(raw, "maxzoom")) } else { (-1, -1) };
    let (mmin, mmax) = (if mmin >= 0 { mmin } else { -1 }, if mmax >= 0 { mmax } else { -1 });
    let mut disjoint = false;
    let (mut lo, mut hi);
    if mmin >= 0 && mmax >= 0 {
        lo = cmin.max(mmin);
        hi = cmax.min(mmax);
        if lo > hi {
            disjoint = true;
            lo = mmin;
            hi = mmax;
        }
    } else {
        lo = if cmin >= 0 { cmin } else { 0 };
        hi = if cmax >= 0 { cmax } else { 23 };
    }
    if lo == hi || mmin < 0 {
        let dirs: Vec<i64> = idx.zooms.keys().map(|z| i64::from(*z)).collect();
        if let (Some(&dmin), Some(&dmax)) = (dirs.iter().min(), dirs.iter().max()) {
            lo = lo.max(dmin);
            hi = hi.min(dmax);
            if lo > hi {
                lo = dmin;
                hi = dmax;
            }
        }
    }
    (lo, hi, disjoint)
}

/// The verdict on a target after a copy.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Verification {
    /// Nothing in `problems`.
    pub ok: bool,
    /// What would make BASIR miss tiles or misread the map (codes, see `verify_target`).
    pub problems: Vec<MapFault>,
    /// Worth knowing, not wrong.
    pub warnings: Vec<MapFault>,
    pub zooms: Vec<u32>,
    pub meta_minzoom: Option<i64>,
    pub meta_maxzoom: Option<i64>,
    pub meta_tilesize: Option<i64>,
    /// BASIR's zoom range with this metadata.json and the board's config.
    pub basir_zoom: Option<[i64; 2]>,
    /// The zoom BASIR falls back to (default_zoom clamped to that range).
    pub basir_default: Option<i64>,
    /// Region tiles the source holds (at the copied zooms), how many of them the target holds now,
    /// and how many it lacks that were good on the source.
    pub wanted: u64,
    pub present: u64,
    pub missing: u64,
    /// Lacking because the source's file was bad (refused at the source).
    pub missing_bad_source: u64,
}

fn fault(code: &str, z: Option<String>, text: Option<String>) -> MapFault {
    MapFault { code: code.into(), z, text }
}

/// Check a target after a copy, the way BASIR will read it:
///  - metadata.json: valid JSON; `minzoom`/`maxzoom` integers that BASIR's text search reads the
///    same, equal to the lowest and highest zoom on disk (`meta_*`); `tilesize` 256; `bounds`
///    covering every tile of the copied region;
///  - completeness: every region tile the source holds at the copied zooms is on the target now
///    (`incomplete`), except those the source's own file was bad for (a warning);
///  - names: BASIR opens `<y>.png` only (`ext`);
///  - with the board's active config: BASIR's zoom range (config narrowed by metadata.json) is not
///    empty (`cfg_meta_disjoint`), holds every copied zoom (`basir_ignores`) and every zoom in it is
///    on disk for the region (`basir_zoom_missing`).
pub fn verify_target(source: &TileIndex, target: &TileIndex, region: &Region, zooms: &[u32], cfg: Option<&CfgZoom>, bad_source: &BTreeSet<String>) -> Verification {
    let mut v = Verification { zooms: target.zooms.iter().filter(|(_, z)| z.n > 0).map(|(z, _)| *z).collect(), ..Default::default() };
    let copied: Vec<u32> = if zooms.is_empty() { source.zooms.keys().copied().collect() } else { zooms.to_vec() };
    // metadata.json
    match (&target.meta, &target.meta_raw) {
        (None, _) => v.problems.push(fault("meta_unreadable", None, Some(target.meta_error.clone()))),
        (Some(m), raw) => {
            let raw = raw.as_deref().unwrap_or("");
            let lo = v.zooms.first().map(|z| i64::from(*z));
            let hi = v.zooms.last().map(|z| i64::from(*z));
            for (key, want) in [("minzoom", lo), ("maxzoom", hi)] {
                let json = m.get(key);
                let basir = basir_meta_int(raw, key);
                if key == "minzoom" {
                    v.meta_minzoom = Some(basir);
                } else {
                    v.meta_maxzoom = Some(basir);
                }
                match json.and_then(Value::as_i64) {
                    None => v.problems.push(fault("meta_not_int", None, Some(format!("{key}: {}", json.map(|j| j.to_string()).unwrap_or_else(|| "—".into()))))),
                    Some(j) if j != basir => v.problems.push(fault("meta_basir_reads", None, Some(format!("{key}: {j} / {basir}")))),
                    Some(j) if Some(j) != want => v.problems.push(fault("meta_range", None, Some(format!("{key}: {j} / {}", want.map(|w| w.to_string()).unwrap_or_default())))),
                    _ => {}
                }
            }
            if let (Some(lo), Some(hi)) = (lo, hi) {
                let ghost: Vec<u32> = (lo..=hi).map(|z| z as u32).filter(|z| !v.zooms.contains(z)).collect();
                if !ghost.is_empty() {
                    v.warnings.push(fault("ghost", Some(zlist(ghost)), None));
                }
            }
            let ts = basir_meta_int(raw, "tilesize");
            v.meta_tilesize = Some(ts);
            if ts != i64::from(crate::tilecheck::TILE) {
                if ts < 0 {
                    v.warnings.push(fault("meta_tilesize", None, Some(m.get("tilesize").map(|j| j.to_string()).unwrap_or_else(|| "—".into()))));
                } else {
                    v.problems.push(fault("meta_tilesize", None, Some(ts.to_string())));
                }
            }
            // bounds cover the region's tiles on the target
            let bounds: Option<[f64; 4]> = match m.get("bounds") {
                Some(Value::String(s)) => {
                    let f: Vec<f64> = s.split(',').filter_map(|p| p.trim().parse().ok()).collect();
                    (f.len() == 4).then(|| [f[0], f[1], f[2], f[3]])
                }
                Some(Value::Array(a)) => {
                    let f: Vec<f64> = a.iter().filter_map(Value::as_f64).collect();
                    (f.len() == 4).then(|| [f[0], f[1], f[2], f[3]])
                }
                _ => None,
            };
            let mut reg_ext: Option<[f64; 4]> = None;
            for z in &copied {
                let Some(zi) = target.zooms.get(z) else { continue };
                let cols = clip_cols(&zi.cols, region_tiles(region, *z).as_ref());
                for (x, rs) in &cols {
                    let b = [tile2lon(f64::from(*x), *z), tile2lat(f64::from(rs[rs.len() - 1][1]) + 1.0, *z), tile2lon(f64::from(*x) + 1.0, *z), tile2lat(f64::from(rs[0][0]), *z)];
                    reg_ext = Some(match reg_ext {
                        None => b,
                        Some(o) => [o[0].min(b[0]), o[1].min(b[1]), o[2].max(b[2]), o[3].max(b[3])],
                    });
                }
            }
            match (bounds, reg_ext) {
                (None, _) => v.warnings.push(fault("meta_no_bounds", None, None)),
                (Some(b), Some(r)) => {
                    let eps = 1e-9;
                    if r[0] < b[0] - eps || r[1] < b[1] - eps || r[2] > b[2] + eps || r[3] > b[3] + eps {
                        v.problems.push(fault("meta_bounds", None, Some(format!("{:.5},{:.5},{:.5},{:.5}", b[0], b[1], b[2], b[3]))));
                    }
                }
                _ => {}
            }
        }
    }
    // completeness and names
    let empty = ZoomIndex::default();
    for z in &copied {
        let s = source.zooms.get(z).unwrap_or(&empty);
        let t = target.zooms.get(z).unwrap_or(&empty);
        let reg = region_tiles(region, *z);
        let want = clip_cols(&s.cols, reg.as_ref());
        let miss = sub_cols(&want, &t.cols);
        v.wanted += count(&want);
        v.present += count(&want) - count(&miss);
        let ext = if s.ext.is_empty() { ".png" } else { s.ext.as_str() };
        let mut bad = 0u64;
        for (x, runs) in &miss {
            for r in runs {
                for y in r[0]..=r[1] {
                    if bad_source.contains(&format!("{z}/{x}/{y}{ext}")) {
                        bad += 1;
                    }
                }
            }
        }
        v.missing_bad_source += bad;
        v.missing += count(&miss) - bad;
        if t.n > 0 && !t.ext.is_empty() && t.ext != ".png" {
            v.problems.push(fault("ext", Some(z.to_string()), Some(t.ext.clone())));
        }
    }
    if v.missing > 0 {
        v.problems.push(fault("incomplete", None, Some(v.missing.to_string())));
    }
    if v.missing_bad_source > 0 {
        v.warnings.push(fault("bad_source", None, Some(v.missing_bad_source.to_string())));
    }
    // the board's config
    if let Some(cfg) = cfg {
        let (lo, hi, disjoint) = basir_zoom_range(target, cfg);
        v.basir_zoom = Some([lo, hi]);
        v.basir_default = Some(i64::from(cfg.default_zoom.unwrap_or(20)).clamp(lo, hi.max(lo)));
        if disjoint {
            v.problems.push(fault("cfg_meta_disjoint", Some(format!("{lo}-{hi}")), None));
        }
        let ignored: Vec<u32> = copied.iter().copied().filter(|z| i64::from(*z) < lo || i64::from(*z) > hi).collect();
        if !ignored.is_empty() {
            v.problems.push(fault("basir_ignores", Some(zlist(ignored)), Some(format!("{lo}-{hi}"))));
        }
        let absent: Vec<u32> = (lo.max(0)..=hi.min(30)).map(|z| z as u32).filter(|z| {
            let reg = region_tiles(region, *z);
            target.zooms.get(z).map(|zi| clip_cols(&zi.cols, reg.as_ref()).is_empty()).unwrap_or(true)
        }).collect();
        if !absent.is_empty() {
            v.problems.push(fault("basir_zoom_missing", Some(zlist(absent)), None));
        }
    }
    v.ok = v.problems.is_empty();
    v
}

// ───────────────────────────── scanning this computer ─────────────────────────────

fn num(s: &str) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// Walk a tile tree on this computer (map_index.scan). Every tile is stat'ed: the number decides
/// whether gigabytes fit on a board, which is no place for an estimate.
pub fn scan_local(root: &Path, progress: &dyn Fn(u64, u64)) -> TileIndex {
    let mut idx = TileIndex { root: root.display().to_string(), format: FORMAT, ..Default::default() };
    let Ok(rd) = std::fs::read_dir(root) else {
        idx.error = format!("not a directory: {}", root.display());
        return idx;
    };
    let mut zdirs: Vec<u32> = rd.flatten().filter(|e| e.path().is_dir()).filter_map(|e| num(&e.file_name().to_string_lossy())).collect();
    zdirs.sort_unstable();
    let mut cols_total = 0u64;
    let mut xs_by_z = Vec::new();
    for z in &zdirs {
        let mut xs: Vec<u32> = std::fs::read_dir(root.join(z.to_string()))
            .map(|rd| rd.flatten().filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false)).filter_map(|e| num(&e.file_name().to_string_lossy())).collect())
            .unwrap_or_default();
        xs.sort_unstable();
        cols_total += xs.len() as u64;
        xs_by_z.push((*z, xs));
    }
    let mut done = 0u64;
    for (z, xs) in xs_by_z {
        let mut zi = ZoomIndex::default();
        let mut exts: BTreeMap<String, u64> = BTreeMap::new();
        let (mut y0, mut y1) = (u32::MAX, 0u32);
        for x in xs {
            let mut ys = Vec::new();
            let mut nbytes = 0u64;
            if let Ok(rd) = std::fs::read_dir(root.join(z.to_string()).join(x.to_string())) {
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    let Some((stem, ext)) = name.rsplit_once('.') else { continue };
                    let ext = format!(".{}", ext.to_ascii_lowercase());
                    if !TILE_EXT.contains(&ext.as_str()) {
                        continue;
                    }
                    let Some(y) = num(stem) else { continue };
                    nbytes += e.metadata().map(|m| m.len()).unwrap_or(0);
                    *exts.entry(ext).or_default() += 1;
                    ys.push(y);
                }
            }
            done += 1;
            if done % 128 == 0 {
                progress(done, cols_total);
            }
            if ys.is_empty() {
                continue;
            }
            let runs = rl_from(ys);
            zi.n += rl_len(&runs);
            zi.bytes += nbytes;
            y0 = y0.min(runs[0][0]);
            y1 = y1.max(runs[runs.len() - 1][1]);
            if zi.cols.is_empty() {
                zi.x0 = x;
            }
            zi.x1 = x;
            zi.colb.insert(x, nbytes);
            zi.cols.insert(x, runs);
        }
        if zi.cols.is_empty() {
            continue;
        }
        zi.y0 = y0;
        zi.y1 = y1;
        zi.ext = exts.iter().max_by_key(|(_, n)| **n).map(|(e, _)| e.clone()).unwrap_or_else(|| ".png".into());
        idx.n += zi.n;
        idx.bytes += zi.bytes;
        idx.zooms.insert(z, zi);
    }
    read_meta(root, &mut idx);
    idx.ok = true;
    progress(cols_total, cols_total);
    idx
}

/// metadata.json as JSON and as text (`basir_maps.read_meta`).
pub fn read_meta(root: &Path, idx: &mut TileIndex) {
    idx.meta = None;
    idx.meta_raw = None;
    idx.meta_error.clear();
    match std::fs::read(root.join("metadata.json")) {
        Ok(b) => match String::from_utf8(b) {
            Ok(s) => {
                idx.meta_raw = Some(s.chars().take(65536).collect());
                match serde_json::from_str(&s) {
                    Ok(v) => idx.meta = Some(v),
                    Err(e) => idx.meta_error = format!("metadata.json is unreadable: {}", e.to_string().chars().take(80).collect::<String>()),
                }
            }
            Err(e) => idx.meta_error = format!("metadata.json is unreadable: {}", e.to_string().chars().take(80).collect::<String>()),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => idx.meta_error = "metadata.json is missing".into(),
        Err(e) => idx.meta_error = format!("metadata.json is unreadable: {e}"),
    }
}

/// The tile root a user picked: the folder that holds `merged_all` is as good as `merged_all`.
pub fn find_tile_root(p: &Path) -> PathBuf {
    let has_zoom = |d: &Path| std::fs::read_dir(d).map(|rd| rd.flatten().any(|e| e.path().is_dir() && num(&e.file_name().to_string_lossy()).is_some())).unwrap_or(false);
    if has_zoom(p) {
        return p.to_path_buf();
    }
    for sub in ["merged_all", "Sattlite/merged_all", "map/Sattlite/merged_all", "data/map/Sattlite/merged_all"] {
        let c = p.join(sub);
        if has_zoom(&c) {
            return c;
        }
    }
    p.to_path_buf()
}

/// The DEM folder that belongs to a tile root by the project's layout (`map/Sattlite/merged_all`
/// next to `map/DEM`).
pub fn sibling_dem_dir(tile_root: &Path) -> Option<PathBuf> {
    let d = tile_root.parent()?.parent()?.join("DEM");
    d.is_dir().then_some(d)
}

/// Every DEM file in a folder (or the one file), with its extent.
pub fn scan_dem_local(p: &Path) -> Vec<DemSource> {
    let mut files = Vec::new();
    if p.is_dir() {
        if let Ok(rd) = std::fs::read_dir(p) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_ascii_lowercase();
                if n.ends_with(".tif") || n.ends_with(".tiff") {
                    files.push(e.path());
                }
            }
        }
    } else if p.is_file() {
        files.push(p.to_path_buf());
    }
    files.sort();
    files.iter().map(|f| read_geotiff(f)).collect()
}

/// A GeoTIFF's size and geographic extent from its header, without GDAL (map_index.read_geotiff).
pub fn read_geotiff(path: &Path) -> DemSource {
    let mut out = DemSource {
        path: path.display().to_string(),
        name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        size: std::fs::metadata(path).ok().map(|m| m.len()),
        ..Default::default()
    };
    match geotiff_header(path) {
        Ok((w, h, epsg, bbox)) => {
            out.ok = true;
            out.width = Some(w);
            out.height = Some(h);
            out.epsg = epsg;
            out.bbox = bbox;
        }
        Err(e) => out.error = e,
    }
    out
}

type GeoHeader = (u64, u64, Option<u32>, Option<[f64; 4]>);

fn geotiff_header(path: &Path) -> std::result::Result<GeoHeader, String> {
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut head = [0u8; 16];
    f.read_exact(&mut head[..8]).map_err(|e| e.to_string())?;
    let le = match &head[..2] {
        b"II" => true,
        b"MM" => false,
        _ => return Err("not a TIFF".into()),
    };
    let u16_ = |b: &[u8]| if le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) };
    let u32_ = |b: &[u8]| if le { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) };
    let u64_ = |b: &[u8]| {
        let a: [u8; 8] = b[..8].try_into().unwrap_or_default();
        if le { u64::from_le_bytes(a) } else { u64::from_be_bytes(a) }
    };
    let f64_ = |b: &[u8]| f64::from_bits(u64_(b));
    let magic = u16_(&head[2..4]);
    let big = magic == 43;
    if magic != 42 && !big {
        return Err("not a TIFF".into());
    }
    let ifd = if big {
        f.read_exact(&mut head[8..16]).map_err(|e| e.to_string())?;
        u64_(&head[8..16])
    } else {
        u64::from(u32_(&head[4..8]))
    };
    f.seek(SeekFrom::Start(ifd)).map_err(|e| e.to_string())?;
    let mut nb = [0u8; 8];
    let n = if big {
        f.read_exact(&mut nb).map_err(|e| e.to_string())?;
        u64_(&nb)
    } else {
        f.read_exact(&mut nb[..2]).map_err(|e| e.to_string())?;
        u64::from(u16_(&nb[..2]))
    };
    let esz = if big { 20 } else { 12 };
    let mut entries = vec![0u8; (n.min(512) as usize) * esz];
    f.read_exact(&mut entries).map_err(|e| e.to_string())?;
    let tsize = |t: u16| -> u64 {
        match t {
            1 | 2 | 6 | 7 => 1,
            3 | 8 => 2,
            4 | 9 | 11 => 4,
            5 | 10 | 12 | 16 | 17 | 18 => 8,
            _ => 1,
        }
    };
    let mut tags: BTreeMap<u16, (u16, u64, Vec<u8>)> = BTreeMap::new();
    for e in entries.chunks(esz) {
        let tag = u16_(&e[0..2]);
        let typ = u16_(&e[2..4]);
        let (cnt, val) = if big { (u64_(&e[4..12]), &e[12..20]) } else { (u64::from(u32_(&e[4..8])), &e[8..12]) };
        let len = tsize(typ) * cnt;
        let inline = if big { 8 } else { 4 };
        let data = if len <= inline {
            val[..len as usize].to_vec()
        } else if len < 1 << 20 {
            let off = if big { u64_(val) } else { u64::from(u32_(val)) };
            let pos = f.stream_position().map_err(|e| e.to_string())?;
            f.seek(SeekFrom::Start(off)).map_err(|e| e.to_string())?;
            let mut d = vec![0u8; len as usize];
            f.read_exact(&mut d).map_err(|e| e.to_string())?;
            f.seek(SeekFrom::Start(pos)).map_err(|e| e.to_string())?;
            d
        } else {
            Vec::new()
        };
        tags.insert(tag, (typ, cnt, data));
    }
    let int = |t: u16| -> Option<u64> {
        let (typ, _, d) = tags.get(&t)?;
        Some(match typ {
            3 => u64::from(u16_(d)),
            4 => u64::from(u32_(d)),
            16 => u64_(d),
            _ => return None,
        })
    };
    let doubles = |t: u16| -> Vec<f64> { tags.get(&t).map(|(_, _, d)| d.chunks(8).filter(|c| c.len() == 8).map(f64_).collect()).unwrap_or_default() };
    let w = int(256).ok_or("no width")?;
    let h = int(257).ok_or("no height")?;
    let scale = doubles(33550);
    let tie = doubles(33922);
    let epsg = tags.get(&34735).and_then(|(_, _, d)| {
        let keys: Vec<u16> = d.chunks(2).map(&u16_).collect();
        keys.chunks(4).skip(1).find(|k| k.len() == 4 && (k[0] == 2048 || k[0] == 3072) && k[1] == 0).map(|k| u32::from(k[3]))
    });
    let bbox = if scale.len() >= 2 && tie.len() >= 6 {
        let (x0, y0) = (tie[3] - tie[0] * scale[0], tie[4] + tie[1] * scale[1]);
        let (x1, y1) = (x0 + w as f64 * scale[0], y0 - h as f64 * scale[1]);
        if epsg == Some(3857) {
            let m2lon = |x: f64| (x / 6_378_137.0).to_degrees();
            let m2lat = |y: f64| (2.0 * (y / 6_378_137.0).exp().atan() - std::f64::consts::FRAC_PI_2).to_degrees();
            Some([m2lon(x0), m2lat(y1), m2lon(x1), m2lat(y0)])
        } else {
            Some([x0, y1, x1, y0])
        }
    } else {
        None
    };
    Ok((w, h, epsg, bbox))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idx(z: u32, cols: &[(u32, &[[u32; 2]])]) -> TileIndex {
        let mut zi = ZoomIndex { ext: ".png".into(), ..Default::default() };
        for (x, rs) in cols {
            zi.cols.insert(*x, rs.to_vec());
            zi.colb.insert(*x, rl_len(rs) * 100);
            zi.n += rl_len(rs);
            zi.bytes += rl_len(rs) * 100;
        }
        zi.x0 = cols.first().map(|c| c.0).unwrap_or(0);
        zi.x1 = cols.last().map(|c| c.0).unwrap_or(0);
        zi.y0 = cols.iter().map(|c| c.1[0][0]).min().unwrap_or(0);
        zi.y1 = cols.iter().map(|c| c.1[c.1.len() - 1][1]).max().unwrap_or(0);
        TileIndex { ok: true, zooms: [(z, zi)].into(), ..Default::default() }
    }

    #[test]
    fn run_lengths() {
        assert_eq!(rl_from(vec![5, 3, 4, 9, 10, 1]), vec![[1, 1], [3, 5], [9, 10]]);
        assert_eq!(rl_and(&[[1, 10]], &[[3, 4], [8, 12]]), vec![[3, 4], [8, 10]]);
        assert_eq!(rl_sub(&[[1, 10]], &[[3, 4], [8, 12]]), vec![[1, 2], [5, 7]]);
        assert_eq!(rl_sub(&[[1, 3], [6, 8]], &[[0, 1], [7, 7]]), vec![[2, 3], [6, 6], [8, 8]]);
        assert_eq!(rl_sub(&[[1, 3]], &[]), vec![[1, 3]]);
        assert_eq!(rl_len(&[[1, 3], [5, 5]]), 4);
    }

    #[test]
    fn compare_and_missing_agree() {
        let src = idx(18, &[(100, &[[10, 19]]), (101, &[[10, 19]])]);
        let dst = idx(18, &[(100, &[[10, 14]]), (102, &[[0, 0]])]);
        let c = &compare(&src, Some(&dst), &Region::All)[0];
        assert_eq!((c.source, c.target, c.both, c.missing, c.extra), (20, 6, 5, 15, 1));
        assert_eq!(c.missing_bytes, 1500);
        let paths = missing_paths(&src, Some(&dst), &[], &Region::All);
        assert_eq!(paths.len() as u64, c.missing);
        assert!(paths.contains(&"18/100/15.png".to_string()) && !paths.contains(&"18/100/14.png".to_string()));
    }

    #[test]
    fn a_route_corridor_is_continuous() {
        let z = 18;
        let (x, y) = (lon2tile(51.5, z), lat2tile(33.0, z));
        let a = [tile2lat(f64::from(y) + 0.5, z), tile2lon(f64::from(x) + 0.5, z)];
        let b = [tile2lat(f64::from(y) + 0.5, z), tile2lon(f64::from(x) + 10.5, z)];
        let reg = region_tiles(&Region::Route { points: vec![a, b], ring: 1 }, z).unwrap();
        assert_eq!(reg.len(), 13, "columns x-1 ..= x+11");
        assert!(reg.values().all(|r| r == &vec![[y - 1, y + 1]]));
        let src = idx(z, &[(x + 5, &[[y - 5, y + 5]])]);
        let c = &compare(&src, None, &Region::Route { points: vec![a, b], ring: 1 })[0];
        assert_eq!((c.wanted, c.source, c.missing, c.nowhere), (Some(39), 3, 3, Some(36)));
    }

    #[test]
    fn metadata_faults_and_derivation() {
        let mut i = idx(18, &[(100, &[[10, 19]])]);
        assert_eq!(meta_faults(&i)[0].code, "nometa");
        i.meta = Some(serde_json::json!({"minzoom": 16, "maxzoom": 19, "attribution": "x"}));
        let f = meta_faults(&i);
        assert_eq!(f, vec![MapFault { code: "ghost".into(), z: Some("16,17,19".into()), text: None }]);
        let m = derive_meta(&i).unwrap();
        assert_eq!((m["minzoom"].as_u64(), m["maxzoom"].as_u64(), m["attribution"].as_str()), (Some(18), Some(18), Some("x")));
        i.meta = Some(m);
        assert!(meta_faults(&i).is_empty());
        assert_eq!(config_faults(&i, Some(17), Some(18))[0].code, "cfg_missing");
        assert_eq!(config_faults(&i, Some(17), Some(18))[1].code, "cfg_meta");
    }

    #[test]
    fn long_legs_stay_continuous() {
        // 100 km and 1000 km legs at z18 (~127 m tiles at 33°): every column between the ends, each
        // a run of 2*ring+1 tiles, no gap
        for km in [100.0, 1000.0] {
            let z = 18;
            let a = [33.0, 51.0];
            let b = [33.0 + km / 111.32 * 0.6, 51.0 + km / 111.32 * 0.8 / 33f64.to_radians().cos()];
            let reg = region_tiles(&Region::Route { points: vec![a, b], ring: 2 }, z).unwrap();
            let (x0, x1) = (lon2tile(a[1], z), lon2tile(b[1], z));
            assert_eq!(reg.len() as u32, x1 - x0 + 5, "{km} km: every column");
            assert!(reg.values().all(|r| r.len() == 1 && r[0][1] - r[0][0] >= 4), "{km} km: one unbroken run per column");
            let mut prev: Option<[u32; 2]> = None;
            for r in reg.values() {
                if let Some(p) = prev {
                    assert!(r[0][0] <= p[1] + 1 && p[0] <= r[0][1] + 1, "{km} km: neighbouring columns touch");
                }
                prev = Some(r[0]);
            }
        }
    }

    #[test]
    fn basir_reads_metadata_like_this() {
        assert_eq!(basir_meta_int(r#"{"minzoom": 18, "maxzoom":19}"#, "minzoom"), 18);
        assert_eq!(basir_meta_int(r#"{"minzoom": 18, "maxzoom":19}"#, "maxzoom"), 19);
        assert_eq!(basir_meta_int(r#"{"minzoom": "18"}"#, "minzoom"), -1, "a quoted number is no number to stoi");
        assert_eq!(basir_meta_int(r#"{"tilesize": "256"}"#, "tilesize"), -1);
        assert_eq!(basir_meta_int(r#"{"note": ""minzoom": 3", "minzoom": 18}"#, "minzoom"), 3, "the first occurrence wins");
        assert_eq!(basir_meta_int(r#"{"maxzoom":-1}"#, "maxzoom"), -1);
        assert_eq!(basir_meta_int("{}", "minzoom"), -1);
    }

    fn verified(meta: &str, cfg: Option<CfgZoom>) -> Verification {
        let mut t = idx(18, &[(100, &[[10, 19]]), (101, &[[10, 19]])]);
        t.meta_raw = Some(meta.to_string());
        t.meta = serde_json::from_str(meta).ok();
        let s = idx(18, &[(100, &[[10, 19]]), (101, &[[10, 19]])]);
        verify_target(&s, &t, &Region::All, &[18], cfg.as_ref(), &BTreeSet::new())
    }

    #[test]
    fn verification_of_metadata_and_config() {
        let t = idx(18, &[(100, &[[10, 19]]), (101, &[[10, 19]])]);
        let good = derive_meta(&t).unwrap().to_string();
        let flight = CfgZoom { min_zoom: Some(18), max_zoom: Some(18), default_zoom: Some(18) };
        let v = verified(&good, Some(flight));
        assert!(v.ok, "{v:?}");
        assert_eq!((v.basir_zoom, v.basir_default, v.meta_tilesize), (Some([18, 18]), Some(18), Some(256)));
        assert_eq!((v.wanted, v.present, v.missing), (20, 20, 0));
        let codes = |v: &Verification| v.problems.iter().map(|p| p.code.clone()).collect::<Vec<_>>();
        assert_eq!(codes(&verified("{not json", None)), vec!["meta_unreadable"]);
        let with = |k: &str, val: serde_json::Value| {
            let mut m: serde_json::Value = serde_json::from_str(&good).unwrap();
            m[k] = val;
            m.to_string()
        };
        assert_eq!(codes(&verified(&with("minzoom", serde_json::json!("18")), None)), vec!["meta_not_int"]);
        assert_eq!(codes(&verified(&with("minzoom", serde_json::json!(16)), None)), vec!["meta_range"]);
        // a nested "maxzoom" (TileJSON vector_layers) before the real one: BASIR reads the first
        let first = format!("{{\"vector_layers\": [{{\"id\": \"x\", \"maxzoom\": 12}}], {}", &good[1..]);
        assert!(codes(&verified(&first, None)).contains(&"meta_basir_reads".to_string()), "{first}");
        assert_eq!(codes(&verified(&with("bounds", serde_json::json!("0,0,1,1")), None)), vec!["meta_bounds"]);
        assert_eq!(verified(&with("tilesize", serde_json::json!("256")), None).warnings[0].code, "meta_tilesize");
        // the config: a range that misses metadata.json, and one that leaves out zoom 18
        let v = verified(&good, Some(CfgZoom { min_zoom: Some(19), max_zoom: Some(19), default_zoom: Some(19) }));
        assert_eq!(codes(&v), vec!["cfg_meta_disjoint"], "BASIR falls back to metadata's 18..18 and says so in its log only");
        // a config that keeps BASIR off zoom 18: 17..17 on a tree with 17 and 18
        let mut two = idx(18, &[(100, &[[10, 19]]), (101, &[[10, 19]])]);
        two.zooms.insert(17, idx(17, &[(50, &[[5, 9]])]).zooms[&17].clone());
        two.meta = derive_meta(&two);
        two.meta_raw = two.meta.as_ref().map(|m| m.to_string());
        let v = verify_target(&two, &two, &Region::All, &[18], Some(&CfgZoom { min_zoom: Some(17), max_zoom: Some(17), default_zoom: Some(18) }), &BTreeSet::new());
        assert_eq!((codes(&v), v.basir_zoom, v.basir_default), (vec!["basir_ignores".to_string()], Some([17, 17]), Some(17)));
        // ... and one BASIR's folder fallback rescues (config 19..20 on an 18-only tree reads 18)
        let v = verified(&with("maxzoom", serde_json::json!(19)), Some(CfgZoom { min_zoom: Some(19), max_zoom: Some(20), default_zoom: Some(19) }));
        assert_eq!((codes(&v), v.basir_zoom), (vec!["meta_range".to_string()], Some([18, 18])));
        // a tile missing on the target, once because the source's file was bad
        let s = idx(18, &[(100, &[[10, 20]])]);
        let mut t2 = idx(18, &[(100, &[[10, 19]])]);
        t2.meta = derive_meta(&t2);
        t2.meta_raw = t2.meta.as_ref().map(|m| m.to_string());
        let v = verify_target(&s, &t2, &Region::All, &[18], None, &BTreeSet::new());
        assert_eq!((codes(&v), v.missing), (vec!["incomplete".to_string()], 1));
        let v = verify_target(&s, &t2, &Region::All, &[18], None, &["18/100/20.png".to_string()].into());
        assert!(v.ok && v.missing_bad_source == 1 && v.warnings.iter().any(|w| w.code == "bad_source"), "{v:?}");
    }

    /// The Rust scan must give exactly the index the board's Python scan gives.
    // compares with the board script run by python3, as on a board
    #[cfg(unix)]
    #[test]
    fn local_scan_matches_the_python_scan() {
        let dir = std::env::temp_dir().join(format!("maps_scan_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (z, x, y, ext, len) in [(18, 5, 7, "png", 10), (18, 5, 8, "png", 12), (18, 5, 10, "png", 1), (18, 9, 1, "PNG", 3), (17, 2, 3, "jpg", 4)] {
            let d = dir.join(format!("{z}/{x}"));
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join(format!("{y}.{ext}")), vec![0u8; len]).unwrap();
        }
        std::fs::write(dir.join("18/5/notes.txt"), b"x").unwrap();
        std::fs::write(dir.join("metadata.json"), br#"{"minzoom": 18, "maxzoom": 18}"#).unwrap();
        let rust = scan_local(&dir, &|_, _| {});
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../probe/basir_maps.py");
        let out = std::process::Command::new("python3").arg(script).arg("--inventory").arg(&dir).output();
        let _ = std::fs::remove_dir_all(&dir);
        let Ok(out) = out else { return };
        let inv: Inventory = serde_json::from_slice(&out.stdout).expect("inventory json");
        let py = inv.index;
        assert_eq!(rust.n, py.n);
        assert_eq!(rust.bytes, py.bytes);
        assert_eq!(rust.zooms, py.zooms);
        assert_eq!(rust.meta, py.meta);
        assert_eq!(rust.meta_raw, py.meta_raw);
        assert_eq!(meta_faults(&rust), inv.meta_faults);
        assert_eq!(derive_meta(&rust).map(|m| m["maxzoom"].clone()), inv.derived_meta.map(|m| m["maxzoom"].clone()));
    }
}
