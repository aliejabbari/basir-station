//! Areas: the part of the map a copy is about, as the operator draws, imports and keeps it.
//!
//! A selection is a list of shapes, combined as their union: polygons (an outline and holes, grown
//! by a buffer), corridors (everything within some km of a path: a drawn route, a planned flight, a
//! route file) and rectangles. Shapes come from the map page's drawing tools or from files: KML
//! (Polygon with inner rings, LinearRing, LineString), GeoJSON (Polygon, MultiPolygon, LineString,
//! MultiLineString), QGroundControl `.plan` (geofence polygons and circles, survey polygons,
//! corridor scans, the mission's path) and every route format `waypoints` reads. A selection goes
//! out again as GeoJSON or KML, and named selections are kept on this computer (`areas.json`) for
//! any board. The tiles of a comparison that no copy has (holes) go out as KML or CSV, to download.
//!
//! Points are [lat, lon] in degrees everywhere in the station; files use their own order
//! (lon,lat in KML and GeoJSON, lat,lon in a `.plan`).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::maps::{self, Region, Runs};
use crate::waypoints::{self, elements, strip_comments};

/// One shape of a selection.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AreaShape {
    /// An outline and its holes ([lat, lon] rings, even-odd), grown by `buffer_km`.
    Polygon {
        #[serde(default)]
        id: String,
        #[serde(default)]
        name: String,
        rings: Vec<Vec<[f64; 2]>>,
        #[serde(default)]
        buffer_km: f64,
    },
    /// Everything within `km` of a path.
    Corridor {
        #[serde(default)]
        id: String,
        #[serde(default)]
        name: String,
        points: Vec<[f64; 2]>,
        km: f64,
    },
    /// West, south, east, north.
    Rect {
        #[serde(default)]
        id: String,
        #[serde(default)]
        name: String,
        bbox: [f64; 4],
    },
}

impl AreaShape {
    pub fn region(&self) -> Region {
        match self {
            AreaShape::Polygon { rings, buffer_km, .. } => Region::Polygon { rings: rings.clone(), buffer_km: *buffer_km },
            AreaShape::Corridor { points, km, .. } => Region::Corridor { points: points.clone(), km: *km },
            AreaShape::Rect { bbox, .. } => Region::Box { bbox: *bbox },
        }
    }

    pub fn name(&self) -> &str {
        match self {
            AreaShape::Polygon { name, .. } | AreaShape::Corridor { name, .. } | AreaShape::Rect { name, .. } => name,
        }
    }

    fn set_meta(&mut self, new_id: String, new_name: String) {
        match self {
            AreaShape::Polygon { id, name, .. } | AreaShape::Corridor { id, name, .. } | AreaShape::Rect { id, name, .. } => {
                if id.is_empty() {
                    *id = new_id;
                }
                if name.is_empty() {
                    *name = new_name;
                }
            }
        }
    }
}

/// The region of a selection: one shape's own, several as their union, none as no region.
pub fn region_of(shapes: &[AreaShape]) -> Option<Region> {
    match shapes {
        [] => None,
        [one] => Some(one.region()),
        many => Some(Region::Multi { parts: many.iter().map(AreaShape::region).collect() }),
    }
}

// ───────────────────────────── import ─────────────────────────────

/// What a file gave.
#[derive(Debug, Clone, Serialize, Default, PartialEq)]
pub struct Imported {
    /// kml | geojson | plan | wpl | gpx | csv
    pub format: String,
    pub name: String,
    pub shapes: Vec<AreaShape>,
    /// Geometries that make no area (lone points, empty rings).
    pub skipped: usize,
    /// Codes for the page: `fence_exclusion:N` (exclusion zones of a geofence, left out),
    /// `points_only` (only points: their path became a corridor), `route_added` (the plan's path
    /// became a corridor next to its polygons), and the route notes of `waypoints`.
    pub notes: Vec<String>,
}

const MAX_BYTES: u64 = 64 << 20;

/// Read an area file (format by content, then by extension). Paths become corridors of
/// `corridor_km` unless the file says its own width.
pub fn import_file(path: &Path, corridor_km: f64) -> std::result::Result<Imported, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() > MAX_BYTES {
        return Err("too_big".into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    if bytes.starts_with(b"PK\x03\x04") {
        return Err("kmz".into());
    }
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let stem = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut im = import_text(&String::from_utf8_lossy(&bytes), &ext, corridor_km)?;
    im.name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    for (i, s) in im.shapes.iter_mut().enumerate() {
        s.set_meta(String::new(), if i == 0 { stem.clone() } else { format!("{stem} {}", i + 1) });
    }
    Ok(im)
}

fn valid(p: [f64; 2]) -> bool {
    p[0].is_finite() && p[1].is_finite() && p[0].abs() <= 85.06 && p[1].abs() <= 180.0
}

fn ring_ok(r: &[[f64; 2]]) -> bool {
    let mut d: Vec<[f64; 2]> = r.to_vec();
    if d.len() > 1 && d.first() == d.last() {
        d.pop();
    }
    d.len() >= 3 && d.iter().all(|p| valid(*p))
}

/// Parse an area file's text; `ext` (lower case, no dot) breaks ties.
pub fn import_text(text: &str, ext: &str, corridor_km: f64) -> std::result::Result<Imported, String> {
    let t = text.trim_start_matches('\u{feff}').trim_start();
    let km = if corridor_km > 0.0 { corridor_km } else { 1.0 };
    let mut im = if t.starts_with('{') || ext == "geojson" || ext == "json" || ext == "plan" {
        let v: Value = serde_json::from_str(t).map_err(|e| format!("json: {e}"))?;
        if v.get("mission").is_some() || v.get("geoFence").is_some() || v.get("fileType").and_then(Value::as_str) == Some("Plan") {
            plan(&v, t, km)
        } else {
            let mut im = Imported { format: "geojson".into(), ..Default::default() };
            geojson(&v, "", km, &mut im);
            im
        }
    } else if (t.starts_with('<') || ext == "kml") && !t[..t.len().min(4096)].to_ascii_lowercase().contains("<gpx") {
        kml(t, km)
    } else {
        Imported::default()
    };
    if im.shapes.is_empty() {
        // a route file, or an area file with nothing but points: the path is the area
        let w = waypoints::parse(text, ext)?;
        if im.format.is_empty() {
            im.format = w.format.clone();
        } else {
            im.notes.push("points_only".into());
        }
        im.notes.extend(w.notes.iter().cloned());
        im.skipped += w.skipped;
        im.shapes.push(AreaShape::Corridor { id: String::new(), name: String::new(), points: w.points, km });
    }
    for (i, s) in im.shapes.iter_mut().enumerate() {
        s.set_meta(format!("i{i}"), String::new());
    }
    Ok(im)
}

fn lonlat_list(v: &Value) -> Vec<[f64; 2]> {
    v.as_array().map(|a| a.iter().filter_map(|p| Some([p.get(1)?.as_f64()?, p.get(0)?.as_f64()?])).collect()).unwrap_or_default()
}

fn geojson(v: &Value, name: &str, km: f64, im: &mut Imported) {
    let typ = v.get("type").and_then(Value::as_str).unwrap_or("");
    match typ {
        "FeatureCollection" => {
            for f in v.get("features").and_then(Value::as_array).into_iter().flatten() {
                geojson(f, name, km, im);
            }
        }
        "Feature" => {
            let props = v.get("properties").cloned().unwrap_or(Value::Null);
            let fname = props.get("name").and_then(Value::as_str).unwrap_or(name).to_string();
            let Some(g) = v.get("geometry").filter(|g| !g.is_null()) else {
                im.skipped += 1;
                return;
            };
            let before = im.shapes.len();
            let fkm = props.get("km").or_else(|| props.get("corridor_km")).and_then(Value::as_f64).filter(|k| *k > 0.0).unwrap_or(km);
            geojson(g, &fname, fkm, im);
            let buffer = props.get("buffer_km").and_then(Value::as_f64).unwrap_or(0.0).max(0.0);
            let is_rect = props.get("kind").and_then(Value::as_str) == Some("rect");
            for s in &mut im.shapes[before..] {
                if let AreaShape::Polygon { rings, buffer_km, id, name } = s {
                    *buffer_km = buffer;
                    if is_rect && rings.len() == 1 {
                        let r = &rings[0];
                        let (w, e) = r.iter().fold((f64::MAX, f64::MIN), |a, p| (a.0.min(p[1]), a.1.max(p[1])));
                        let (so, no) = r.iter().fold((f64::MAX, f64::MIN), |a, p| (a.0.min(p[0]), a.1.max(p[0])));
                        *s = AreaShape::Rect { id: std::mem::take(id), name: std::mem::take(name), bbox: [w, so, e, no] };
                    }
                }
            }
        }
        "Polygon" => polygon_from(v.get("coordinates"), name, im),
        "MultiPolygon" => {
            for p in v.get("coordinates").and_then(Value::as_array).into_iter().flatten() {
                polygon_from(Some(p), name, im);
            }
        }
        "LineString" => line_from(v.get("coordinates"), name, km, im),
        "MultiLineString" => {
            for l in v.get("coordinates").and_then(Value::as_array).into_iter().flatten() {
                line_from(Some(l), name, km, im);
            }
        }
        "GeometryCollection" => {
            for g in v.get("geometries").and_then(Value::as_array).into_iter().flatten() {
                geojson(g, name, km, im);
            }
        }
        _ => im.skipped += 1,
    }
}

fn polygon_from(coords: Option<&Value>, name: &str, im: &mut Imported) {
    let rings: Vec<Vec<[f64; 2]>> = coords.and_then(Value::as_array).map(|a| a.iter().map(lonlat_list).filter(|r| ring_ok(r)).collect()).unwrap_or_default();
    if rings.is_empty() {
        im.skipped += 1;
    } else {
        im.shapes.push(AreaShape::Polygon { id: String::new(), name: name.into(), rings, buffer_km: 0.0 });
    }
}

fn line_from(coords: Option<&Value>, name: &str, km: f64, im: &mut Imported) {
    let pts: Vec<[f64; 2]> = coords.map(lonlat_list).unwrap_or_default().into_iter().filter(|p| valid(*p)).collect();
    if pts.is_empty() {
        im.skipped += 1;
    } else {
        im.shapes.push(AreaShape::Corridor { id: String::new(), name: name.into(), points: pts, km });
    }
}

fn kml_coords(c: &str) -> Vec<[f64; 2]> {
    c.split_whitespace()
        .filter_map(|tup| {
            let f: Vec<&str> = tup.split(',').collect();
            Some([f.get(1)?.parse::<f64>().ok()?, f.first()?.parse::<f64>().ok()?])
        })
        .filter(|p| valid(*p))
        .collect()
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

fn first_text(t: &str, name: &str) -> Option<String> {
    elements(t, name).first().map(|s| s.trim()).map(|s| match s.strip_prefix("<![CDATA[").and_then(|x| x.strip_suffix("]]>")) {
        Some(c) => c.trim().to_string(),
        None => xml_unescape(s),
    }).filter(|s| !s.is_empty())
}

/// `<Data name="key"><value>v</value></Data>` (what our own export writes).
fn data_value(t: &str, key: &str) -> Option<f64> {
    let at = t.find(&format!("<Data name=\"{key}\">"))?;
    let rest = &t[at..];
    let v0 = rest.find("<value>")? + 7;
    let v1 = rest[v0..].find("</value>")?;
    rest[v0..v0 + v1].trim().parse().ok()
}

fn kml(t: &str, km: f64) -> Imported {
    let body = strip_comments(t);
    let mut im = Imported { format: "kml".into(), ..Default::default() };
    let marks = elements(&body, "Placemark");
    let marks: Vec<&str> = if marks.is_empty() { vec![body.as_str()] } else { marks };
    for pm in marks {
        let before = im.shapes.len();
        let name = first_text(pm, "name").unwrap_or_default();
        let polys = elements(pm, "Polygon");
        for poly in &polys {
            let mut rings = Vec::new();
            match elements(poly, "outerBoundaryIs").first() {
                Some(outer) => {
                    rings.extend(elements(outer, "coordinates").first().map(|c| kml_coords(c)));
                    for inner in elements(poly, "innerBoundaryIs") {
                        rings.extend(elements(inner, "coordinates").into_iter().map(kml_coords));
                    }
                }
                None => rings.extend(elements(poly, "coordinates").into_iter().map(kml_coords)),
            }
            rings.retain(|r| ring_ok(r));
            if rings.is_empty() {
                im.skipped += 1;
            } else {
                im.shapes.push(AreaShape::Polygon { id: String::new(), name: name.clone(), rings, buffer_km: data_value(pm, "buffer_km").unwrap_or(0.0).max(0.0) });
            }
        }
        if polys.is_empty() {
            for ring in elements(pm, "LinearRing") {
                let r: Vec<[f64; 2]> = elements(ring, "coordinates").first().map(|c| kml_coords(c)).unwrap_or_default();
                if ring_ok(&r) {
                    im.shapes.push(AreaShape::Polygon { id: String::new(), name: name.clone(), rings: vec![r], buffer_km: 0.0 });
                } else {
                    im.skipped += 1;
                }
            }
        }
        let width = data_value(pm, "km");
        for line in elements(pm, "LineString") {
            let pts: Vec<[f64; 2]> = elements(line, "coordinates").first().map(|c| kml_coords(c)).unwrap_or_default();
            if pts.is_empty() {
                im.skipped += 1;
            } else {
                im.shapes.push(AreaShape::Corridor { id: String::new(), name: name.clone(), points: pts, km: width.filter(|w| *w > 0.0).unwrap_or(km) });
            }
        }
        if im.shapes.len() == before {
            im.skipped += 1;
        }
    }
    im
}

fn plan(v: &Value, text: &str, km: f64) -> Imported {
    let mut im = Imported { format: "plan".into(), ..Default::default() };
    let latlon = |p: &Value| -> Option<[f64; 2]> { Some([p.get(0)?.as_f64()?, p.get(1)?.as_f64()?]) };
    let fence = v.get("geoFence");
    let mut excluded = 0;
    for (i, p) in fence.and_then(|f| f.get("polygons")).and_then(Value::as_array).into_iter().flatten().enumerate() {
        if p.get("inclusion").and_then(Value::as_bool) == Some(false) {
            excluded += 1;
            continue;
        }
        let r: Vec<[f64; 2]> = p.get("polygon").and_then(Value::as_array).map(|a| a.iter().filter_map(latlon).collect()).unwrap_or_default();
        if ring_ok(&r) {
            im.shapes.push(AreaShape::Polygon { id: String::new(), name: format!("geofence {}", i + 1), rings: vec![r], buffer_km: 0.0 });
        } else {
            im.skipped += 1;
        }
    }
    for (i, c) in fence.and_then(|f| f.get("circles")).and_then(Value::as_array).into_iter().flatten().enumerate() {
        if c.get("inclusion").and_then(Value::as_bool) == Some(false) {
            excluded += 1;
            continue;
        }
        let circ = c.get("circle");
        let (Some(center), Some(radius)) = (circ.and_then(|x| x.get("center")).and_then(latlon), circ.and_then(|x| x.get("radius")).and_then(Value::as_f64)) else {
            im.skipped += 1;
            continue;
        };
        // a circle as a 64-gon around it (circumscribed: never smaller)
        let k = 64;
        let rr = radius / (std::f64::consts::PI / k as f64).cos();
        let ring: Vec<[f64; 2]> = (0..k)
            .map(|j| {
                let a = j as f64 * std::f64::consts::TAU / k as f64;
                let dn = rr * a.cos() / 111_320.0;
                let de = rr * a.sin() / (111_320.0 * center[0].to_radians().cos());
                [center[0] + dn, center[1] + de]
            })
            .collect();
        im.shapes.push(AreaShape::Polygon { id: String::new(), name: format!("geofence circle {}", i + 1), rings: vec![ring], buffer_km: 0.0 });
    }
    if excluded > 0 {
        im.notes.push(format!("fence_exclusion:{excluded}"));
    }
    for it in v.get("mission").and_then(|m| m.get("items")).and_then(Value::as_array).into_iter().flatten() {
        if it.get("type").and_then(Value::as_str) != Some("ComplexItem") {
            continue;
        }
        let kind = it.get("complexItemType").and_then(Value::as_str).unwrap_or("");
        if let Some(poly) = it.get("polygon").and_then(Value::as_array) {
            let r: Vec<[f64; 2]> = poly.iter().filter_map(latlon).collect();
            if ring_ok(&r) {
                im.shapes.push(AreaShape::Polygon { id: String::new(), name: if kind.is_empty() { "survey".into() } else { kind.to_string() }, rings: vec![r], buffer_km: 0.0 });
            }
        } else if let Some(line) = it.get("polyline").and_then(Value::as_array) {
            let pts: Vec<[f64; 2]> = line.iter().filter_map(latlon).filter(|p| valid(*p)).collect();
            let width_km = it.get("CorridorWidth").and_then(Value::as_f64).map(|w| w / 2000.0).unwrap_or(0.0);
            if !pts.is_empty() {
                im.shapes.push(AreaShape::Corridor { id: String::new(), name: if kind.is_empty() { "corridor".into() } else { kind.to_string() }, points: pts, km: km.max(width_km) });
            }
        }
    }
    // the path the aircraft flies, next to its areas
    if !im.shapes.is_empty() {
        if let Ok(w) = waypoints::parse(text, "plan") {
            if w.points.len() >= 2 {
                im.shapes.push(AreaShape::Corridor { id: String::new(), name: "mission".into(), points: w.points, km });
                im.notes.push("route_added".into());
            }
        }
    }
    im
}

// ───────────────────────────── export ─────────────────────────────

fn closed(r: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let mut v = r.to_vec();
    if v.len() > 1 && v.first() != v.last() {
        v.push(v[0]);
    }
    v
}

fn lonlat(r: &[[f64; 2]]) -> Value {
    Value::Array(r.iter().map(|p| json!([p[1], p[0]])).collect())
}

/// A selection as a GeoJSON FeatureCollection (reads back with `import_text`).
pub fn to_geojson(shapes: &[AreaShape]) -> String {
    let features: Vec<Value> = shapes
        .iter()
        .map(|s| match s {
            AreaShape::Polygon { name, rings, buffer_km, .. } => json!({
                "type": "Feature",
                "properties": {"name": name, "kind": "polygon", "buffer_km": buffer_km},
                "geometry": {"type": "Polygon", "coordinates": rings.iter().map(|r| lonlat(&closed(r))).collect::<Vec<_>>()},
            }),
            AreaShape::Corridor { name, points, km, .. } => json!({
                "type": "Feature",
                "properties": {"name": name, "kind": "corridor", "km": km},
                "geometry": {"type": "LineString", "coordinates": lonlat(points)},
            }),
            AreaShape::Rect { name, bbox, .. } => {
                let [w, s, e, n] = *bbox;
                json!({
                    "type": "Feature",
                    "properties": {"name": name, "kind": "rect"},
                    "geometry": {"type": "Polygon", "coordinates": [lonlat(&[[s, w], [s, e], [n, e], [n, w], [s, w]])]},
                })
            }
        })
        .collect();
    serde_json::to_string_pretty(&json!({"type": "FeatureCollection", "features": features})).unwrap_or_default()
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn kml_ring(r: &[[f64; 2]]) -> String {
    closed(r).iter().map(|p| format!("{:.12},{:.12},0", p[1], p[0])).collect::<Vec<_>>().join(" ")
}

fn kml_doc(name: &str, body: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<kml xmlns=\"http://www.opengis.net/kml/2.2\">\n<Document>\n<name>{}</name>\n\
         <Style id=\"area\"><LineStyle><color>ff00d7ff</color><width>2</width></LineStyle><PolyStyle><color>3300d7ff</color></PolyStyle></Style>\n\
         <Style id=\"hole\"><LineStyle><color>ff3c3cff</color><width>1</width></LineStyle><PolyStyle><color>663c3cff</color></PolyStyle></Style>\n{body}</Document>\n</kml>\n",
        xml_escape(name)
    )
}

/// A selection as KML (reads back with `import_text`).
pub fn to_kml(name: &str, shapes: &[AreaShape]) -> String {
    let mut body = String::new();
    for s in shapes {
        match s {
            AreaShape::Polygon { name, rings, buffer_km, .. } => {
                let _ = write!(body, "<Placemark><name>{}</name><styleUrl>#area</styleUrl>", xml_escape(name));
                if *buffer_km > 0.0 {
                    let _ = write!(body, "<ExtendedData><Data name=\"buffer_km\"><value>{buffer_km}</value></Data></ExtendedData>");
                }
                let _ = write!(body, "<Polygon><outerBoundaryIs><LinearRing><coordinates>{}</coordinates></LinearRing></outerBoundaryIs>", kml_ring(&rings[0]));
                for r in &rings[1..] {
                    let _ = write!(body, "<innerBoundaryIs><LinearRing><coordinates>{}</coordinates></LinearRing></innerBoundaryIs>", kml_ring(r));
                }
                body.push_str("</Polygon></Placemark>\n");
            }
            AreaShape::Corridor { name, points, km, .. } => {
                let coords = points.iter().map(|p| format!("{:.12},{:.12},0", p[1], p[0])).collect::<Vec<_>>().join(" ");
                let _ = writeln!(
                    body,
                    "<Placemark><name>{}</name><styleUrl>#area</styleUrl><ExtendedData><Data name=\"km\"><value>{km}</value></Data></ExtendedData><LineString><tessellate>1</tessellate><coordinates>{coords}</coordinates></LineString></Placemark>",
                    xml_escape(name)
                );
            }
            AreaShape::Rect { name, bbox, .. } => {
                let [w, s, e, n] = *bbox;
                let _ = writeln!(
                    body,
                    "<Placemark><name>{}</name><styleUrl>#area</styleUrl><Polygon><outerBoundaryIs><LinearRing><coordinates>{}</coordinates></LinearRing></outerBoundaryIs></Polygon></Placemark>",
                    xml_escape(name),
                    kml_ring(&[[s, w], [s, e], [n, e], [n, w]])
                );
            }
        }
    }
    kml_doc(name, &body)
}

// ───────────────────────────── holes ─────────────────────────────

/// Tiles of one zoom as rectangles of tile numbers: neighbouring columns with the same runs merge.
/// `[x0, x1, y0, y1]`, inclusive.
pub fn rects(cols: &BTreeMap<u32, Runs>) -> Vec<[u32; 4]> {
    let mut open: Vec<[u32; 4]> = Vec::new();
    let mut out = Vec::new();
    let mut last_x: Option<u32> = None;
    for (x, runs) in cols {
        let mut next = Vec::new();
        let adjacent = last_x.is_some_and(|l| l + 1 == *x);
        for r in runs {
            if let Some(i) = open.iter().position(|o| adjacent && o[2] == r[0] && o[3] == r[1]) {
                let mut o = open.swap_remove(i);
                o[1] = *x;
                next.push(o);
            } else {
                next.push([*x, *x, r[0], r[1]]);
            }
        }
        out.append(&mut open);
        open = next;
        last_x = Some(*x);
    }
    out.extend(open);
    out.sort_unstable_by_key(|r| (r[0], r[2]));
    out
}

fn rect_bbox(z: u32, r: &[u32; 4]) -> [f64; 4] {
    [maps::tile2lon(f64::from(r[0]), z), maps::tile2lat(f64::from(r[3]) + 1.0, z), maps::tile2lon(f64::from(r[1]) + 1.0, z), maps::tile2lat(f64::from(r[2]), z)]
}

/// Holes as KML: one rectangle per block of missing tiles, named with its tile numbers.
pub fn holes_kml(name: &str, z: u32, cols: &BTreeMap<u32, Runs>) -> String {
    let mut body = String::new();
    for r in rects(cols) {
        let [w, s, e, n] = rect_bbox(z, &r);
        let tiles = u64::from(r[1] - r[0] + 1) * u64::from(r[3] - r[2] + 1);
        let _ = writeln!(
            body,
            "<Placemark><name>z{z} x {}-{} y {}-{} ({tiles})</name><styleUrl>#hole</styleUrl><Polygon><outerBoundaryIs><LinearRing><coordinates>{}</coordinates></LinearRing></outerBoundaryIs></Polygon></Placemark>",
            r[0],
            r[1],
            r[2],
            r[3],
            kml_ring(&[[s, w], [s, e], [n, e], [n, w]])
        );
    }
    kml_doc(name, &body)
}

/// Holes as CSV: one line per block of tiles, with its tile numbers and its extent.
pub fn holes_csv(z: u32, cols: &BTreeMap<u32, Runs>) -> String {
    let mut out = String::from("z,x_from,x_to,y_from,y_to,tiles,west,south,east,north\n");
    for r in rects(cols) {
        let [w, s, e, n] = rect_bbox(z, &r);
        let tiles = u64::from(r[1] - r[0] + 1) * u64::from(r[3] - r[2] + 1);
        let _ = writeln!(out, "{z},{},{},{},{},{tiles},{w:.8},{s:.8},{e:.8},{n:.8}", r[0], r[1], r[2], r[3]);
    }
    out
}

/// The most tiles a plain list (`z/x/y` per line) may hold.
pub const MAX_LISTED: u64 = 2_000_000;

/// Holes as a plain list of tiles, `z/x/y` per line (None above `MAX_LISTED`).
pub fn holes_list(z: u32, cols: &BTreeMap<u32, Runs>) -> Option<String> {
    let n: u64 = cols.values().map(|r| maps::rl_len(r)).sum();
    if n > MAX_LISTED {
        return None;
    }
    let mut out = String::with_capacity(n as usize * 18);
    for (x, runs) in cols {
        for r in runs {
            for y in r[0]..=r[1] {
                let _ = writeln!(out, "{z}/{x}/{y}");
            }
        }
    }
    Some(out)
}

// ───────────────────────────── saved areas ─────────────────────────────

/// A named selection kept on this computer, for any board.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct SavedArea {
    pub id: String,
    pub name: String,
    pub shapes: Vec<AreaShape>,
    pub created_unix: f64,
    pub updated_unix: f64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    format: u32,
    areas: Vec<SavedArea>,
}

/// `areas.json` in the station's data folder.
pub struct Store {
    path: PathBuf,
    items: Vec<SavedArea>,
}

impl Store {
    pub fn load(path: impl Into<PathBuf>) -> Store {
        let path = path.into();
        let items = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<File>(&b).ok()).map(|f| f.areas).unwrap_or_default();
        Store { path, items }
    }

    /// By name.
    pub fn list(&self) -> Vec<SavedArea> {
        let mut v = self.items.clone();
        v.sort_by(|a, b| a.name.cmp(&b.name));
        v
    }

    /// Insert or replace (by id, else by name; a new id when neither matches) and save.
    pub fn upsert(&mut self, mut a: SavedArea, now_unix: f64) -> Result<SavedArea> {
        a.name = a.name.trim().to_string();
        if a.name.is_empty() || a.name.chars().count() > 120 {
            return Err(Error::Other("area_name".into()));
        }
        if a.shapes.is_empty() {
            return Err(Error::Other("area_empty".into()));
        }
        if a.id.is_empty() {
            a.id = self.items.iter().find(|x| x.name == a.name).map(|x| x.id.clone()).unwrap_or_else(crate::fleet::new_id);
        }
        if a.id.len() > 64 || !a.id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)) {
            return Err(Error::Other(format!("odd area id {}", a.id)));
        }
        if let Some(old) = self.items.iter().find(|x| x.id == a.id) {
            a.created_unix = old.created_unix;
        }
        if a.created_unix == 0.0 {
            a.created_unix = now_unix;
        }
        a.updated_unix = now_unix;
        // one name, one area
        self.items.retain(|x| x.id != a.id && x.name != a.name);
        self.items.push(a.clone());
        self.save()?;
        Ok(a)
    }

    pub fn remove(&mut self, id: &str) -> Result<bool> {
        let n = self.items.len();
        self.items.retain(|x| x.id != id);
        let removed = self.items.len() != n;
        if removed {
            self.save()?;
        }
        Ok(removed)
    }

    fn save(&self) -> Result<()> {
        if let Some(d) = self.path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let f = File { format: 1, areas: self.items.clone() };
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&f).map_err(|e| Error::Other(e.to_string()))?)?;
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }
}

/// Write an export where the operator chose, whole or not at all.
pub fn write_export(path: &Path, text: &str) -> Result<()> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if !["kml", "geojson", "json", "csv", "txt"].contains(&ext.as_str()) {
        return Err(Error::Other(format!("export_ext:{ext}")));
    }
    let tmp = path.with_extension(format!("{ext}.part"));
    std::fs::write(&tmp, text.as_bytes())?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> PathBuf {
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/areas")).join(name)
    }

    fn kinds(im: &Imported) -> Vec<(&'static str, String)> {
        im.shapes
            .iter()
            .map(|s| match s {
                AreaShape::Polygon { rings, .. } => ("polygon", format!("{}", rings.len())),
                AreaShape::Corridor { points, km, .. } => ("corridor", format!("{}@{km}", points.len())),
                AreaShape::Rect { .. } => ("rect", String::new()),
            })
            .collect()
    }

    #[test]
    fn kml_polygons_with_holes_lines_and_multigeometry() {
        let im = import_file(&fixture("abyek.kml"), 2.0).unwrap();
        assert_eq!(im.format, "kml");
        assert_eq!(kinds(&im), vec![("polygon", "2".into()), ("polygon", "1".into()), ("polygon", "1".into()), ("corridor", "2@2".into())]);
        assert_eq!(im.shapes[0].name(), "Abyek 15 km");
        assert_eq!(im.skipped, 1, "the lone point");
        let AreaShape::Polygon { rings, .. } = &im.shapes[0] else { panic!() };
        assert_eq!(rings[0][0], [36.0, 50.4], "lon,lat in the file, [lat, lon] here");
        assert_eq!(rings[1].len(), 5);
        // the hole is out of the region, the outline in
        let reg = region_of(&im.shapes[..1]).unwrap();
        let t = maps::region_tiles(&reg, 16).unwrap();
        let has = |lat: f64, lon: f64| {
            let (x, y) = (maps::lon2tile(lon, 16), maps::lat2tile(lat, 16));
            t.get(&x).is_some_and(|r| r.iter().any(|q| q[0] <= y && y <= q[1]))
        };
        assert!(has(36.06, 50.42) && !has(36.03, 50.465) && !has(36.14, 50.5), "concave notch and hole");
    }

    #[test]
    fn geojson_polygon_multipolygon_and_line() {
        let im = import_file(&fixture("kashan.geojson"), 5.0).unwrap();
        assert_eq!(im.format, "geojson");
        assert_eq!(kinds(&im), vec![("polygon", "2".into()), ("polygon", "1".into()), ("polygon", "1".into()), ("corridor", "3@3".into())]);
        assert_eq!((im.shapes[0].name(), im.shapes[3].name()), ("Kashan block", "Kashan corridor"));
        assert_eq!(im.skipped, 1, "the point");
    }

    #[test]
    fn qgc_plan_geofence_survey_corridor_and_path() {
        let im = import_file(&fixture("survey.plan"), 1.0).unwrap();
        assert_eq!(im.format, "plan");
        assert_eq!(kinds(&im), vec![("polygon", "1".into()), ("polygon", "1".into()), ("polygon", "1".into()), ("corridor", "2@1.5".into()), ("corridor", "8@1".into())]);
        assert!(matches!(&im.shapes[4], AreaShape::Corridor { points, .. } if points[0] == [33.95, 51.35]), "home first");
        assert_eq!(im.notes, vec!["fence_exclusion:1".to_string(), "route_added".to_string()]);
        // the circle: 2 km around its centre, never less
        let AreaShape::Polygon { rings, .. } = &im.shapes[1] else { panic!() };
        let d = rings[0].iter().map(|p| waypoints::haversine_km(*p, [34.30, 51.50])).fold(f64::MAX, f64::min);
        assert!((2.0..2.02).contains(&d), "{d}");
    }

    #[test]
    fn route_files_become_corridors() {
        let im = import_file(&fixture("track.gpx"), 4.0).unwrap();
        assert_eq!((im.format.as_str(), kinds(&im)), ("gpx", vec![("corridor", "3@4".into())]));
        assert_eq!(im.shapes[0].name(), "track");
        // a KML with points only: their path
        let t = r#"<kml><Placemark><Point><coordinates>51.4,33.9</coordinates></Point></Placemark><Placemark><Point><coordinates>51.5,34.0</coordinates></Point></Placemark></kml>"#;
        let im = import_text(t, "kml", 2.0).unwrap();
        assert_eq!(kinds(&im), vec![("corridor", "2@2".into())]);
        assert!(im.notes.contains(&"points_only".to_string()));
        assert_eq!(import_text("nothing here", "txt", 1.0).unwrap_err(), "csv_columns");
    }

    #[test]
    fn exports_read_back_the_same() {
        let shapes = vec![
            AreaShape::Polygon { id: "a".into(), name: "آبیک ۱۵ کیلومتر".into(), rings: vec![vec![[36.0, 50.4], [36.0, 50.6], [36.15, 50.6], [36.08, 50.5]], vec![[36.02, 50.45], [36.02, 50.48], [36.04, 50.48]]], buffer_km: 1.5 },
            AreaShape::Corridor { id: "b".into(), name: "کریدور کاشان".into(), points: vec![[33.9, 51.4], [34.2, 51.45]], km: 3.0 },
            AreaShape::Rect { id: "c".into(), name: "box <1>".into(), bbox: [51.0, 33.0, 51.1, 33.1] },
        ];
        let strip = |v: Vec<AreaShape>| -> Vec<AreaShape> {
            v.into_iter()
                .map(|mut s| {
                    match &mut s {
                        AreaShape::Polygon { id, rings, .. } => {
                            id.clear();
                            for r in rings.iter_mut() {
                                if r.len() > 1 && r.first() == r.last() {
                                    r.pop();
                                }
                            }
                        }
                        AreaShape::Corridor { id, .. } | AreaShape::Rect { id, .. } => id.clear(),
                    }
                    s
                })
                .collect()
        };
        let back = import_text(&to_geojson(&shapes), "geojson", 9.0).unwrap();
        assert_eq!(strip(back.shapes), strip(shapes.clone()));
        let k = to_kml("areas", &shapes);
        let back = import_text(&k, "kml", 9.0).unwrap();
        assert_eq!(back.shapes.len(), 3);
        assert_eq!(back.shapes[0].name(), "آبیک ۱۵ کیلومتر");
        let AreaShape::Polygon { rings, buffer_km, .. } = &back.shapes[0] else { panic!() };
        assert_eq!((rings.len(), rings[0].len(), *buffer_km), (2, 5, 1.5));
        assert!(matches!(&back.shapes[1], AreaShape::Corridor { km, .. } if *km == 3.0));
        assert_eq!(back.shapes[2].name(), "box <1>", "names are escaped and read back");
        assert_eq!(maps::region_tiles(&region_of(&shapes[2..]).unwrap(), 15), maps::region_tiles(&region_of(&strip(back.shapes)[2..]).unwrap(), 15), "the box stays the same tiles");
    }

    #[test]
    fn holes_as_rectangles_csv_kml_and_a_list() {
        let (x, y) = (167_650u32, 105_600u32);
        let cols: BTreeMap<u32, Runs> = [(x, vec![[y + 5, y + 9], [y + 20, y + 20]]), (x + 1, vec![[y + 5, y + 9]]), (x + 2, vec![[y + 5, y + 9]]), (x + 4, vec![[y + 5, y + 9]])].into();
        assert_eq!(rects(&cols), vec![[x, x + 2, y + 5, y + 9], [x, x, y + 20, y + 20], [x + 4, x + 4, y + 5, y + 9]]);
        let csv = holes_csv(18, &cols);
        assert_eq!(csv.lines().count(), 4);
        assert!(csv.lines().nth(1).unwrap().starts_with(&format!("18,{x},{},{},{},15,", x + 2, y + 5, y + 9)), "{csv}");
        let k = holes_kml("holes", 18, &cols);
        assert_eq!(k.matches("<Placemark>").count(), 3);
        let back = import_text(&k, "kml", 1.0).unwrap();
        let tiles: u64 = maps::region_tiles(&region_of(&back.shapes).unwrap(), 18).unwrap().values().map(|r| maps::rl_len(r)).sum();
        assert_eq!(tiles, 21, "the KML rectangles are exactly the holes");
        let list = holes_list(18, &cols).unwrap();
        assert_eq!(list.lines().count(), 21);
        assert!(list.starts_with(&format!("18/{x}/{}\n", y + 5)));
    }

    #[test]
    fn named_areas_are_kept_for_any_board() {
        let d = std::env::temp_dir().join(format!("station-areas-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let path = d.join("areas.json");
        let mut s = Store::load(&path);
        let shape = AreaShape::Rect { id: String::new(), name: String::new(), bbox: [51.0, 33.0, 51.1, 33.1] };
        assert!(s.upsert(SavedArea { name: "  ".into(), shapes: vec![shape.clone()], ..Default::default() }, 1.0).is_err());
        assert!(s.upsert(SavedArea { name: "x".into(), ..Default::default() }, 1.0).is_err());
        let a = s.upsert(SavedArea { name: "کریدور کاشان".into(), shapes: vec![shape.clone()], ..Default::default() }, 10.0).unwrap();
        // the same name again replaces it (and keeps when it was made)
        let b = s.upsert(SavedArea { name: "کریدور کاشان".into(), shapes: vec![shape.clone(), shape.clone()], ..Default::default() }, 20.0).unwrap();
        assert_eq!((a.id.clone(), b.created_unix, b.updated_unix), (b.id.clone(), 10.0, 20.0));
        s.upsert(SavedArea { name: "آبیک ۱۵ کیلومتر".into(), shapes: vec![shape], ..Default::default() }, 30.0).unwrap();
        let again = Store::load(&path);
        assert_eq!(again.list().iter().map(|a| (a.name.clone(), a.shapes.len())).collect::<Vec<_>>(), vec![("آبیک ۱۵ کیلومتر".to_string(), 1), ("کریدور کاشان".to_string(), 2)]);
        let mut again = again;
        assert!(again.remove(&a.id).unwrap());
        assert_eq!(Store::load(&path).list().len(), 1);
        assert!(write_export(&d.join("x.exe"), "x").is_err());
        write_export(&d.join("x.kml"), "<kml/>").unwrap();
        assert_eq!(std::fs::read_to_string(d.join("x.kml")).unwrap(), "<kml/>");
        let _ = std::fs::remove_dir_all(&d);
    }
}
