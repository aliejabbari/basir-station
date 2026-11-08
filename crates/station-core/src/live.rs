//! Live telemetry: BASIR's own JSONL stream, as the Masih bridge serves it on the board
//! (`masih_web_bridge.py`, `GET /events` on port 8765), read through an SSH tunnel.
//!
//! Two message types arrive, mixed: `status` from the serial-HIL loop (one per MOHAJER packet
//! consumed, plus a heartbeat while waiting) and `telemetry` from Masih (`ui_serial.telemetry_hz`).
//! The MOHAJER link is judged from the packet *counter* in `status` against time, never from
//! the frame counter: a stuck or replayed frame counter used to make the old station call a
//! healthy link dead. Everything is condensed into a `LiveView` ten times a second, with the
//! ground-control picture of the run (`crate::ground`) in `ground`.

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
                if let Some(v) = parse_payload(&data) {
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
    pub messages: u64,
    /// Why there is no stream (the bridge is down, the tunnel failed, ...).
    pub error: Option<ErrorInfo>,
    /// The ground-control picture of the run: input, camera footprint, matches, the sent fix.
    pub ground: Option<crate::ground::GroundView>,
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
    messages: u64,
}

fn num(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(|x| x.as_f64()).filter(|x| x.is_finite())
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
                self.last_tel = Some((now, msg));
            }
            _ => {}
        }
        self.trim(now);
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

    /// The view at `now`.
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
        v
    }
}

/// One SSE `data:` payload. BASIR prints a non-finite double as `nan`/`inf` and the bridge's Python
/// re-emits what it parsed as `NaN`/`Infinity`; neither is JSON, so such a value reads as null
/// instead of costing the whole message.
pub fn parse_payload(data: &str) -> Option<Value> {
    if let Ok(v) = serde_json::from_str::<Value>(data) {
        return Some(v);
    }
    const BARE: [&str; 8] = ["-Infinity", "Infinity", "-NaN", "NaN", "-nan", "nan", "-inf", "inf"];
    let mut out = String::with_capacity(data.len());
    let mut in_str = false;
    let mut escaped = false;
    let mut i = 0;
    while i < data.len() {
        let c = data[i..].chars().next()?;
        if in_str {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
            i += c.len_utf8();
            continue;
        }
        if c == '"' {
            in_str = true;
        } else if let Some(t) = BARE.iter().find(|t| data[i..].starts_with(**t)) {
            out.push_str("null");
            i += t.len();
            continue;
        }
        out.push(c);
        i += c.len_utf8();
    }
    serde_json::from_str::<Value>(&out).ok()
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
    fn telemetry_match_ratio() {
        let mut a = Aggregator::default();
        for i in 0..10 {
            let m = i % 2 == 0;
            a.push(10.0 + i as f64 * 0.05, json!({"type": "telemetry", "match": m, "ins_lat": 33.9 + i as f64 * 1e-4, "ins_lon": 51.5,
                "has_corrected": m, "corrected_lat": 33.9, "corrected_lon": 51.5}));
        }
        let v = a.view(10.5, true);
        assert_eq!(v.match_ratio, Some(0.5));
        assert!(v.telemetry.is_some() && v.telemetry_age_s.unwrap() < 0.1);
    }

    #[test]
    fn a_nan_costs_the_value_not_the_message() {
        let v = parse_payload(r#"{"type":"telemetry","ins_lat":nan,"agl_m":-inf,"note":"nan \"inf\" waiting MOHAJER…","x":NaN,"y":Infinity,"z":1.5}"#).unwrap();
        assert!(v["ins_lat"].is_null() && v["agl_m"].is_null() && v["x"].is_null() && v["y"].is_null());
        assert_eq!(v["note"], "nan \"inf\" waiting MOHAJER…", "strings are left alone, UTF-8 too");
        assert_eq!(v["z"], 1.5);
        assert!(parse_payload("{broken").is_none());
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

}
