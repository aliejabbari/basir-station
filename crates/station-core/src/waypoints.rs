//! A route from a file: the flight plan or track a map copy should cover.
//!
//! The map page sends the tiles of a corridor around a route. The route of a recording is read on
//! the board; a planned flight comes as a file on this computer, in whatever the planner wrote:
//! QGroundControl `.plan` (JSON, with survey and corridor items), Mission Planner / QGC
//! `QGC WPL 110` text, KML (Point, LineString, LinearRing, gx:Track), GPX (route, track or
//! waypoints) or CSV with latitude/longitude columns. Points come back in file order, in degrees.
//! Points that are not positions (DO_ commands, rows of zeros, out-of-range values) are dropped and
//! counted, never guessed.

use std::path::Path;

use serde::Serialize;
use serde_json::Value;

/// The points of a route file, ready for `Region::Route`.
#[derive(Debug, Clone, Serialize, Default, PartialEq)]
pub struct Waypoints {
    /// plan | wpl | kml | gpx | csv
    pub format: String,
    pub name: String,
    /// [lat, lon] in degrees, in the file's order.
    pub points: Vec<[f64; 2]>,
    /// Entries that held no usable position (commands, zeros, out of range).
    pub skipped: usize,
    /// Path length along the points, km.
    pub length_km: f64,
    /// The longest leg between two consecutive points, km.
    pub longest_leg_km: f64,
    /// West, south, east, north.
    pub bbox: Option<[f64; 4]>,
    /// Codes for the page: `home` (the planned home is the first point), `gpx_wpt_ignored:N`
    /// (a GPX route or track was used, its loose waypoints not), `long_leg` (a leg over 300 km:
    /// check the file).
    pub notes: Vec<String>,
}

const MAX_BYTES: u64 = 64 << 20;

/// Read and parse a route file (format by content, then by extension).
pub fn read_file(path: &Path) -> Result<Waypoints, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() > MAX_BYTES {
        return Err("too_big".into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    if bytes.starts_with(b"PK\x03\x04") {
        return Err("kmz".into());
    }
    let text = String::from_utf8_lossy(&bytes);
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let mut w = parse(&text, &ext)?;
    w.name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(w)
}

/// Parse a route file's text; `ext` (lower case, no dot) breaks ties.
pub fn parse(text: &str, ext: &str) -> Result<Waypoints, String> {
    let t = text.trim_start_matches('\u{feff}').trim_start();
    let (format, raw, skipped, mut notes) = if t.starts_with("QGC WPL") {
        let (p, s) = parse_wpl(t);
        ("wpl", p, s, vec![])
    } else if t.starts_with('{') || ext == "plan" {
        let (p, s, n) = parse_plan(t)?;
        ("plan", p, s, n)
    } else if t.starts_with('<') || ext == "kml" || ext == "gpx" {
        let low = t[..t.len().min(4096)].to_ascii_lowercase();
        if low.contains("<gpx") || ext == "gpx" {
            let (p, s, n) = parse_gpx(t);
            ("gpx", p, s, n)
        } else {
            let (p, s) = parse_kml(t);
            ("kml", p, s, vec![])
        }
    } else {
        let (p, s) = parse_csv(t)?;
        ("csv", p, s, vec![])
    };
    let mut points = Vec::new();
    let mut skipped = skipped;
    for p in raw {
        if valid(p) {
            if points.last() != Some(&p) {
                points.push(p);
            }
        } else {
            skipped += 1;
        }
    }
    if points.is_empty() {
        return Err("no_points".into());
    }
    let mut w = Waypoints { format: format.into(), points, skipped, ..Default::default() };
    let mut bb = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for p in &w.points {
        bb = [bb[0].min(p[1]), bb[1].min(p[0]), bb[2].max(p[1]), bb[3].max(p[0])];
    }
    w.bbox = Some(bb);
    for s in w.points.windows(2) {
        let d = haversine_km(s[0], s[1]);
        w.length_km += d;
        w.longest_leg_km = w.longest_leg_km.max(d);
    }
    if w.longest_leg_km > 300.0 {
        notes.push("long_leg".into());
    }
    w.notes = notes;
    Ok(w)
}

/// A position: finite, inside the Web-Mercator range, and not a zero (the "no position" of planners).
fn valid(p: [f64; 2]) -> bool {
    let [lat, lon] = p;
    lat.is_finite() && lon.is_finite() && lat.abs() <= 85.05 && lon.abs() <= 180.0 && lat != 0.0 && lon != 0.0
}

pub fn haversine_km(a: [f64; 2], b: [f64; 2]) -> f64 {
    let (la1, la2) = (a[0].to_radians(), b[0].to_radians());
    let dla = la2 - la1;
    let dlo = (b[1] - a[1]).to_radians();
    let h = (dla / 2.0).sin().powi(2) + la1.cos() * la2.cos() * (dlo / 2.0).sin().powi(2);
    2.0 * 6371.0088 * h.sqrt().asin()
}

// ───────────────────────────── MAVLink missions ─────────────────────────────

/// MAV_FRAME_MISSION: the item's params are not a position.
const FRAME_MISSION: i64 = 2;

/// A MAVLink command that carries a position the aircraft flies to or over (MAV_CMD_NAV_*:
/// waypoint, loiters, land, takeoff, spline, VTOL...). DO_/CONDITION_ commands do not.
fn is_nav(cmd: i64) -> bool {
    (16..=99).contains(&cmd) || (3000..=3999).contains(&cmd) || cmd == 189 /* DO_LAND_START */
}

/// `QGC WPL 110`: INDEX CURRENT FRAME COMMAND P1 P2 P3 P4 LAT LON ALT AUTOCONTINUE, tab separated
/// (spaces in some files). Row 0 is home in Mission Planner files: kept when it is a position.
fn parse_wpl(t: &str) -> (Vec<[f64; 2]>, usize) {
    let mut pts = Vec::new();
    let mut skipped = 0;
    for line in t.lines().skip(1) {
        let f: Vec<&str> = if line.contains('\t') { line.split('\t').map(str::trim).collect() } else { line.split_whitespace().collect() };
        if f.len() < 11 {
            if !line.trim().is_empty() {
                skipped += 1;
            }
            continue;
        }
        let num = |i: usize| f[i].parse::<f64>().ok();
        let (frame, cmd) = (num(2).unwrap_or(0.0) as i64, num(3).unwrap_or(0.0) as i64);
        match (num(8), num(9)) {
            (Some(lat), Some(lon)) if frame != FRAME_MISSION && is_nav(cmd) => pts.push([lat, lon]),
            _ => skipped += 1,
        }
    }
    (pts, skipped)
}

fn latlon_of(v: &Value) -> Option<[f64; 2]> {
    let a = v.as_array()?;
    Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?])
}

/// QGroundControl `.plan`: mission items (SimpleItem params 5/6 = lat/lon), complex items (survey,
/// corridor scan, structure scan) by the points the aircraft flies, else their outline; the planned
/// home first.
fn parse_plan(t: &str) -> Result<(Vec<[f64; 2]>, usize, Vec<String>), String> {
    let v: Value = serde_json::from_str(t).map_err(|e| format!("json: {e}"))?;
    let mission = v.get("mission").ok_or("not_a_plan")?;
    let mut pts = Vec::new();
    let mut skipped = 0;
    let mut notes = Vec::new();
    if let Some(home) = mission.get("plannedHomePosition").and_then(latlon_of) {
        if valid(home) {
            pts.push(home);
            notes.push("home".into());
        }
    }
    fn simple(it: &Value, pts: &mut Vec<[f64; 2]>, skipped: &mut usize) {
        let frame = it.get("frame").and_then(Value::as_i64).unwrap_or(3);
        let cmd = it.get("command").and_then(Value::as_i64).unwrap_or(16);
        let params = it.get("params").and_then(Value::as_array);
        let p = params.and_then(|p| Some([p.get(4)?.as_f64()?, p.get(5)?.as_f64()?]));
        match p {
            Some(p) if frame != FRAME_MISSION && is_nav(cmd) => pts.push(p),
            _ => *skipped += 1,
        }
    }
    for it in mission.get("items").and_then(Value::as_array).into_iter().flatten() {
        match it.get("type").and_then(Value::as_str) {
            Some("ComplexItem") => {
                let ts = it.get("TransectStyleComplexItem");
                let visual: Vec<[f64; 2]> = ts.and_then(|t| t.get("VisualTransectPoints")).and_then(Value::as_array).map(|a| a.iter().filter_map(latlon_of).collect()).unwrap_or_default();
                if !visual.is_empty() {
                    pts.extend(visual);
                    continue;
                }
                let inner = ts.and_then(|t| t.get("Items")).and_then(Value::as_array);
                if let Some(items) = inner.filter(|a| !a.is_empty()) {
                    for s in items {
                        simple(s, &mut pts, &mut skipped);
                    }
                    continue;
                }
                let outline = it.get("polygon").or_else(|| it.get("polyline")).and_then(Value::as_array);
                let o: Vec<[f64; 2]> = outline.map(|a| a.iter().filter_map(latlon_of).collect()).unwrap_or_default();
                if o.is_empty() {
                    skipped += 1;
                } else {
                    let closed = it.get("polygon").is_some();
                    pts.extend(o.iter().copied());
                    if closed {
                        pts.push(o[0]);
                    }
                }
            }
            _ => simple(it, &mut pts, &mut skipped),
        }
    }
    Ok((pts, skipped, notes))
}

// ───────────────────────────── XML (KML, GPX) ─────────────────────────────

/// The text between every `<…name>` and its closing tag, namespace prefixes ignored.
pub(crate) fn elements<'a>(t: &'a str, name: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = t[at..].find('<') {
        let s = at + i + 1;
        let Some(close) = t[s..].find('>') else { break };
        let tag = &t[s..s + close];
        let bare = tag.split([' ', '\t', '\n', '\r', '/']).next().unwrap_or("");
        let local = bare.rsplit(':').next().unwrap_or("");
        at = s + close + 1;
        if local == name && !tag.starts_with('/') && !tag.ends_with('/') {
            let end_tag = format!("</{bare}>");
            if let Some(e) = t[at..].find(&end_tag) {
                out.push(&t[at..at + e]);
                at += e + end_tag.len();
            }
        }
    }
    out
}

/// Every `<…name …>` start tag, as its attribute text, in document order.
fn start_tags<'a>(t: &'a str, names: &[&'static str]) -> Vec<(&'static str, &'a str)> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = t[at..].find('<') {
        let s = at + i + 1;
        let Some(close) = t[s..].find('>') else { break };
        let tag = &t[s..s + close];
        at = s + close + 1;
        let bare = tag.split([' ', '\t', '\n', '\r', '/']).next().unwrap_or("");
        let local = bare.rsplit(':').next().unwrap_or("");
        if let Some(n) = names.iter().find(|n| **n == local) {
            out.push((*n, tag));
        }
    }
    out
}

fn attr(tag: &str, name: &str) -> Option<f64> {
    let mut at = 0;
    while let Some(i) = tag[at..].find(name) {
        let s = at + i;
        at = s + name.len();
        let before_ok = s == 0 || tag.as_bytes()[s - 1].is_ascii_whitespace();
        let rest = tag[at..].trim_start();
        if !before_ok || !rest.starts_with('=') {
            continue;
        }
        let rest = rest[1..].trim_start();
        let q = rest.chars().next()?;
        if q != '"' && q != '\'' {
            return None;
        }
        let end = rest[1..].find(q)?;
        return rest[1..1 + end].trim().parse().ok();
    }
    None
}

/// KML: every `coordinates` (lon,lat[,alt] tuples) and `gx:coord` (lon lat alt) in document order.
fn parse_kml(t: &str) -> (Vec<[f64; 2]>, usize) {
    let mut pts = Vec::new();
    let mut skipped = 0;
    let body = strip_comments(t);
    let mut items: Vec<(usize, Vec<[f64; 2]>)> = Vec::new();
    for c in elements(&body, "coordinates") {
        let off = c.as_ptr() as usize - body.as_ptr() as usize;
        let mut v = Vec::new();
        for tup in c.split_whitespace() {
            let f: Vec<&str> = tup.split(',').collect();
            match (f.first().and_then(|s| s.parse::<f64>().ok()), f.get(1).and_then(|s| s.parse::<f64>().ok())) {
                (Some(lon), Some(lat)) => v.push([lat, lon]),
                _ => skipped += 1,
            }
        }
        items.push((off, v));
    }
    for c in elements(&body, "coord") {
        let off = c.as_ptr() as usize - body.as_ptr() as usize;
        let f: Vec<f64> = c.split_whitespace().filter_map(|s| s.parse().ok()).collect();
        if f.len() >= 2 {
            items.push((off, vec![[f[1], f[0]]]));
        } else {
            skipped += 1;
        }
    }
    items.sort_by_key(|(o, _)| *o);
    for (_, v) in items {
        pts.extend(v);
    }
    (pts, skipped)
}

pub(crate) fn strip_comments(t: &str) -> String {
    let mut out = String::with_capacity(t.len());
    let mut rest = t;
    while let Some(i) = rest.find("<!--") {
        out.push_str(&rest[..i]);
        match rest[i..].find("-->") {
            Some(e) => rest = &rest[i + e + 3..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

/// GPX: route and track points in order; the loose waypoints only when there is no route or track
/// (they are usually points of interest, not the path).
fn parse_gpx(t: &str) -> (Vec<[f64; 2]>, usize, Vec<String>) {
    let body = strip_comments(t);
    let tags = start_tags(&body, &["wpt", "rtept", "trkpt"]);
    let path = tags.iter().any(|(n, _)| *n != "wpt");
    let mut pts = Vec::new();
    let mut skipped = 0;
    let mut wpt = 0;
    for (n, tag) in tags {
        if path && n == "wpt" {
            wpt += 1;
            continue;
        }
        match (attr(tag, "lat"), attr(tag, "lon")) {
            (Some(lat), Some(lon)) => pts.push([lat, lon]),
            _ => skipped += 1,
        }
    }
    let notes = if wpt > 0 { vec![format!("gpx_wpt_ignored:{wpt}")] } else { vec![] };
    (pts, skipped, notes)
}

// ───────────────────────────── CSV ─────────────────────────────

/// CSV (comma, semicolon or tab): the columns named lat/latitude and lon/lng/long/longitude; without
/// a header, the first two numeric columns as lat, lon.
fn parse_csv(t: &str) -> Result<(Vec<[f64; 2]>, usize), String> {
    let lines: Vec<&str> = t.lines().filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#')).collect();
    let first = *lines.first().ok_or("no_points")?;
    let sep = [',', ';', '\t'].into_iter().max_by_key(|c| first.matches(*c).count()).unwrap_or(',');
    let split = |l: &str| -> Vec<String> { l.split(sep).map(|s| s.trim().trim_matches('"').trim().to_string()).collect() };
    let head = split(first);
    let norm = |s: &str| s.to_ascii_lowercase().replace([' ', '_', '(', ')', '°'], "");
    let find = |names: &[&str]| head.iter().position(|h| names.iter().any(|n| norm(h) == *n || norm(h).starts_with(&format!("{n}deg"))));
    let lat_i = find(&["lat", "latitude", "y_lat", "latdeg"]);
    let lon_i = find(&["lon", "lng", "long", "longitude", "x_lon", "londeg"]);
    let (lat_i, lon_i, skip_head) = match (lat_i, lon_i) {
        (Some(a), Some(b)) => (a, b, true),
        _ => {
            if head.iter().all(|h| h.parse::<f64>().is_err()) {
                return Err("csv_columns".into());
            }
            let nums: Vec<usize> = head.iter().enumerate().filter(|(_, h)| h.parse::<f64>().is_ok()).map(|(i, _)| i).collect();
            if nums.len() < 2 {
                return Err("csv_columns".into());
            }
            (nums[0], nums[1], false)
        }
    };
    let mut pts = Vec::new();
    let mut skipped = 0;
    for l in lines.iter().skip(usize::from(skip_head)) {
        let f = split(l);
        match (f.get(lat_i).and_then(|s| s.parse::<f64>().ok()), f.get(lon_i).and_then(|s| s.parse::<f64>().ok())) {
            (Some(lat), Some(lon)) => pts.push([lat, lon]),
            _ => skipped += 1,
        }
    }
    Ok((pts, skipped))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(name: &str, text: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("waypoints_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, text).unwrap();
        p
    }

    #[test]
    fn qgc_plan_with_survey_and_commands() {
        let plan = r#"{"fileType":"Plan","version":1,"groundStation":"QGroundControl",
          "geoFence":{"circles":[],"polygons":[],"version":2},
          "mission":{"cruiseSpeed":15,"firmwareType":12,"plannedHomePosition":[33.9,51.4,950],
            "items":[
              {"type":"SimpleItem","command":22,"frame":3,"params":[15,0,0,null,33.91,51.41,50],"doJumpId":1},
              {"type":"SimpleItem","command":178,"frame":2,"params":[1,20,-1,0,0,0,0],"doJumpId":2},
              {"type":"SimpleItem","command":16,"frame":3,"params":[0,0,0,null,33.95,51.45,120],"doJumpId":3},
              {"type":"ComplexItem","complexItemType":"survey","polygon":[[34.0,51.5],[34.0,51.6],[34.1,51.6]],
               "TransectStyleComplexItem":{"VisualTransectPoints":[[34.01,51.51],[34.01,51.59],[34.02,51.59]],"Items":[]}},
              {"type":"ComplexItem","complexItemType":"CorridorScan","polyline":[[34.2,51.7],[34.3,51.8]],"TransectStyleComplexItem":{"Items":[]}},
              {"type":"SimpleItem","command":21,"frame":3,"params":[0,0,0,null,0,0,0]}
            ]},
          "rallyPoints":{"points":[],"version":2}}"#;
        let w = read_file(&write("m.plan", plan)).unwrap();
        assert_eq!(w.format, "plan");
        assert_eq!(w.points, vec![[33.9, 51.4], [33.91, 51.41], [33.95, 51.45], [34.01, 51.51], [34.01, 51.59], [34.02, 51.59], [34.2, 51.7], [34.3, 51.8]]);
        assert_eq!(w.skipped, 2, "DO_CHANGE_SPEED and the zero land");
        assert_eq!(w.notes, vec!["home".to_string()]);
        assert!(w.length_km > 40.0 && w.length_km < 80.0, "{}", w.length_km);
        assert_eq!(w.bbox, Some([51.4, 33.9, 51.8, 34.3]));
    }

    #[test]
    fn mission_planner_wpl() {
        let t = "QGC WPL 110\n0\t1\t0\t16\t0\t0\t0\t0\t33.900000\t51.400000\t950.000000\t1\n1\t0\t3\t22\t0\t0\t0\t0\t0\t0\t50\t1\n2\t0\t3\t16\t0\t0\t0\t0\t33.95\t51.45\t120\t1\n3\t0\t2\t178\t1\t20\t0\t0\t0\t0\t0\t1\n4\t0\t3\t16\t0\t0\t0\t0\t34.0\t51.5\t120\t1\n5 0 3 16 0 0 0 0 34.1 51.6 120 1\n";
        let w = read_file(&write("m.waypoints", t)).unwrap();
        assert_eq!(w.format, "wpl");
        assert_eq!(w.points, vec![[33.9, 51.4], [33.95, 51.45], [34.0, 51.5], [34.1, 51.6]]);
        assert_eq!(w.skipped, 2, "takeoff without a position and DO_CHANGE_SPEED");
    }

    #[test]
    fn kml_points_lines_and_tracks() {
        let t = r#"<?xml version="1.0" encoding="UTF-8"?>
<kml xmlns="http://www.opengis.net/kml/2.2" xmlns:gx="http://www.google.com/kml/ext/2.2"><Document>
 <Placemark><name>start</name><Point><coordinates>51.40,33.90,0</coordinates></Point></Placemark>
 <!-- <Placemark><Point><coordinates>10,10</coordinates></Point></Placemark> -->
 <Placemark><LineString><tessellate>1</tessellate><coordinates>
   51.45,33.95,100 51.50,34.00,100
   51.55,34.05
 </coordinates></LineString></Placemark>
 <Placemark><gx:Track><when>2026-01-01T00:00:00Z</when><gx:coord>51.6 34.1 120</gx:coord><gx:coord>51.7 34.2 120</gx:coord></gx:Track></Placemark>
 <Placemark><Point><kml:coordinates>0,0,0</kml:coordinates></Point></Placemark>
</Document></kml>"#;
        let w = read_file(&write("r.kml", t)).unwrap();
        assert_eq!(w.format, "kml");
        assert_eq!(w.points, vec![[33.9, 51.4], [33.95, 51.45], [34.0, 51.5], [34.05, 51.55], [34.1, 51.6], [34.2, 51.7]]);
        assert_eq!(w.skipped, 1, "the zero point");
    }

    #[test]
    fn gpx_track_route_and_waypoints() {
        let t = r#"<?xml version="1.0"?><gpx version="1.1" creator="x" xmlns="http://www.topografix.com/GPX/1/1">
 <wpt lat="35.0" lon="52.0"><name>poi</name></wpt>
 <rte><rtept lat="33.9" lon="51.4"/><rtept lon='51.5' lat='34.0'></rtept></rte>
 <trk><trkseg><trkpt lat="34.1" lon="51.6"><ele>1000</ele></trkpt><trkpt lat="99" lon="51.7"/></trkseg></trk></gpx>"#;
        let w = read_file(&write("r.gpx", t)).unwrap();
        assert_eq!(w.format, "gpx");
        assert_eq!(w.points, vec![[33.9, 51.4], [34.0, 51.5], [34.1, 51.6]]);
        assert_eq!(w.skipped, 1, "lat 99");
        assert_eq!(w.notes, vec!["gpx_wpt_ignored:1".to_string()]);
        let only = parse(r#"<gpx><wpt lat="33.9" lon="51.4"/><wpt lat="34" lon="51.5"/></gpx>"#, "gpx").unwrap();
        assert_eq!(only.points.len(), 2, "waypoints alone are the route");
    }

    #[test]
    fn csv_with_and_without_header() {
        let w = read_file(&write("p.csv", "name;Longitude;Latitude;alt\nA;51,4;33.9;0\nB;51.45;33.95;10\nC;51.5;34.0;10\n# note\nD;x;y;0\n")).unwrap();
        assert_eq!(w.format, "csv");
        assert_eq!(w.points, vec![[33.95, 51.45], [34.0, 51.5]], "a decimal comma is not a number");
        assert_eq!(w.skipped, 2);
        let w = parse("lat_deg,lon_deg\n33.9,51.4\n34.0,51.5\n", "csv").unwrap();
        assert_eq!(w.points.len(), 2);
        let w = parse("33.9,51.4,100\n34.0,51.5,100\n0,0,0\n", "txt").unwrap();
        assert_eq!((w.points.len(), w.skipped), (2, 1));
        assert_eq!(parse("a,b\nx,y\n", "csv").unwrap_err(), "csv_columns");
    }

    #[test]
    fn nothing_usable_and_long_legs() {
        assert_eq!(parse("QGC WPL 110\n0\t1\t0\t16\t0\t0\t0\t0\t0\t0\t0\t1\n", "").unwrap_err(), "no_points");
        let w = parse("lat,lon\n33.9,51.4\n36.0,59.6\n", "csv").unwrap();
        assert!(w.longest_leg_km > 300.0 && w.notes.contains(&"long_leg".to_string()));
        assert_eq!(read_file(&write("k.kmz", "PK\x03\x04zip")).unwrap_err(), "kmz");
    }
}
