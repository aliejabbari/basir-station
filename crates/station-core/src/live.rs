//! Live telemetry: BASIR's own JSONL stream, as the Masih bridge serves it on the board
//! (`masih_web_bridge.py`, `GET /events` on port 8765), read through an SSH tunnel.
//!
//! Two message types arrive, mixed: `status` from the serial-HIL loop (one per MOHAJER packet
//! consumed, plus a heartbeat while waiting) and `telemetry` from Masih (`ui_serial.telemetry_hz`).
//! The MOHAJER link is judged from the packet *counter* in `status` against time, never from
//! the frame counter: a stuck or replayed frame counter used to make the old station call a
//! healthy link dead. Everything is condensed into a `LiveView` a few times a second.

use std::collections::{BTreeMap, VecDeque};

use serde::Serialize;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

use crate::error::{Error, ErrorInfo, Result};

pub const BRIDGE_PORT: u16 = 8765;

/// Read the bridge's SSE stream from `io` (already connected to the bridge), calling
/// `on_msg` for every JSON message, until the stream ends or `on_msg` returns false.
pub async fn read_events<S, F>(io: S, mut on_msg: F) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
    F: FnMut(Value) -> bool,
{
    let mut io = BufReader::new(io);
    io.get_mut()
        .write_all(b"GET /events HTTP/1.1\r\nHost: localhost\r\nAccept: text/event-stream\r\nCache-Control: no-cache\r\n\r\n")
        .await?;
    io.get_mut().flush().await?;
    let mut line = String::new();
    // status line and headers
    let n = io.read_line(&mut line).await?;
    if n == 0 {
        return Err(Error::Other("the Masih bridge closed the connection".into()));
    }
    if !line.contains(" 200") {
        return Err(Error::Other(format!("the Masih bridge answered: {}", line.trim())));
    }
    loop {
        line.clear();
        if io.read_line(&mut line).await? == 0 {
            return Ok(());
        }
        if line.trim().is_empty() {
            break;
        }
    }
    let mut data = String::new();
    loop {
        line.clear();
        if io.read_line(&mut line).await? == 0 {
            return Ok(());
        }
        let l = line.trim_end_matches(['\r', '\n']);
        if l.is_empty() {
            if !data.is_empty() {
                if let Ok(v) = serde_json::from_str::<Value>(&data) {
                    if !on_msg(v) {
                        return Ok(());
                    }
                }
                data.clear();
            }
            continue;
        }
        if let Some(d) = l.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(d.trim_start());
        }
        // ": keepalive" comments and other fields are ignored
    }
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
pub struct TrackPoint {
    pub t: f64,
    pub lat: f64,
    pub lon: f64,
    /// 0 = INS (MOHAJER's position), 1 = corrected by a match, 2 = raw match
    pub kind: u8,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct LiveView {
    pub streaming: bool,
    pub since_unix: Option<f64>,
    pub status: Option<Value>,
    pub telemetry: Option<Value>,
    pub status_age_s: Option<f64>,
    pub telemetry_age_s: Option<f64>,
    /// MOHAJER packets per second, from the packet counter.
    pub mohajer_hz: Option<f64>,
    pub serial_kbps: Option<f64>,
    pub invalid_per_s: Option<f64>,
    pub telemetry_hz: Option<f64>,
    /// Share of telemetry frames in the last 30 s with a match.
    pub match_ratio: Option<f64>,
    /// Status phases seen in the last 10 s, with counts ("MOHAJER rx", "waiting MOHAJER…", ...).
    pub phases: BTreeMap<String, u32>,
    /// Track points added since the previous view.
    pub new_points: Vec<TrackPoint>,
    pub messages: u64,
    /// Why there is no stream (the bridge is down, the tunnel failed, ...).
    pub error: Option<ErrorInfo>,
}

/// Turns the message stream into rates and a track. `now` is the station clock (Unix s).
#[derive(Default)]
pub struct Aggregator {
    since: Option<f64>,
    last_status: Option<(f64, Value)>,
    last_tel: Option<(f64, Value)>,
    counters: VecDeque<(f64, f64, f64, f64)>,
    tel_times: VecDeque<(f64, bool)>,
    phases: VecDeque<(f64, String)>,
    pending: Vec<TrackPoint>,
    last_point: Option<(f64, f64, u8)>,
    messages: u64,
}

fn num(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(|x| x.as_f64()).filter(|x| x.is_finite())
}

fn valid_ll(lat: Option<f64>, lon: Option<f64>) -> Option<(f64, f64)> {
    match (lat, lon) {
        (Some(a), Some(b)) if a.abs() > 1e-6 && b.abs() > 1e-6 && a.abs() <= 90.0 && b.abs() <= 180.0 => Some((a, b)),
        _ => None,
    }
}

impl Aggregator {
    pub fn push(&mut self, now: f64, msg: Value) {
        self.since.get_or_insert(now);
        self.messages += 1;
        match msg.get("type").and_then(|t| t.as_str()) {
            Some("status") => {
                let pk = num(&msg, "mohajer_packets_rx").unwrap_or(0.0);
                let by = num(&msg, "serial_bytes_rx").unwrap_or(0.0);
                let inv = num(&msg, "link_invalid_frames").unwrap_or(0.0);
                // a restarted BASIR starts its counters at zero again
                if let Some(&(_, p0, _, _)) = self.counters.back() {
                    if pk < p0 {
                        self.counters.clear();
                    }
                }
                self.counters.push_back((now, pk, by, inv));
                if let Some(p) = msg.get("state").and_then(|s| s.as_str()) {
                    self.phases.push_back((now, p.to_string()));
                }
                self.last_status = Some((now, msg));
            }
            Some("telemetry") => {
                let matched = msg.get("match").and_then(|m| m.as_bool()).unwrap_or(false);
                self.tel_times.push_back((now, matched));
                let ins = valid_ll(num(&msg, "ins_lat"), num(&msg, "ins_lon"));
                let cor = if msg.get("has_corrected").and_then(|x| x.as_bool()).unwrap_or(false) {
                    valid_ll(num(&msg, "corrected_lat"), num(&msg, "corrected_lon"))
                } else {
                    None
                };
                if let Some((lat, lon)) = ins {
                    self.add_point(now, lat, lon, 0);
                }
                if matched {
                    if let Some((lat, lon)) = cor {
                        self.add_point(now, lat, lon, 1);
                    }
                }
                self.last_tel = Some((now, msg));
            }
            _ => {}
        }
        self.trim(now);
    }

    fn add_point(&mut self, t: f64, lat: f64, lon: f64, kind: u8) {
        // INS points thinned to one per 0.5 s or 1 m; match points always kept
        if kind == 0 {
            if let Some((plat, plon, _)) = self.last_point.filter(|p| p.2 == 0) {
                let d = ((lat - plat) * 111_000.0).hypot((lon - plon) * 111_000.0 * lat.to_radians().cos());
                if d < 1.0 && self.pending.last().map(|p| t - p.t < 0.5).unwrap_or(false) {
                    return;
                }
            }
            self.last_point = Some((lat, lon, 0));
        }
        self.pending.push(TrackPoint { t, lat, lon, kind });
        if self.pending.len() > 4000 {
            self.pending.drain(..1000);
        }
    }

    fn trim(&mut self, now: f64) {
        while self.counters.front().map(|c| now - c.0 > 5.0).unwrap_or(false) && self.counters.len() > 2 {
            self.counters.pop_front();
        }
        while self.tel_times.front().map(|c| now - c.0 > 30.0).unwrap_or(false) {
            self.tel_times.pop_front();
        }
        while self.phases.front().map(|c| now - c.0 > 10.0).unwrap_or(false) {
            self.phases.pop_front();
        }
    }

    /// The view at `now`; takes the new track points.
    pub fn view(&mut self, now: f64, streaming: bool) -> LiveView {
        self.trim(now);
        let mut v = LiveView { streaming, since_unix: self.since, messages: self.messages, ..Default::default() };
        if let Some((t, s)) = &self.last_status {
            v.status_age_s = Some(now - t);
            v.status = Some(s.clone());
        }
        if let Some((t, s)) = &self.last_tel {
            v.telemetry_age_s = Some(now - t);
            v.telemetry = Some(s.clone());
        }
        // rates over the counter window; a silent link reads 0, not "unknown"
        if let (Some(a), Some(b)) = (self.counters.front(), self.counters.back()) {
            let dt = (b.0 - a.0).max(now - a.0).max(1e-3);
            if now - a.0 >= 1.0 || self.counters.len() >= 2 {
                v.mohajer_hz = Some(((b.1 - a.1) / dt).max(0.0));
                v.serial_kbps = Some(((b.2 - a.2) * 8.0 / 1000.0 / dt).max(0.0));
                v.invalid_per_s = Some(((b.3 - a.3) / dt).max(0.0));
            }
        }
        if let Some(first) = self.tel_times.front() {
            let span = (now - first.0).max(1e-3);
            let recent = self.tel_times.iter().filter(|x| now - x.0 <= 5.0).count();
            v.telemetry_hz = Some(recent as f64 / span.min(5.0));
            let m = self.tel_times.iter().filter(|x| x.1).count();
            v.match_ratio = Some(m as f64 / self.tel_times.len() as f64);
        }
        for (_, p) in &self.phases {
            *v.phases.entry(p.clone()).or_default() += 1;
        }
        v.new_points = std::mem::take(&mut self.pending);
        v
    }
}

// ─────────────────────────────── demo ───────────────────────────────

/// A synthetic BASIR that flies the Kashan_2 route recorded in the fixture run.
pub struct DemoFeed {
    track: Vec<(f64, f64, f64)>,
    i: usize,
    packets: f64,
    bytes: f64,
    frame: u64,
}

const DEMO_TRACK: &str = include_str!("../../../fixtures/demo_track.json");

impl Default for DemoFeed {
    fn default() -> Self {
        let track: Vec<(f64, f64, f64)> = serde_json::from_str::<Vec<[f64; 3]>>(DEMO_TRACK)
            .map(|v| v.into_iter().map(|p| (p[0], p[1], p[2])).collect())
            .unwrap_or_default();
        DemoFeed { track, i: 0, packets: 0.0, bytes: 0.0, frame: 162_000 }
    }
}

impl DemoFeed {
    /// The messages of the next `dt` seconds.
    pub fn step(&mut self, dt: f64) -> Vec<Value> {
        let mut out = Vec::new();
        if self.track.is_empty() {
            return out;
        }
        self.packets += 100.0 * dt;
        self.bytes += 6800.0 * dt;
        self.frame += (100.0 * dt) as u64;
        out.push(serde_json::json!({
            "type": "status", "state": "MOHAJER rx", "frame": self.frame, "match": false,
            "mohajer_packets_rx": self.packets.round(), "serial_bytes_rx": self.bytes.round(),
            "streamer_state": 1, "matchers_loaded": true, "enabled_matchers": 1, "dataset_hit": true,
            "image_found": true, "duplicate_fc": false, "coalescing_active": false,
            "link_invalid_frames": 0, "camera_miss_count": 0, "camera_restart_count": 0, "camera_error": ""
        }));
        self.i = (self.i + 1) % self.track.len();
        let (lat, lon, agl) = self.track[self.i];
        let matched = self.i % 10 < 7;
        let e = 0.00004 * ((self.i as f64) / 7.0).sin();
        out.push(serde_json::json!({
            "type": "telemetry", "state": if matched { "TRACKING" } else { "LOST_WAIT" }, "frame": self.frame,
            "match": matched, "matcher": "loma_trt", "ins_lat": lat + e, "ins_lon": lon - e, "ins_alt": agl + 900.0,
            "has_ins_raw": true, "ins_raw_lat": lat + e, "ins_raw_lon": lon - e, "ins_raw_alt": agl + 900.0,
            "has_raw": matched, "raw_lat": lat, "raw_lon": lon, "has_corrected": matched,
            "corrected_lat": lat, "corrected_lon": lon, "offset_n": e * 111000.0, "offset_e": -e * 92000.0,
            "stable_matches": if matched { 12 } else { 0 }, "seconds_since_match": if matched { 0.3 } else { 2.1 },
            "camera_serial_dt_ms": 4.6, "agl_m": agl, "search_radius": 0.0, "ins_jumps": 0
        }));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rates_come_from_the_packet_counter() {
        let mut a = Aggregator::default();
        for i in 0..=20 {
            let t = 100.0 + i as f64 * 0.1;
            a.push(t, json!({"type": "status", "state": "MOHAJER rx", "frame": 7, "mohajer_packets_rx": i * 10, "serial_bytes_rx": i * 680, "link_invalid_frames": 0}));
        }
        let v = a.view(102.0, true);
        assert!((v.mohajer_hz.unwrap() - 100.0).abs() < 1.0, "{:?}", v.mohajer_hz);
        assert!((v.serial_kbps.unwrap() - 54.4).abs() < 1.0, "{:?}", v.serial_kbps);
        assert_eq!(v.phases["MOHAJER rx"], 21);
        // a frozen frame counter does not matter; a frozen packet counter does
        let mut b = Aggregator::default();
        for i in 0..=20 {
            b.push(200.0 + i as f64 * 0.1, json!({"type": "status", "state": "waiting MOHAJER…", "frame": 7, "mohajer_packets_rx": 500}));
        }
        assert_eq!(b.view(202.0, true).mohajer_hz, Some(0.0));
    }

    #[test]
    fn telemetry_track_and_match_ratio() {
        let mut a = Aggregator::default();
        for i in 0..10 {
            let m = i % 2 == 0;
            a.push(10.0 + i as f64 * 0.05, json!({"type": "telemetry", "match": m, "ins_lat": 33.9 + i as f64 * 1e-4, "ins_lon": 51.5,
                "has_corrected": m, "corrected_lat": 33.9, "corrected_lon": 51.5}));
        }
        let v = a.view(10.5, true);
        assert_eq!(v.match_ratio, Some(0.5));
        assert_eq!(v.new_points.iter().filter(|p| p.kind == 1).count(), 5);
        assert!(v.new_points.iter().filter(|p| p.kind == 0).count() >= 9);
        assert!(a.view(10.6, true).new_points.is_empty(), "points are handed over once");
    }

    #[tokio::test]
    async fn reads_the_bridge_stream() {
        let (client, mut server) = tokio::io::duplex(4096);
        tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            let mut req = vec![0u8; 512];
            let n = server.read(&mut req).await.unwrap();
            assert!(String::from_utf8_lossy(&req[..n]).starts_with("GET /events"));
            server
                .write_all(b"HTTP/1.0 200 OK\r\nContent-Type: text/event-stream\r\n\r\ndata: {\"type\":\"status\",\"mohajer_packets_rx\":5}\n\n: keepalive\n\ndata: {\"type\":\"telemetry\",\"match\":true}\n\n")
                .await
                .unwrap();
        });
        let mut got = Vec::new();
        read_events(client, |v| {
            got.push(v["type"].as_str().unwrap_or("").to_string());
            true
        })
        .await
        .unwrap();
        assert_eq!(got, vec!["status", "telemetry"]);
    }

    #[test]
    fn demo_feed_moves() {
        let mut d = DemoFeed::default();
        let mut a = Aggregator::default();
        for i in 0..30 {
            for m in d.step(0.25) {
                a.push(i as f64 * 0.25, m);
            }
        }
        let v = a.view(7.5, true);
        assert!(v.mohajer_hz.unwrap() > 90.0);
        assert!(!v.new_points.is_empty());
    }
}
