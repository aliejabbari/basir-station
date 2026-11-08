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
    /// A polygon: rings of [lat, lon] (the first the outline, the others holes, filled even-odd, so
    /// a hole is simply a ring inside another), edges straight on the map (Web Mercator, as drawn),
    /// grown by `buffer_km` on every side. A tile belongs to it when its square meets the area.
    Polygon {
        rings: Vec<Vec<[f64; 2]>>,
        #[serde(default)]
        buffer_km: f64,
    },
    /// Everything within `km` of a path of [lat, lon] points (a drawn or planned route).
    Corridor { points: Vec<[f64; 2]>, km: f64 },
    /// The union of several regions (a selection made of several shapes; a multi-polygon).
    Multi { parts: Vec<Region> },
}

// ───────────────────────────── polygons ─────────────────────────────

/// The Earth's equator in metres (Web Mercator's sphere).
const EQUATOR_M: f64 = 40_075_016.685_578_5;
/// Mercator's latitude limit.
const MAX_LAT: f64 = 85.051_128_779_806_59;

/// A coordinate within a millionth of a tile of a tile edge (0.1 mm at z18) is on the edge: a
/// vertex placed exactly on a boundary, or read back from a file with a dozen decimals, must not
/// spill into the neighbouring tile by rounding.
fn snap(v: f64) -> f64 {
    let r = v.round();
    if (v - r).abs() < 1e-6 {
        r
    } else {
        v
    }
}

/// [lat, lon] in degrees -> fractional tile coordinates (x east, y south) at zoom z.
pub fn tile_xy(p: [f64; 2], z: u32) -> (f64, f64) {
    let n = f64::from(1u32 << z);
    let r = p[0].clamp(-MAX_LAT, MAX_LAT).to_radians();
    let x = (p[1] + 180.0) / 360.0 * n;
    let y = (1.0 - (r.tan() + 1.0 / r.cos()).ln() / std::f64::consts::PI) / 2.0 * n;
    (snap(x), snap(y))
}

/// `km` on the ground in tiles at zoom z and latitude `lat` (Mercator is conformal: the same in x and y).
pub fn km_in_tiles(km: f64, lat: f64, z: u32) -> f64 {
    km * 1000.0 * f64::from(1u32 << z) / (EQUATOR_M * lat.clamp(-MAX_LAT, MAX_LAT).to_radians().cos())
}

#[derive(Debug, Clone, Copy)]
struct Edge {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
}

impl Edge {
    fn y_at(&self, x: f64) -> f64 {
        if x <= self.x0 {
            self.y0
        } else if x >= self.x1 {
            self.y1
        } else {
            self.y0 + (self.y1 - self.y0) * (x - self.x0) / (self.x1 - self.x0)
        }
    }
}

fn push_run(out: &mut Runs, lo: u32, hi: u32) {
    match out.last_mut() {
        Some(l) if lo <= l[1].saturating_add(1) => l[1] = l[1].max(hi),
        _ => out.push([lo, hi]),
    }
}

/// Sort and merge the runs of every column (touching runs become one).
fn normalise(raw: BTreeMap<u32, Runs>) -> BTreeMap<u32, Runs> {
    raw.into_iter()
        .filter_map(|(x, mut rs)| {
            rs.sort_unstable();
            let mut out: Runs = Vec::with_capacity(rs.len());
            for r in rs {
                push_run(&mut out, r[0], r[1]);
            }
            (!out.is_empty()).then_some((x, out))
        })
        .collect()
}

/// Column -> runs of the tiles whose (open) square meets the even-odd fill of `rings`, given in
/// tile coordinates of a 2^z grid (`n` = 2^z). Exact: per column, the strip `x < X < x+1` is cut
/// with every edge that enters it (each gives the y-range it covers inside the strip), and the gaps
/// between those ranges are inside or outside as a whole (no edge crosses them), which one parity
/// test on the strip's centre line decides. Concave outlines, holes, rings that touch themselves
/// and overlapping rings (even-odd) all come out of the same two rules; the cost is the number of
/// edge-column pairs, and the result is run-length from the start.
pub fn raster_rings(rings: &[Vec<(f64, f64)>], n: u32) -> BTreeMap<u32, Runs> {
    let mut edges: Vec<Edge> = Vec::new();
    for ring in rings {
        let mut pts: Vec<(f64, f64)> = ring.iter().copied().filter(|p| p.0.is_finite() && p.1.is_finite()).collect();
        if pts.len() > 1 && pts.first() == pts.last() {
            pts.pop();
        }
        if pts.len() < 2 {
            continue;
        }
        for i in 0..pts.len() {
            let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
            if a == b {
                continue;
            }
            edges.push(if a.0 <= b.0 { Edge { x0: a.0, y0: a.1, x1: b.0, y1: b.1 } } else { Edge { x0: b.0, y0: b.1, x1: a.0, y1: a.1 } });
        }
    }
    let mut out = BTreeMap::new();
    if edges.is_empty() || n == 0 {
        return out;
    }
    edges.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    let nf = f64::from(n);
    let xmin = edges[0].x0;
    let xmax = edges.iter().map(|e| e.x1).fold(f64::MIN, f64::max);
    if xmax <= 0.0 || xmin >= nf {
        return out;
    }
    let c0 = xmin.floor().max(0.0) as u32;
    let c1 = ((xmax.ceil() as i64 - 1).clamp(0, i64::from(n) - 1)) as u32;
    let mut next = 0usize;
    let mut active: Vec<Edge> = Vec::new();
    let mut ivs: Vec<(f64, f64)> = Vec::new();
    let mut cross: Vec<f64> = Vec::new();
    let mut merged: Vec<(f64, f64)> = Vec::new();
    for c in c0..=c1 {
        let lo = f64::from(c);
        let hi = lo + 1.0;
        let xm = lo + 0.5;
        while next < edges.len() && edges[next].x0 < hi {
            active.push(edges[next]);
            next += 1;
        }
        active.retain(|e| e.x1 > lo);
        if active.is_empty() {
            continue;
        }
        ivs.clear();
        cross.clear();
        for e in &active {
            if e.x0 == e.x1 {
                // vertical, strictly inside the open strip
                ivs.push((e.y0.min(e.y1), e.y0.max(e.y1)));
            } else {
                let (ya, yb) = (e.y_at(e.x0.max(lo)), e.y_at(e.x1.min(hi)));
                ivs.push((ya.min(yb), ya.max(yb)));
            }
            if e.x0 <= xm && xm < e.x1 {
                cross.push(e.y_at(xm));
            }
        }
        ivs.sort_by(|a, b| a.0.total_cmp(&b.0));
        cross.sort_by(f64::total_cmp);
        merged.clear();
        for &(a, b) in &ivs {
            match merged.last_mut() {
                Some(m) if a <= m.1 => m.1 = m.1.max(b),
                _ => merged.push((a, b)),
            }
        }
        // the gaps between boundary ranges: inside or outside as a whole
        let mut spans: Vec<(f64, f64)> = Vec::with_capacity(merged.len());
        for (i, &(a, b)) in merged.iter().enumerate() {
            if i > 0 {
                let prev = merged[i - 1].1;
                let ym = (prev + a) / 2.0;
                if cross.partition_point(|&y| y < ym) % 2 == 1 {
                    if let Some(s) = spans.last_mut() {
                        s.1 = b;
                        continue;
                    }
                }
            }
            spans.push((a, b));
        }
        let mut runs: Runs = Vec::new();
        for (a, b) in spans {
            let (t0, t1) = if b > a {
                (a.floor(), b.ceil() - 1.0)
            } else if a.fract() != 0.0 {
                (a.floor(), a.floor())
            } else {
                continue;
            };
            let (t0, t1) = (t0.max(0.0), t1.min(nf - 1.0));
            if t0 > t1 {
                continue;
            }
            push_run(&mut runs, t0 as u32, t1 as u32);
        }
        if !runs.is_empty() {
            out.insert(c, runs);
        }
    }
    out
}

/// Convex hull (monotone chain).
fn hull(mut p: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    p.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    p.dedup();
    if p.len() < 3 {
        return p;
    }
    let cross = |o: (f64, f64), a: (f64, f64), b: (f64, f64)| (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0);
    let mut lower: Vec<(f64, f64)> = Vec::new();
    for &q in &p {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], q) <= 0.0 {
            lower.pop();
        }
        lower.push(q);
    }
    let mut upper: Vec<(f64, f64)> = Vec::new();
    for &q in p.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], q) <= 0.0 {
            upper.pop();
        }
        upper.push(q);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

/// Sides of the polygon that stands in for a circle (circumscribed: never smaller than the circle).
const DISK_SIDES: usize = 24;

fn disk(c: (f64, f64), r: f64) -> Vec<(f64, f64)> {
    let rr = r / (std::f64::consts::PI / DISK_SIDES as f64).cos();
    (0..DISK_SIDES)
        .map(|i| {
            let a = (i as f64 + 0.5) * std::f64::consts::TAU / DISK_SIDES as f64;
            (c.0 + rr * a.cos(), c.1 + rr * a.sin())
        })
        .collect()
}

/// Everything within `km` of the segments of a path (tile coordinates with their latitudes): one
/// capsule (the hull of two disks) per segment, a disk for a lone point.
fn capsules(raw: &mut BTreeMap<u32, Runs>, pts: &[((f64, f64), f64)], km: f64, z: u32, closed: bool) {
    let n = 1u32 << z;
    let mut add = |poly: Vec<(f64, f64)>| {
        for (x, rs) in raster_rings(&[poly], n) {
            raw.entry(x).or_default().extend(rs);
        }
    };
    if pts.len() == 1 {
        add(disk(pts[0].0, km_in_tiles(km, pts[0].1, z)));
        return;
    }
    let m = if closed { pts.len() } else { pts.len() - 1 };
    for i in 0..m {
        let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
        let r = km_in_tiles(km, a.1, z).max(km_in_tiles(km, b.1, z));
        let mut p = disk(a.0, r);
        p.extend(disk(b.0, r));
        add(hull(p));
    }
}

fn polygon_tiles(rings: &[Vec<[f64; 2]>], buffer_km: f64, z: u32) -> BTreeMap<u32, Runs> {
    let tr: Vec<Vec<(f64, f64)>> = rings.iter().map(|r| r.iter().map(|p| tile_xy(*p, z)).collect()).collect();
    let mut raw = raster_rings(&tr, 1u32 << z);
    if buffer_km > 0.0 {
        for ring in rings {
            let mut pts: Vec<((f64, f64), f64)> = ring.iter().map(|p| (tile_xy(*p, z), p[0])).collect();
            if pts.len() > 1 && pts.first().map(|p| p.0) == pts.last().map(|p| p.0) {
                pts.pop();
            }
            if !pts.is_empty() {
                capsules(&mut raw, &pts, buffer_km, z, true);
            }
        }
    }
    normalise(raw)
}

fn corridor_tiles(points: &[[f64; 2]], km: f64, z: u32) -> BTreeMap<u32, Runs> {
    let pts: Vec<((f64, f64), f64)> = points.iter().map(|p| (tile_xy(*p, z), p[0])).collect();
    let mut raw = BTreeMap::new();
    if !pts.is_empty() {
        capsules(&mut raw, &pts, km.max(0.0), z, false);
    }
    normalise(raw)
}

/// Column -> runs of the tiles a region holds at zoom z (None = no limit).
pub fn region_tiles(region: &Region, z: u32) -> Option<BTreeMap<u32, Runs>> {
    match region {
        Region::All => None,
        Region::Polygon { rings, buffer_km } => Some(polygon_tiles(rings, *buffer_km, z)),
        Region::Corridor { points, km } => Some(corridor_tiles(points, *km, z)),
        Region::Multi { parts } => {
            let mut raw: BTreeMap<u32, Runs> = BTreeMap::new();
            for p in parts {
                for (x, rs) in region_tiles(p, z)? {
                    raw.entry(x).or_default().extend(rs);
                }
            }
            Some(normalise(raw))
        }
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

/// The tiles of a region at zoom z that none of `copies` holds (None for the whole map, which has no
/// edge to be short of).
pub fn holes(region: &Region, z: u32, copies: &[&TileIndex]) -> Option<BTreeMap<u32, Runs>> {
    let mut left = region_tiles(region, z)?;
    for c in copies {
        if let Some(zi) = c.zooms.get(&z) {
            left = sub_cols(&left, &zi.cols);
        }
    }
    Some(left)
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
    extent_at(idx, None)
}

/// West, south, east, north over the given zooms (all when None).
pub fn extent_at(idx: &TileIndex, zooms: Option<&[u32]>) -> Option<[f64; 4]> {
    let mut e: Option<[f64; 4]> = None;
    for (z, zi) in &idx.zooms {
        if zi.cols.is_empty() || zooms.is_some_and(|zs| !zs.contains(z)) {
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
    derive_meta_for(idx, None)
}

/// As `derive_meta`, or, with `only`, for exactly those levels: minzoom/maxzoom are the lowest and
/// highest of them (BASIR then ignores the levels outside) and bounds cover their tiles.
pub fn derive_meta_for(idx: &TileIndex, only: Option<&[u32]>) -> Option<Value> {
    let present: Vec<u32> = idx.zooms.iter().filter(|(_, z)| z.n > 0).map(|(z, _)| *z).collect();
    let (lo, hi) = match only.filter(|o| !o.is_empty()) {
        Some(o) => (*o.iter().min()?, *o.iter().max()?),
        None => (*present.first()?, *present.last()?),
    };
    let mut m: Map<String, Value> = idx.meta.as_ref().and_then(|v| v.as_object().cloned()).unwrap_or_default();
    let fmt_z = present.iter().find(|z| (lo..=hi).contains(*z)).or(present.first()).copied()?;
    let fmt = idx.zooms[&fmt_z].ext.trim_start_matches('.').to_string();
    for (k, v) in [("name", "merged-map"), ("format", fmt.as_str()), ("profile", "mercator"), ("scheme", "xyz"), ("type", "overlay")] {
        m.entry(k.to_string()).or_insert_with(|| Value::String(v.to_string()));
    }
    // an integer: BASIR reads the number after `"tilesize":`, and a quoted "256" reads as none
    m.insert("tilesize".into(), Value::from(crate::tilecheck::TILE));
    m.insert("minzoom".into(), Value::from(lo));
    m.insert("maxzoom".into(), Value::from(hi));
    let range: Vec<u32> = (lo..=hi).collect();
    if let Some([w, s, e, n]) = extent_at(idx, only.map(|_| range.as_slice())).or_else(|| extent(idx)) {
        m.insert("bounds".into(), Value::String(format!("{w:.14},{s:.14},{e:.14},{n:.14}")));
        m.insert("center".into(), Value::String(format!("{:.14},{:.14}", (w + e) / 2.0, (s + n) / 2.0)));
    }
    let note = if only.is_some() {
        "minzoom/maxzoom set to the levels chosen in BASIR Station; bounds derived from their tiles on this unit"
    } else {
        "minzoom/maxzoom/bounds derived from the tiles present on this unit by BASIR Station"
    };
    m.insert("derived_note".into(), Value::String(note.into()));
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
    /// `[classical] enabled = true` with `mosaic_source = tiles`: the classical stage reads the
    /// zoom-18 tiles and switches itself off (hil_runner: "Classical localizer: DISABLED") unless 18
    /// is inside the loader's zoom range and the tiles are 256 px.
    pub classical_tiles: Option<bool>,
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
    verify_target_with(source, target, region, zooms, cfg, bad_source, None)
}

/// `verify_target`, for a metadata.json limited to the chosen levels (`meta_only`): minzoom/maxzoom
/// must then be their lowest and highest, tiles of other levels on the target are a warning
/// (`hidden`: BASIR ignores them, which is what was asked), and so is a chosen set with gaps
/// (`gap`). With the config, the classical stage's needs are checked too (`classical_off`: zoom 18
/// is outside BASIR's range, so the stage switches itself off; `classical_no_z18`: in range, but
/// the region has no zoom-18 tiles on the target).
pub fn verify_target_with(source: &TileIndex, target: &TileIndex, region: &Region, zooms: &[u32], cfg: Option<&CfgZoom>, bad_source: &BTreeSet<String>, meta_only: Option<&[u32]>) -> Verification {
    let meta_only = meta_only.filter(|m| !m.is_empty());
    let mut v = Verification { zooms: target.zooms.iter().filter(|(_, z)| z.n > 0).map(|(z, _)| *z).collect(), ..Default::default() };
    let copied: Vec<u32> = if zooms.is_empty() { source.zooms.keys().copied().collect() } else { zooms.to_vec() };
    // metadata.json
    match (&target.meta, &target.meta_raw) {
        (None, _) => v.problems.push(fault("meta_unreadable", None, Some(target.meta_error.clone()))),
        (Some(m), raw) => {
            let raw = raw.as_deref().unwrap_or("");
            let (lo, hi) = match meta_only {
                Some(o) => (o.iter().min().map(|z| i64::from(*z)), o.iter().max().map(|z| i64::from(*z))),
                None => (v.zooms.first().map(|z| i64::from(*z)), v.zooms.last().map(|z| i64::from(*z))),
            };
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
                    v.warnings.push(fault(if meta_only.is_some() { "gap" } else { "ghost" }, Some(zlist(ghost)), None));
                }
                if meta_only.is_some() {
                    let hidden: Vec<u32> = v.zooms.iter().copied().filter(|z| i64::from(*z) < lo || i64::from(*z) > hi).collect();
                    if !hidden.is_empty() {
                        v.warnings.push(fault("hidden", Some(zlist(hidden)), Some(format!("{lo}-{hi}"))));
                    }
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
        if cfg.classical_tiles == Some(true) {
            if lo > 18 || hi < 18 {
                v.warnings.push(fault("classical_off", None, Some(format!("{lo}-{hi}"))));
            } else if !region_has(target, region, 18) {
                v.warnings.push(fault("classical_no_z18", None, None));
            }
        }
    }
    v.ok = v.problems.is_empty();
    v
}

/// The index holds tiles of zoom z inside the region.
fn region_has(idx: &TileIndex, region: &Region, z: u32) -> bool {
    idx.zooms.get(&z).map(|zi| !clip_cols(&zi.cols, region_tiles(region, z).as_ref()).is_empty()).unwrap_or(false)
}

/// What a copy of `chosen` levels will mean for BASIR, before it runs. `target_levels` are the
/// levels on the target now; `meta_only`: metadata.json will name only the chosen range; `z18`:
/// the target will hold zoom-18 tiles in the region afterwards. Codes:
///  - `gap` (z): the chosen levels leave levels out between them; with `meta_only` BASIR's range
///    then includes levels with no tiles for this area;
///  - `cfg_outside` (z, text lo-hi): chosen levels outside the config's [map] min_zoom..max_zoom,
///    which BASIR will not load;
///  - `cfg_default` (z): default_zoom is outside the range BASIR will load (it is clamped);
///  - `hidden` (z): levels on the target that metadata.json will leave out (BASIR ignores them);
///  - `classical_off` (text lo-hi): the classical stage needs zoom 18 inside BASIR's range and
///    will switch itself off;
///  - `classical_no_z18`: zoom 18 is in range but the area will have no zoom-18 tiles.
pub fn zoom_plan_faults(chosen: &[u32], target_levels: &[u32], cfg: Option<&CfgZoom>, meta_only: bool, z18: bool) -> Vec<MapFault> {
    let mut out = Vec::new();
    let mut ch: Vec<u32> = chosen.to_vec();
    ch.sort_unstable();
    ch.dedup();
    let (Some(&clo), Some(&chi)) = (ch.first(), ch.last()) else { return out };
    let gaps: Vec<u32> = (clo..=chi).filter(|z| !ch.contains(z)).collect();
    if !gaps.is_empty() {
        out.push(fault("gap", Some(zlist(gaps)), None));
    }
    // the levels metadata.json will name after the copy
    let mut after: Vec<u32> = target_levels.iter().copied().chain(ch.iter().copied()).collect();
    after.sort_unstable();
    after.dedup();
    let (mlo, mhi) = if meta_only { (clo, chi) } else { (after[0], after[after.len() - 1]) };
    if meta_only {
        let hidden: Vec<u32> = target_levels.iter().copied().filter(|z| *z < clo || *z > chi).collect();
        if !hidden.is_empty() {
            out.push(fault("hidden", Some(zlist(hidden)), Some(format!("{clo}-{chi}"))));
        }
    }
    let Some(cfg) = cfg else { return out };
    let (cmin, cmax) = (cfg.min_zoom.unwrap_or(0), cfg.max_zoom.unwrap_or(23));
    let outside: Vec<u32> = ch.iter().copied().filter(|z| *z < cmin || *z > cmax).collect();
    if !outside.is_empty() {
        out.push(fault("cfg_outside", Some(zlist(outside)), Some(format!("{cmin}-{cmax}"))));
    }
    // BASIR's range: the config narrowed by metadata.json (metadata's own when they miss each other)
    let (mut lo, mut hi) = (cmin.max(mlo), cmax.min(mhi));
    if lo > hi {
        (lo, hi) = (mlo, mhi);
    }
    let d = cfg.default_zoom.unwrap_or(20);
    if d < lo || d > hi {
        out.push(fault("cfg_default", Some(d.to_string()), Some(format!("{lo}-{hi}"))));
    }
    if cfg.classical_tiles == Some(true) {
        if lo > 18 || hi < 18 {
            out.push(fault("classical_off", None, Some(format!("{lo}-{hi}"))));
        } else if !z18 {
            out.push(fault("classical_no_z18", None, None));
        }
    }
    out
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
    scan_local_cached(root, &ColCache::default(), progress).0
}

/// One column as last scanned: its folder's mtime, its tiles and their bytes.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CachedCol {
    pub mtime_ns: u64,
    pub runs: Runs,
    pub bytes: u64,
    pub exts: BTreeMap<String, u64>,
}

/// What a folder on this computer held, column by column (`map_index.cached_scan` keeps the same on
/// a board). A rescan still lists every column, so a tile added or removed is always seen even on
/// a disk whose folder times do not change (FAT, exFAT); only the per-file stat is skipped for a
/// column whose mtime and tile names are what they were, which is most of the time of a scan.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ColCache {
    pub format: u32,
    pub root: String,
    pub cols: BTreeMap<u32, BTreeMap<u32, CachedCol>>,
}

fn mtime_ns(m: &std::fs::Metadata) -> u64 {
    m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos() as u64).unwrap_or(0)
}

/// `scan_local`, reusing the sizes of the columns `cache` still describes. Returns the index and
/// the cache for next time; `.1 == cache` when nothing changed. Progress is (columns done, total).
pub fn scan_local_cached(root: &Path, cache: &ColCache, progress: &dyn Fn(u64, u64)) -> (TileIndex, ColCache) {
    let mut idx = TileIndex { root: root.display().to_string(), format: FORMAT, ..Default::default() };
    let mut fresh = ColCache { format: FORMAT, root: idx.root.clone(), cols: BTreeMap::new() };
    let usable = cache.format == FORMAT && cache.root == idx.root;
    let Ok(rd) = std::fs::read_dir(root) else {
        idx.error = format!("not a directory: {}", root.display());
        return (idx, fresh);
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
    progress(0, cols_total);
    let mut done = 0u64;
    for (z, xs) in xs_by_z {
        let mut zi = ZoomIndex::default();
        let mut exts: BTreeMap<String, u64> = BTreeMap::new();
        let (mut y0, mut y1) = (u32::MAX, 0u32);
        let old = usable.then(|| cache.cols.get(&z)).flatten();
        let mut zc: BTreeMap<u32, CachedCol> = BTreeMap::new();
        for x in xs {
            let dir = root.join(z.to_string()).join(x.to_string());
            let mt = std::fs::metadata(&dir).map(|m| mtime_ns(&m)).unwrap_or(0);
            let mut files: Vec<(u32, String, std::fs::DirEntry)> = Vec::new();
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    let Some((stem, ext)) = name.rsplit_once('.') else { continue };
                    let ext = format!(".{}", ext.to_ascii_lowercase());
                    if !TILE_EXT.contains(&ext.as_str()) {
                        continue;
                    }
                    let Some(y) = num(stem) else { continue };
                    files.push((y, ext, e));
                }
            }
            let mut cexts: BTreeMap<String, u64> = BTreeMap::new();
            for (_, ext, _) in &files {
                *cexts.entry(ext.clone()).or_default() += 1;
            }
            let runs = rl_from(files.iter().map(|f| f.0).collect());
            let nbytes = match old.and_then(|o| o.get(&x)) {
                Some(c) if c.mtime_ns == mt && mt != 0 && c.runs == runs && c.exts == cexts => c.bytes,
                _ => files.iter().map(|(_, _, e)| e.metadata().map(|m| m.len()).unwrap_or(0)).sum(),
            };
            done += 1;
            if done % 128 == 0 {
                progress(done, cols_total);
            }
            if runs.is_empty() {
                continue;
            }
            for (k, v) in &cexts {
                *exts.entry(k.clone()).or_default() += v;
            }
            zc.insert(x, CachedCol { mtime_ns: mt, runs: runs.clone(), bytes: nbytes, exts: cexts });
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
        fresh.cols.insert(z, zc);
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
    (idx, fresh)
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

/// A folder that is a tile root: it holds a zoom folder (0..=23) holding a column folder holding
/// a tile (`<z>/<x>/<y>.png`). The first few entries of each level are enough to tell.
pub fn is_tile_root(d: &Path) -> bool {
    let nums = |p: &Path, dirs: bool| -> Vec<PathBuf> {
        std::fs::read_dir(p)
            .map(|rd| {
                rd.flatten()
                    .take(4096)
                    .filter(|e| e.file_type().map(|t| t.is_dir() == dirs).unwrap_or(false))
                    .filter(|e| num(&e.file_name().to_string_lossy()).is_some())
                    .map(|e| e.path())
                    .take(8)
                    .collect()
            })
            .unwrap_or_default()
    };
    let tile = |p: &Path| {
        std::fs::read_dir(p)
            .map(|rd| {
                rd.flatten().take(256).any(|e| {
                    let n = e.file_name().to_string_lossy().to_ascii_lowercase();
                    n.rsplit_once('.').is_some_and(|(stem, ext)| num(stem).is_some() && TILE_EXT.contains(&format!(".{ext}").as_str()))
                })
            })
            .unwrap_or(false)
    };
    nums(d, true)
        .iter()
        .filter(|z| z.file_name().and_then(|n| num(&n.to_string_lossy())).is_some_and(|z| z <= 23))
        .any(|z| nums(z, true).iter().take(4).any(|x| tile(x)))
}

/// The tile root a user picked, wherever in it the tiles are: the folder itself; its parent when
/// the user picked a zoom folder (`.../merged_all/18`); the project's layout under it
/// (`merged_all`, `map/Sattlite/merged_all`, ...); else the first tile root found up to four
/// levels down (a disk with `maps/isfahan/...`). Falls back to the folder itself.
pub fn find_tile_root(p: &Path) -> PathBuf {
    let picked_zoom = p.file_name().and_then(|n| num(&n.to_string_lossy())).is_some_and(|z| z <= 23);
    if picked_zoom {
        if let Some(parent) = p.parent() {
            if is_tile_root(parent) {
                return parent.to_path_buf();
            }
        }
    }
    if is_tile_root(p) {
        return p.to_path_buf();
    }
    for sub in ["merged_all", "Sattlite/merged_all", "map/Sattlite/merged_all", "data/map/Sattlite/merged_all", "moj/data/map/Sattlite/merged_all"] {
        let c = p.join(sub);
        if is_tile_root(&c) {
            return c;
        }
    }
    let mut level = vec![p.to_path_buf()];
    for _ in 0..4 {
        let mut next = Vec::new();
        for d in &level {
            let Ok(rd) = std::fs::read_dir(d) else { continue };
            let mut subs: Vec<PathBuf> = rd
                .flatten()
                .take(512)
                .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
                .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
                .filter(|e| num(&e.file_name().to_string_lossy()).is_none())
                .map(|e| e.path())
                .collect();
            subs.sort();
            for s in subs {
                if is_tile_root(&s) {
                    return s;
                }
                next.push(s);
            }
        }
        if next.len() > 4000 {
            break;
        }
        level = next;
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
        let flight = CfgZoom { min_zoom: Some(18), max_zoom: Some(18), default_zoom: Some(18), classical_tiles: None };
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
        let v = verified(&good, Some(CfgZoom { min_zoom: Some(19), max_zoom: Some(19), default_zoom: Some(19), classical_tiles: None }));
        assert_eq!(codes(&v), vec!["cfg_meta_disjoint"], "BASIR falls back to metadata's 18..18 and says so in its log only");
        // a config that keeps BASIR off zoom 18: 17..17 on a tree with 17 and 18
        let mut two = idx(18, &[(100, &[[10, 19]]), (101, &[[10, 19]])]);
        two.zooms.insert(17, idx(17, &[(50, &[[5, 9]])]).zooms[&17].clone());
        two.meta = derive_meta(&two);
        two.meta_raw = two.meta.as_ref().map(|m| m.to_string());
        let v = verify_target(&two, &two, &Region::All, &[18], Some(&CfgZoom { min_zoom: Some(17), max_zoom: Some(17), default_zoom: Some(18), classical_tiles: None }), &BTreeSet::new());
        assert_eq!((codes(&v), v.basir_zoom, v.basir_default), (vec!["basir_ignores".to_string()], Some([17, 17]), Some(17)));
        // ... and one BASIR's folder fallback rescues (config 19..20 on an 18-only tree reads 18)
        let v = verified(&with("maxzoom", serde_json::json!(19)), Some(CfgZoom { min_zoom: Some(19), max_zoom: Some(20), default_zoom: Some(19), classical_tiles: None }));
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

    // ─── polygons ───

    struct Rng(u64);
    impl Rng {
        fn f(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    /// The definition, tile by tile: the open square meets the even-odd fill when an edge passes
    /// through it, or (no edge in it) when its centre is inside.
    fn brute_tile(rings: &[Vec<(f64, f64)>], tx: f64, ty: f64) -> bool {
        let (x0, x1, y0, y1) = (tx, tx + 1.0, ty, ty + 1.0);
        let mut inside = false;
        let (cx, cy) = (tx + 0.5, ty + 0.5);
        for ring in rings {
            for i in 0..ring.len() {
                let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
                // Liang-Barsky against the closed square, then the clipped piece must reach inside
                let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                let (mut t0, mut t1) = (0.0f64, 1.0f64);
                let mut ok = true;
                for (p, q) in [(-dx, a.0 - x0), (dx, x1 - a.0), (-dy, a.1 - y0), (dy, y1 - a.1)] {
                    if p == 0.0 {
                        if q < 0.0 {
                            ok = false;
                        }
                    } else {
                        let r = q / p;
                        if p < 0.0 {
                            t0 = t0.max(r);
                        } else {
                            t1 = t1.min(r);
                        }
                    }
                }
                if ok && t1 - t0 > 1e-12 {
                    let tm = (t0 + t1) / 2.0;
                    let (mx, my) = (a.0 + dx * tm, a.1 + dy * tm);
                    if mx > x0 && mx < x1 && my > y0 && my < y1 {
                        return true;
                    }
                }
                if (a.0 > cx) != (b.0 > cx) && cy > a.1 + (b.1 - a.1) * (cx - a.0) / (b.0 - a.0) {
                    inside = !inside;
                }
            }
        }
        inside
    }

    fn brute(rings: &[Vec<(f64, f64)>]) -> BTreeMap<u32, Runs> {
        let all: Vec<(f64, f64)> = rings.iter().flatten().copied().collect();
        let (xa, xb) = all.iter().fold((f64::MAX, f64::MIN), |a, p| (a.0.min(p.0), a.1.max(p.0)));
        let (ya, yb) = all.iter().fold((f64::MAX, f64::MIN), |a, p| (a.0.min(p.1), a.1.max(p.1)));
        let mut out = BTreeMap::new();
        for x in (xa.floor() as u32)..=(xb.floor() as u32) {
            let ys: Vec<u32> = ((ya.floor() as u32)..=(yb.floor() as u32)).filter(|y| brute_tile(rings, f64::from(x), f64::from(*y))).collect();
            if !ys.is_empty() {
                out.insert(x, rl_from(ys));
            }
        }
        out
    }

    fn star(r: &mut Rng, c: (f64, f64), rmin: f64, rmax: f64, k: usize) -> Vec<(f64, f64)> {
        (0..k)
            .map(|i| {
                let a = (i as f64 + r.f() * 0.8) * std::f64::consts::TAU / k as f64;
                let d = rmin + (rmax - rmin) * r.f();
                (c.0 + d * a.cos(), c.1 + d * a.sin())
            })
            .collect()
    }

    #[test]
    fn polygon_raster_matches_the_definition_tile_by_tile() {
        let mut r = Rng(0x9E37_79B9_7F4A_7C15);
        let n = 1u32 << 18;
        for case in 0..300 {
            let c = (1000.0 + r.f() * 50.0, 2000.0 + r.f() * 50.0);
            let rings: Vec<Vec<(f64, f64)>> = match case % 5 {
                // concave stars
                0 | 1 => vec![star(&mut r, c, 2.0, 25.0, 5 + case % 23)],
                // with a hole, and with two
                2 => vec![star(&mut r, c, 14.0, 25.0, 9), star(&mut r, c, 2.0, 9.0, 7)],
                3 => vec![star(&mut r, c, 18.0, 30.0, 12), star(&mut r, (c.0 - 7.0, c.1), 1.0, 5.0, 5), star(&mut r, (c.0 + 8.0, c.1 + 3.0), 1.0, 5.0, 6)],
                // anything: self-crossing outlines and overlapping rings, filled even-odd
                _ => (0..1 + case % 3).map(|_| (0..3 + case % 9).map(|_| (c.0 + r.f() * 30.0, c.1 + r.f() * 30.0)).collect()).collect(),
            };
            assert_eq!(raster_rings(&rings, n), brute(&rings), "case {case}: {rings:?}");
        }
    }

    #[test]
    fn polygons_on_tile_edges_and_touching_themselves() {
        let n = 1u32 << 18;
        // a square exactly on tile edges holds exactly its tiles, not the neighbours
        let sq = vec![vec![(10.0, 20.0), (15.0, 20.0), (15.0, 23.0), (10.0, 23.0)]];
        let got = raster_rings(&sq, n);
        assert_eq!(got.len(), 5);
        assert!(got.iter().all(|(x, r)| (10..15).contains(x) && r == &vec![[20, 22]]), "{got:?}");
        assert_eq!(got, brute(&sq));
        // a frame (outline + hole on tile edges): the hole's tiles are out
        let frame = vec![sq[0].clone(), vec![(11.0, 21.0), (14.0, 21.0), (14.0, 22.0), (11.0, 22.0)]];
        let f = raster_rings(&frame, n);
        assert_eq!(f[&12], vec![[20, 20], [22, 22]]);
        assert_eq!(f[&10], vec![[20, 22]]);
        assert_eq!(f, brute(&frame));
        // two triangles touching at one vertex, as one ring (self-touching)
        let bow = vec![vec![(0.5, 0.5), (4.5, 0.7), (2.5, 2.5), (4.3, 4.6), (0.6, 4.4), (2.5, 2.5)]];
        assert_eq!(raster_rings(&bow, n), brute(&bow));
        // a hole touching the outline from inside
        let touch = vec![vec![(0.2, 0.2), (8.7, 0.2), (8.7, 8.7), (0.2, 8.7)], vec![(0.2, 4.5), (4.4, 2.2), (4.4, 6.6)]];
        assert_eq!(raster_rings(&touch, n), brute(&touch));
        // and through the lat/lon conversion: snapped corners of real tiles hold exactly those tiles
        let z = 18;
        let rings = vec![vec![[tile2lat(105_600.0, z), tile2lon(167_650.0, z)], [tile2lat(105_600.0, z), tile2lon(167_660.0, z)], [tile2lat(105_610.0, z), tile2lon(167_660.0, z)], [tile2lat(105_610.0, z), tile2lon(167_650.0, z)]]];
        let t = region_tiles(&Region::Polygon { rings, buffer_km: 0.0 }, z).unwrap();
        assert_eq!((t.len(), t.values().all(|r| r == &vec![[105_600, 105_609]])), (10, true), "{t:?}");
    }

    #[test]
    fn a_large_concave_polygon_is_fast_and_stays_run_length() {
        // ~300 km x 300 km around Isfahan, a concave 2000-vertex outline with a hole, at z18
        let mut r = Rng(42);
        let (lat, lon): (f64, f64) = (32.6, 51.7);
        let dlat = 150.0 / 111.32;
        let dlon = 150.0 / (111.32 * lat.to_radians().cos());
        let outline: Vec<[f64; 2]> = (0..2000)
            .map(|i| {
                let a = i as f64 * std::f64::consts::TAU / 2000.0;
                let d = 0.55 + 0.45 * (0.5 + 0.5 * (7.0 * a).sin()) * (0.8 + 0.2 * r.f());
                [lat + dlat * d * a.sin(), lon + dlon * d * a.cos()]
            })
            .collect();
        let hole: Vec<[f64; 2]> = (0..200).map(|i| {
            let a = i as f64 * std::f64::consts::TAU / 200.0;
            [lat + dlat * 0.2 * a.sin(), lon + dlon * 0.2 * a.cos()]
        }).collect();
        let reg = Region::Polygon { rings: vec![outline, hole], buffer_km: 0.0 };
        let t0 = std::time::Instant::now();
        let t = region_tiles(&reg, 18).unwrap();
        let took = t0.elapsed();
        let tiles: u64 = t.values().map(|r| rl_len(r)).sum();
        let runs: usize = t.values().map(Vec::len).sum();
        eprintln!("300 km polygon at z18: {} columns, {runs} runs, {tiles} tiles in {took:?}", t.len());
        assert!(took < std::time::Duration::from_millis(if cfg!(debug_assertions) { 900 } else { 150 }), "{took:?}");
        assert!(t.len() > 2000 && tiles > 2_000_000, "{} {tiles}", t.len());
        assert!(runs < t.len() * 12, "run-length: {runs} runs for {} columns", t.len());
        // with a 2 km buffer: more tiles, still quick
        let t0 = std::time::Instant::now();
        let b = region_tiles(&Region::Polygon { rings: match &reg { Region::Polygon { rings, .. } => rings.clone(), _ => unreachable!() }, buffer_km: 2.0 }, 18).unwrap();
        let took = t0.elapsed();
        eprintln!("... with a 2 km buffer: {took:?}");
        assert!(took < std::time::Duration::from_millis(if cfg!(debug_assertions) { 3000 } else { 500 }), "{took:?}");
        assert!(b.values().map(|r| rl_len(r)).sum::<u64>() > tiles);
    }

    /// Distance from a point to a segment.
    fn dist_seg(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let l2 = dx * dx + dy * dy;
        let t = if l2 == 0.0 { 0.0 } else { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l2).clamp(0.0, 1.0) };
        ((p.0 - a.0 - t * dx).powi(2) + (p.1 - a.1 - t * dy).powi(2)).sqrt()
    }

    #[test]
    fn a_buffer_reaches_its_distance_and_not_much_further() {
        let z = 18;
        let mut r = Rng(7);
        let (lat, lon) = (33.0, 51.5);
        let ring: Vec<[f64; 2]> = star(&mut r, (lon, lat), 0.004, 0.012, 9).into_iter().map(|(x, y)| [y, x]).collect();
        let km = 0.5;
        let t = region_tiles(&Region::Polygon { rings: vec![ring.clone()], buffer_km: km }, z).unwrap();
        let plain = region_tiles(&Region::Polygon { rings: vec![ring.clone()], buffer_km: 0.0 }, z).unwrap();
        let tr: Vec<(f64, f64)> = ring.iter().map(|p| tile_xy(*p, z)).collect();
        let rt = km_in_tiles(km, lat, z);
        let has = |m: &BTreeMap<u32, Runs>, x: u32, y: u32| m.get(&x).is_some_and(|rs| rs.iter().any(|q| q[0] <= y && y <= q[1]));
        // distance from a tile square to the outline, by its nearest point (sampled finely)
        let d_tile = |x: u32, y: u32| -> f64 {
            let mut best = f64::MAX;
            for i in 0..=8 {
                for j in 0..=8 {
                    let p = (f64::from(x) + f64::from(i) / 8.0, f64::from(y) + f64::from(j) / 8.0);
                    for k in 0..tr.len() {
                        best = best.min(dist_seg(p, tr[k], tr[(k + 1) % tr.len()]));
                    }
                }
            }
            best
        };
        let (x0, x1) = (t.keys().next().copied().unwrap() - 2, t.keys().last().copied().unwrap() + 2);
        let ys: Vec<u32> = t.values().flatten().flat_map(|r| [r[0], r[1]]).collect();
        let (y0, y1) = (ys.iter().min().unwrap() - 2, ys.iter().max().unwrap() + 2);
        for x in x0..=x1 {
            for y in y0..=y1 {
                if has(&plain, x, y) {
                    assert!(has(&t, x, y), "the buffer keeps the polygon");
                    continue;
                }
                let d = d_tile(x, y);
                if d < rt * 0.995 - 0.15 {
                    assert!(has(&t, x, y), "tile {x},{y} at {d:.2} tiles (< {rt:.2}) must be in");
                }
                if d > rt * 1.01 + 0.15 {
                    assert!(!has(&t, x, y), "tile {x},{y} at {d:.2} tiles (> {rt:.2}) must be out");
                }
            }
        }
    }

    #[test]
    fn corridors_unions_and_holes() {
        let z = 18;
        let a = [33.0, 51.5];
        let b = [33.0, 51.6];
        let c = region_tiles(&Region::Corridor { points: vec![a, b], km: 1.0 }, z).unwrap();
        let w = km_in_tiles(1.0, 33.0, z);
        let (_, ya) = tile_xy(a, z);
        // a straight east-west corridor: every column in the middle covers about 2 km of rows
        let mid = c[&(tile_xy([33.0, 51.55], z).0 as u32)].clone();
        assert_eq!(mid.len(), 1);
        assert!((f64::from(mid[0][1] - mid[0][0] + 1) - 2.0 * w).abs() <= 2.0, "{mid:?} vs {w}");
        assert!(f64::from(mid[0][0]) <= ya - w + 1.0 && f64::from(mid[0][1]) >= ya + w - 1.0);
        // a union is the union of its parts, and keeps the whole map whole
        let p = Region::Box { bbox: [51.52, 32.99, 51.53, 33.03] };
        let u = region_tiles(&Region::Multi { parts: vec![p.clone(), Region::Corridor { points: vec![a, b], km: 1.0 }] }, z).unwrap();
        let pt = region_tiles(&p, z).unwrap();
        let n = |m: &BTreeMap<u32, Runs>| m.values().map(|r| rl_len(r)).sum::<u64>();
        assert!(n(&u) < n(&c) + n(&pt) && n(&u) > n(&c).max(n(&pt)));
        assert_eq!(n(&u), n(&c) + n(&pt) - n(&and_cols(&c, &pt)));
        assert!(region_tiles(&Region::Multi { parts: vec![p.clone(), Region::All] }, z).is_none());
        // holes: what neither copy has
        let src = idx(z, &[(pt.keys().next().copied().unwrap(), &[[0, u32::MAX - 1]])]);
        let h = holes(&p, z, &[&src]).unwrap();
        assert_eq!(n(&h), n(&pt) - rl_len(&pt[pt.keys().next().unwrap()]));
        assert!(holes(&Region::All, z, &[&src]).is_none());
        // the comparison of a polygon region counts what the region needs
        let reg = Region::Polygon { rings: vec![vec![[32.99, 51.52], [33.03, 51.52], [33.03, 51.53], [32.99, 51.53]]], buffer_km: 0.0 };
        let cmp = compare(&src, None, &reg);
        assert_eq!(cmp[0].wanted, Some(n(&pt)), "a rectangle drawn as a polygon is the same box");
        assert_eq!(cmp[0].nowhere, Some(n(&h)));
    }

    // ─── chosen levels ───

    fn two_levels() -> TileIndex {
        let mut t = idx(18, &[(100, &[[10, 19]]), (101, &[[10, 19]])]);
        t.zooms.insert(17, idx(17, &[(50, &[[5, 9]])]).zooms[&17].clone());
        t
    }

    #[test]
    fn metadata_for_chosen_levels() {
        let t = two_levels();
        let m = derive_meta_for(&t, Some(&[17])).unwrap();
        assert_eq!((m["minzoom"].as_u64(), m["maxzoom"].as_u64()), (Some(17), Some(17)));
        let b: Vec<f64> = m["bounds"].as_str().unwrap().split(',').map(|v| v.parse().unwrap()).collect();
        assert!((b[0] - tile2lon(50.0, 17)).abs() < 1e-9 && (b[2] - tile2lon(51.0, 17)).abs() < 1e-9, "bounds of z17 only: {b:?}");
        let all = derive_meta(&t).unwrap();
        assert_eq!((all["minzoom"].as_u64(), all["maxzoom"].as_u64()), (Some(17), Some(18)));
        // verification against the chosen range: z18 on the board is "hidden", which is fine
        let mut tt = t.clone();
        tt.meta = Some(m.clone());
        tt.meta_raw = Some(m.to_string());
        let src = two_levels();
        let v = verify_target_with(&src, &tt, &Region::All, &[17], None, &BTreeSet::new(), Some(&[17]));
        assert!(v.ok, "{v:?}");
        assert_eq!(v.warnings.iter().map(|w| (w.code.as_str(), w.z.clone())).collect::<Vec<_>>(), vec![("hidden", Some("18".to_string()))]);
        // the same metadata judged without the choice: it hides z18, which is a range fault
        let v = verify_target(&src, &tt, &Region::All, &[17], None, &BTreeSet::new());
        assert!(v.problems.iter().any(|p| p.code == "meta_range"), "{v:?}");
        // chosen 16 and 18 with nothing at 17 on the board: a gap
        let mut g = idx(18, &[(100, &[[10, 19]])]);
        g.zooms.insert(16, idx(16, &[(25, &[[2, 4]])]).zooms[&16].clone());
        let gm = derive_meta_for(&g, Some(&[16, 18])).unwrap();
        g.meta_raw = Some(gm.to_string());
        g.meta = Some(gm);
        let v = verify_target_with(&g, &g, &Region::All, &[16, 18], None, &BTreeSet::new(), Some(&[16, 18]));
        assert!(v.warnings.iter().any(|w| w.code == "gap" && w.z.as_deref() == Some("17")), "{v:?}");
    }

    #[test]
    fn the_classical_stage_needs_zoom_18() {
        let flight = |lo, hi| CfgZoom { min_zoom: Some(lo), max_zoom: Some(hi), default_zoom: Some(18), classical_tiles: Some(true) };
        let codes = |f: Vec<MapFault>| f.into_iter().map(|x| x.code).collect::<Vec<_>>();
        // z17 only, metadata limited to it: BASIR loads 17..17 and the classical stage is off
        let f = zoom_plan_faults(&[17], &[17, 18], Some(&flight(17, 18)), true, true);
        assert_eq!(codes(f.clone()), vec!["hidden", "cfg_default", "classical_off"], "{f:?}");
        assert_eq!(f[2].text.as_deref(), Some("17-17"));
        // z17 + z18: fine
        assert!(zoom_plan_faults(&[17, 18], &[], Some(&flight(17, 18)), true, true).is_empty());
        // z17 copied but the config loads 18 only: BASIR ignores z17
        let f = zoom_plan_faults(&[17], &[18], Some(&flight(18, 18)), false, true);
        assert_eq!(codes(f.clone()), vec!["cfg_outside"]);
        assert_eq!((f[0].z.as_deref(), f[0].text.as_deref()), (Some("17"), Some("18-18")));
        // z18 in range (the board has z18 elsewhere) but none for the area: no map there for it
        assert_eq!(codes(zoom_plan_faults(&[17], &[17, 18], Some(&flight(17, 18)), false, false)), vec!["classical_no_z18"]);
        // a board with z17 only, metadata derived from it: 17..17, off
        assert_eq!(codes(zoom_plan_faults(&[17], &[17], Some(&flight(17, 18)), false, false)), vec!["cfg_default", "classical_off"]);
        // gaps; and without the classical stage nothing about it
        let mut no_cls = flight(16, 18);
        no_cls.classical_tiles = Some(false);
        assert_eq!(codes(zoom_plan_faults(&[16, 18], &[], Some(&no_cls), true, true)), vec!["gap"]);
        assert_eq!(codes(zoom_plan_faults(&[17], &[], Some(&no_cls), true, false)), vec!["cfg_default"]);
        // after a z17-only copy with the config at 17..17: the verification warns that it is off
        let mut t = two_levels();
        let m = derive_meta_for(&t, Some(&[17])).unwrap();
        t.meta_raw = Some(m.to_string());
        t.meta = Some(m);
        let v = verify_target_with(&t, &t, &Region::All, &[17], Some(&CfgZoom { default_zoom: Some(17), ..flight(17, 17) }), &BTreeSet::new(), Some(&[17]));
        assert!(v.ok, "{v:?}");
        assert!(v.warnings.iter().any(|w| w.code == "classical_off" && w.text.as_deref() == Some("17-17")), "{v:?}");
        let mut t2 = two_levels();
        t2.meta = derive_meta(&t2);
        t2.meta_raw = t2.meta.as_ref().map(|m| m.to_string());
        let v = verify_target_with(&t2, &t2, &Region::All, &[17, 18], Some(&CfgZoom { default_zoom: Some(18), ..flight(17, 18) }), &BTreeSet::new(), None);
        assert!(v.ok, "{v:?}");
        assert!(!v.warnings.iter().any(|w| w.code.starts_with("classical")), "{v:?}");
    }

    #[test]
    fn a_cached_scan_reuses_unchanged_columns_and_sees_changes() {
        let dir = std::env::temp_dir().join(format!("maps_cache_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (x, y) in [(5, 7), (5, 8), (6, 1)] {
            std::fs::create_dir_all(dir.join(format!("18/{x}"))).unwrap();
            std::fs::write(dir.join(format!("18/{x}/{y}.png")), vec![1u8; 10]).unwrap();
        }
        let (a, ca) = scan_local_cached(&dir, &ColCache::default(), &|_, _| {});
        let (b, cb) = scan_local_cached(&dir, &ca, &|_, _| {});
        assert_eq!((a.zooms.clone(), ca.clone()), (b.zooms.clone(), cb));
        assert_eq!(a.zooms, scan_local(&dir, &|_, _| {}).zooms);
        // a tile added is seen even if the folder's time were not to change
        std::fs::write(dir.join("18/6/2.png"), vec![1u8; 30]).unwrap();
        let (c, _) = scan_local_cached(&dir, &ca, &|_, _| {});
        assert_eq!((c.n, c.bytes), (4, 60));
        // a picked zoom folder, and a disk with the tree deeper inside
        assert_eq!(find_tile_root(&dir.join("18")), dir);
        let deep = std::env::temp_dir().join(format!("maps_deep_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&deep);
        std::fs::create_dir_all(deep.join("backup/isfahan/tiles/17/3")).unwrap();
        std::fs::write(deep.join("backup/isfahan/tiles/17/3/4.jpg"), b"x").unwrap();
        std::fs::create_dir_all(deep.join("backup/notes/2024")).unwrap();
        assert_eq!(find_tile_root(&deep), deep.join("backup/isfahan/tiles"));
        assert!(!is_tile_root(&deep.join("backup/notes")), "a year folder is no zoom folder with tiles");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&deep);
    }

    /// The cases the page's TypeScript port (src/lib/region.ts, `npm run test:region`) must give
    /// tile for tile. `BASIR_REGEN_FIXTURES=1` rewrites the file; otherwise it must still match.
    #[test]
    fn raster_fixture_for_the_page() {
        let mut r = Rng(1234567);
        let mut cases: Vec<Value> = Vec::new();
        let ll = |p: (f64, f64)| [p.1, p.0];
        for i in 0..24 {
            let c = (51.0 + r.f(), 32.5 + r.f());
            let region = match i % 6 {
                0 => Region::Polygon { rings: vec![star(&mut r, c, 0.002, 0.03, 7 + i).into_iter().map(ll).collect()], buffer_km: 0.0 },
                1 => Region::Polygon { rings: vec![star(&mut r, c, 0.02, 0.04, 9).into_iter().map(ll).collect(), star(&mut r, c, 0.002, 0.01, 6).into_iter().map(ll).collect()], buffer_km: 0.0 },
                2 => Region::Polygon { rings: vec![star(&mut r, c, 0.004, 0.02, 8).into_iter().map(ll).collect()], buffer_km: 0.3 + r.f() },
                3 => Region::Corridor { points: (0..4).map(|_| [c.1 + r.f() * 0.05, c.0 + r.f() * 0.05]).collect(), km: 0.2 + r.f() },
                4 => Region::Multi { parts: vec![Region::Box { bbox: [c.0, c.1, c.0 + 0.01, c.1 + 0.01] }, Region::Corridor { points: vec![[c.1, c.0], [c.1 + 0.03, c.0 + 0.02]], km: 0.4 }] },
                _ => Region::Polygon { rings: (0..2).map(|_| (0..6).map(|_| [c.1 + r.f() * 0.03, c.0 + r.f() * 0.03]).collect()).collect(), buffer_km: 0.0 },
            };
            let z = if i % 2 == 0 { 18 } else { 16 };
            let cols = region_tiles(&region, z).unwrap();
            cases.push(serde_json::json!({ "region": region, "z": z, "cols": cols }));
        }
        let text = serde_json::to_string(&cases).unwrap() + "\n";
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/areas/raster_cases.json");
        if std::env::var_os("BASIR_REGEN_FIXTURES").is_some() {
            std::fs::write(path, &text).unwrap();
        }
        let on_disk = std::fs::read_to_string(path).expect("fixtures/areas/raster_cases.json (BASIR_REGEN_FIXTURES=1 writes it)");
        let a: Value = serde_json::from_str(&on_disk).unwrap();
        let b: Value = serde_json::from_str(&text).unwrap();
        assert!(a == b, "the page's fixture is stale: rerun with BASIR_REGEN_FIXTURES=1 and `npm run test:region`");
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
