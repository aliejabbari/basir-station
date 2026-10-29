//! Recordings: what a board saved of a flight or a test, whether it flew, whether it is whole,
//! and which one is worth running a HIL on.
//!
//! The probe reads the rows of each recording (`model::RunAnalysis`); this module turns those
//! numbers into the verdict the operator reads. Nothing here trusts a folder name or a file's
//! modification time: the board's clock resets at boot, so the only reliable order on one board
//! is the counter in the folder name, and the only reliable facts are inside the rows.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{Value, json};

use crate::model::{RunAnalysis, RunEntry, RunRoot};

/// A recording shorter than this many rows is nothing to replay.
pub const MIN_ROWS: u64 = 100;
/// Images or packets in fewer than this share of the rows make the recording partial.
pub const WHOLE_SHARE: f64 = 0.95;
/// The log kept being written this long after the frame log stopped: the disk filled.
pub const STOPPED_EARLY_S: f64 = 600.0;
/// A flight shorter than this is a hop, worth saying so.
pub const SHORT_FLIGHT_S: f64 = 600.0;
/// Seconds of vibration on the ground that make a run an engine test.
pub const GROUND_RUN_S: f64 = 120.0;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Quality {
    /// Images and MOHAJER packets for (nearly) every row.
    Complete,
    /// Some rows have no image.
    MissingImages,
    /// Camera frames but (almost) no MOHAJER packets: nothing to replay.
    ImagesOnly,
    /// Too few rows to be anything.
    Empty,
    /// Not analysed yet.
    Unknown,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Position {
    Yes,
    Partial,
    None,
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
pub struct Note {
    pub code: &'static str,
    pub params: BTreeMap<String, Value>,
}

fn note(code: &'static str, params: Value) -> Note {
    let params = match params {
        Value::Object(m) => m.into_iter().collect(),
        _ => BTreeMap::new(),
    };
    Note { code, params }
}

#[derive(Debug, Clone, Serialize)]
pub struct Verdict {
    pub analyzed: bool,
    /// None until the rows have been read.
    pub flew: Option<bool>,
    pub quality: Quality,
    /// Rows a HIL can use: those with an image (the dataset adapter skips the rest).
    pub usable: u64,
    /// Could a serial HIL be run on it: a frame counter on enough rows, and images.
    pub hil_ready: bool,
    pub position: Position,
    pub notes: Vec<Note>,
    /// For ranking only.
    pub score: i64,
}

impl Verdict {
    fn unknown(e: &RunEntry) -> Verdict {
        // a BASIR run with neither a frame table nor images ran without the live camera: nothing in it
        // can be replayed, and it needs no reading to say so
        let no_frames = e.kind == "basir" && !e.files.contains_key("frames_log.tsv") && e.images == 0;
        let empty = no_frames || (!e.got_mohajer_data() && e.images == 0);
        Verdict {
            analyzed: false,
            flew: None,
            quality: if empty { Quality::Empty } else { Quality::Unknown },
            usable: 0,
            hil_ready: false,
            position: Position::Unknown,
            notes: if no_frames { vec![note("not_recorded", json!({}))] } else { vec![] },
            score: 0,
        }
    }
}

pub fn verdict(e: &RunEntry, a: Option<&RunAnalysis>) -> Verdict {
    let Some(a) = a.filter(|a| a.error.is_none() && a.kind != "unknown") else {
        let mut v = Verdict::unknown(e);
        if let Some(err) = a.and_then(|a| a.error.clone()) {
            if err.starts_with("no frames_log.tsv") {
                // a run made without the live camera: nothing in it can be replayed
                v.quality = Quality::Empty;
                v.notes.push(note("not_recorded", json!({})));
            } else {
                v.notes.push(note("analysis_failed", json!({"error": err})));
            }
        }
        return v;
    };
    let rows = a.rows;
    let mut notes = Vec::new();
    let packet_share = if rows > 0 { a.packet_rows as f64 / rows as f64 } else { 0.0 };
    let image_share = if rows > 0 { (a.images as f64 / rows as f64).min(1.0) } else { 0.0 };
    let quality = if rows < MIN_ROWS {
        Quality::Empty
    } else if packet_share < 0.05 {
        Quality::ImagesOnly
    } else if image_share < WHOLE_SHARE || packet_share < WHOLE_SHARE {
        Quality::MissingImages
    } else {
        Quality::Complete
    };
    let usable = a.images.min(rows);
    let position = if rows == 0 {
        Position::Unknown
    } else {
        let s = a.nav as f64 / rows as f64;
        if s >= 0.9 {
            Position::Yes
        } else if s >= 0.05 {
            Position::Partial
        } else {
            Position::None
        }
    };
    let hil_ready = rows >= MIN_ROWS && packet_share >= 0.5 && usable >= MIN_ROWS && a.fc_lo.is_some() && a.fc_hi > a.fc_lo;
    if quality == Quality::MissingImages && image_share < WHOLE_SHARE {
        notes.push(note("images_missing", json!({"rows": rows, "images": a.images, "pct": (image_share * 100.0).round()})));
    }
    if quality == Quality::MissingImages && packet_share < WHOLE_SHARE {
        notes.push(note("packets_missing", json!({"rows": rows, "packets": a.packet_rows, "pct": (packet_share * 100.0).round()})));
    }
    if a.log_gap_s.map(|g| g > STOPPED_EARLY_S).unwrap_or(false) {
        notes.push(note("stopped_early", json!({"gap_s": a.log_gap_s})));
    }
    let flight = a.window.as_ref();
    if !a.flew && a.vibration_s >= GROUND_RUN_S {
        notes.push(note("ground_run", json!({"vibration_s": a.vibration_s})));
    }
    if let Some(w) = flight {
        if w.flight_s < SHORT_FLIGHT_S {
            notes.push(note("short_flight", json!({"flight_s": w.flight_s})));
        }
        if w.basis == "imu" {
            notes.push(note("flight_from_vibration", json!({})));
        }
    }
    if position == Position::None && rows >= MIN_ROWS {
        notes.push(note("no_position", json!({})));
    }
    let mut score: i64 = 0;
    if a.flew {
        score += 100;
    }
    if hil_ready {
        score += 100;
    }
    score += match quality {
        Quality::Complete => 50,
        Quality::MissingImages => (20.0 * image_share.min(packet_share)) as i64,
        _ => 0,
    };
    if position == Position::Yes {
        score += 30;
    }
    if let Some(w) = flight {
        score += (w.flight_s / 60.0).min(60.0) as i64;
    }
    Verdict { analyzed: true, flew: Some(a.flew), quality, usable, hil_ready, position, notes, score }
}

#[derive(Debug, Clone, Serialize)]
pub struct RecordingView {
    pub entry: RunEntry,
    pub analysis: Option<RunAnalysis>,
    pub verdict: Verdict,
    /// The best recording to run a HIL on, among those analysed.
    pub recommended: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct RecordingRoot {
    pub root: String,
    pub kind: String,
    pub empty: u32,
    pub truncated: bool,
    pub items: Vec<RecordingView>,
}

/// What an analysis was made from: a recording that changed (more frames, another size) is
/// analysed again.
pub fn signature(e: &RunEntry) -> String {
    format!("{}|{}|{}|{}", e.path, e.mtime.unwrap_or(0), e.images, e.total_file_bytes())
}

/// The recordings of a board, newest first within each folder, with the analyses found in `cache`.
pub fn views(roots: &[RunRoot], cache: &BTreeMap<String, RunAnalysis>) -> Vec<RecordingRoot> {
    let mut out: Vec<RecordingRoot> = roots
        .iter()
        .filter(|r| r.exists && (!r.runs.is_empty() || r.empty > 0))
        .map(|r| {
            let mut items: Vec<RecordingView> = r
                .runs
                .iter()
                .map(|e| {
                    let analysis = cache.get(&signature(e)).cloned();
                    let verdict = verdict(e, analysis.as_ref());
                    RecordingView { entry: e.clone(), analysis, verdict, recommended: false }
                })
                .collect();
            items.sort_by(|a, b| b.entry.seq().cmp(&a.entry.seq()).then_with(|| b.entry.name.cmp(&a.entry.name)));
            RecordingRoot { root: r.root.clone(), kind: r.kind.clone(), empty: r.empty, truncated: r.truncated, items }
        })
        .collect();
    // the best flight among the analysed ones; of equal scores the later recording
    let mut best: Option<(i64, u64, usize, usize)> = None;
    for (ri, root) in out.iter().enumerate() {
        for (ii, it) in root.items.iter().enumerate() {
            let v = &it.verdict;
            if v.analyzed && v.flew == Some(true) && v.hil_ready {
                let key = (v.score, it.entry.seq(), ri, ii);
                if best.map(|b| (key.0, key.1) > (b.0, b.1)).unwrap_or(true) {
                    best = Some(key);
                }
            }
        }
    }
    if let Some((_, _, ri, ii)) = best {
        out[ri].items[ii].recommended = true;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::FlightWindow;

    fn entry(name: &str, kind: &str, images: u64) -> RunEntry {
        RunEntry { name: name.into(), path: format!("/x/{name}"), kind: kind.into(), images, mtime: Some(1), ..Default::default() }
    }

    fn window(takeoff: f64, flight: f64, basis: &str) -> Option<FlightWindow> {
        Some(FlightWindow { takeoff_s: takeoff, landing_s: takeoff + flight, flight_s: flight, basis: basis.into() })
    }

    /// The four recordings of the Hadi tests (1405-07-27/28), as the probe read them.
    fn real(name: &str) -> (RunEntry, RunAnalysis) {
        match name {
            // 2PORT Test2: flew from minute 4, the disk filled at minute 25, BASIR kept running 33 min more
            "run_163" => (
                entry("run_20260829_093717_163", "basir", 14432),
                RunAnalysis { kind: "basir_run".into(), rows: 14425, paired: 14425, images: 14432, packet_rows: 14425,
                    fc_lo: Some(3594), fc_hi: Some(147632), nav: 13638, pos_source: Some("fus".into()), minutes: 25.0,
                    log_gap_s: Some(1997.0), window: window(250.0, 1250.0, "nav"), vibration_s: 1310.0,
                    evidence: vec!["nav".into()], flew: true, ..Default::default() },
            ),
            // 2PORT Test1: an engine run on the ground, the INS drifting to 150 m/s on the bench
            "run_140" => (
                entry("run_20260829_093717_140", "basir", 7661),
                RunAnalysis { kind: "basir_run".into(), rows: 7625, paired: 7625, images: 7661, packet_rows: 7625,
                    fc_lo: Some(3540), fc_hi: Some(79721), nav: 6480, minutes: 13.1, log_gap_s: Some(0.0),
                    window: None, vibration_s: 400.0, flew: false, ..Default::default() },
            ),
            // IR_RGB Test1: a 5-minute hop after 22 minutes of ground work
            "s14089" => (
                entry("14089_2023-11-21_20-57-20", "logger", 27483),
                RunAnalysis { kind: "logger_session".into(), rows: 26970, images: 27483, packet_rows: 26970,
                    serial_rows: Some(181165), fc_lo: Some(3761), fc_hi: Some(183555), nav: 26970, minutes: 30.0,
                    window: window(1330.0, 310.0, "nav"), vibration_s: 640.0, evidence: vec!["nav".into()], flew: true,
                    ..Default::default() },
            ),
            // IR_RGB Test2: 88 minutes, no position in any packet, a fifth of the images never written
            "s15" => (
                entry("15_2023-11-21_20-57-20", "logger", 64800),
                RunAnalysis { kind: "logger_session".into(), rows: 79860, images: 64800, packet_rows: 79860,
                    serial_rows: Some(531312), fc_lo: Some(3689), fc_hi: Some(536089), nav: 0, minutes: 88.7,
                    window: window(1070.0, 3480.0, "imu"), vibration_s: 3900.0, evidence: vec!["imu".into()], flew: true,
                    ..Default::default() },
            ),
            _ => panic!("{name}"),
        }
    }

    fn codes(v: &Verdict) -> Vec<&'static str> {
        v.notes.iter().map(|n| n.code).collect()
    }

    #[test]
    fn the_four_real_recordings() {
        let (e, a) = real("run_163");
        let v = verdict(&e, Some(&a));
        assert_eq!((v.flew, v.quality, v.hil_ready, v.position), (Some(true), Quality::Complete, true, Position::Yes));
        assert_eq!(codes(&v), vec!["stopped_early"]);

        let (e, a) = real("run_140");
        let v = verdict(&e, Some(&a));
        assert_eq!((v.flew, v.hil_ready), (Some(false), true));
        assert_eq!(codes(&v), vec!["ground_run"]);

        let (e, a) = real("s14089");
        let v = verdict(&e, Some(&a));
        assert_eq!((v.flew, v.quality), (Some(true), Quality::Complete));
        assert_eq!(codes(&v), vec!["short_flight"]);

        let (e, a) = real("s15");
        let v = verdict(&e, Some(&a));
        assert_eq!((v.flew, v.quality, v.position), (Some(true), Quality::MissingImages, Position::None));
        assert!(v.hil_ready, "frame counters and 64800 images are enough to replay");
        assert_eq!(v.usable, 64800);
        assert_eq!(codes(&v), vec!["images_missing", "flight_from_vibration", "no_position"]);
    }

    /// The probe's own output for the four real recordings (fixtures/real_recordings_analysis.json) gives
    /// the verdicts the operator needs: which flew, which is whole, which to replay.
    #[test]
    fn verdicts_from_the_probes_real_output() {
        let p = format!("{}/../../fixtures/real_recordings_analysis.json", env!("CARGO_MANIFEST_DIR"));
        let all: BTreeMap<String, RunAnalysis> = serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap();
        let v = |name: &str, images: u64| {
            let a = all.get(name).unwrap_or_else(|| panic!("{name}"));
            verdict(&entry(name, if a.kind == "logger_session" { "logger" } else { "basir" }, images), Some(a))
        };
        let t2 = v("run_20260829_093717_163", 14432);
        assert_eq!((t2.flew, t2.quality, t2.hil_ready), (Some(true), Quality::Complete, true));
        assert!(codes(&t2).contains(&"stopped_early"), "{:?}", codes(&t2));
        let w = all["run_20260829_093717_163"].window.as_ref().unwrap();
        assert!((240.0..=260.0).contains(&w.takeoff_s) && w.basis == "nav", "{w:?}");
        let t1 = v("run_20260829_093717_140", 7661);
        assert_eq!(t1.flew, Some(false), "an engine run on the ground is not a flight");
        assert!(codes(&t1).contains(&"ground_run"));
        let hop = v("14089_2023-11-21_20-57-20", 27483);
        assert_eq!(hop.flew, Some(true));
        assert!(codes(&hop).contains(&"short_flight"));
        let s15 = v("15_2023-11-21_20-57-20", 64800);
        assert_eq!((s15.flew, s15.quality, s15.position), (Some(true), Quality::MissingImages, Position::None));
        assert!(codes(&s15).contains(&"flight_from_vibration"));
    }

    #[test]
    fn images_only_is_not_a_hil() {
        // a disk-full recording: the camera kept saving, MOHAJER's packets were never attached
        let e = entry("5_2023-11-21_20-00-00", "logger", 20000);
        let a = RunAnalysis { kind: "logger_session".into(), rows: 20000, images: 20000, packet_rows: 0, ..Default::default() };
        let v = verdict(&e, Some(&a));
        assert_eq!(v.quality, Quality::ImagesOnly);
        assert!(!v.hil_ready);
    }

    #[test]
    fn unanalysed_and_failed() {
        let v = verdict(&entry("run_1_2", "basir", 0), None);
        assert!(!v.analyzed && v.flew.is_none() && v.quality == Quality::Empty);
        let mut e = entry("run_1_3", "basir", 10);
        e.files.insert("frames_log.tsv".into(), 5000);
        assert_eq!(verdict(&e, None).quality, Quality::Unknown);
        let bad = RunAnalysis { error: Some("boom".into()), kind: "unknown".into(), ..Default::default() };
        assert_eq!(codes(&verdict(&e, Some(&bad))), vec!["analysis_failed"]);
        let none = RunAnalysis { error: Some("no frames_log.tsv or timestamps.txt".into()), kind: "unknown".into(), ..Default::default() };
        let v = verdict(&e, Some(&none));
        assert_eq!((codes(&v), v.quality), (vec!["not_recorded"], Quality::Empty));
    }

    #[test]
    fn sequence_numbers() {
        assert_eq!(entry("run_20260829_093717_163", "basir", 0).seq(), 163);
        assert_eq!(entry("15_2023-11-21_20-57-20", "logger", 0).seq(), 15);
        assert_eq!(entry("14089_2023-11-21_20-57-20", "logger", 0).seq(), 14089);
        assert_eq!(entry("whatever", "logger", 0).seq(), 0);
        // older runs have no counter: their date and time order them among themselves
        assert!(entry("run_20260907_135744", "basir", 0).seq() > entry("run_20231121_211158", "basir", 0).seq());
        assert_eq!(entry("run_20231121_211158", "basir", 0).seq(), 20231121211158);
    }

    #[test]
    fn the_best_flight_is_recommended() {
        let mut cache = BTreeMap::new();
        let mut items = Vec::new();
        for n in ["run_163", "run_140"] {
            let (e, a) = real(n);
            cache.insert(signature(&e), a);
            items.push(e);
        }
        let roots = vec![RunRoot { root: "/x".into(), kind: "basir".into(), exists: true, runs: items, ..Default::default() }];
        let v = views(&roots, &cache);
        let names: Vec<(&str, bool)> = v[0].items.iter().map(|i| (i.entry.name.as_str(), i.recommended)).collect();
        // newest counter first; only the flight is recommended, never the ground run
        assert_eq!(names, vec![("run_20260829_093717_163", true), ("run_20260829_093717_140", false)]);
    }
}
