//! A finished run, played again on the ground station: its folder (on this computer, or read from a
//! board), its rows in one timeline, and a clock with play, pause, speed and seek. The rows go through
//! the same `GroundState` as live ones, so a replay looks like the live view did.
//!
//! The frames' own time (`camera_unix_sec`) is the timeline. TX rows carry the board's wall clock; they
//! are put on the timeline by the frames their fixes were made from (Poori's frame index, MOHAJER's
//! frame counter): the median of (wall - frame time) over those fixes.

use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::records::{parse_line, ClassicalRec, FileKind, FrameRec, Record, SentRec};
use super::run::{Protocol, RunConfig};
use super::state::{GroundState, Mode, K_INPUT};
use super::tsv::Header;
use super::{GroundView, ReplayView, TrailPt, TxLog};
use crate::error::{Error, Result};

/// One file of a run folder, as read.
pub struct RunFile {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// What a file of a run folder is, by its name (`.gz` copies too).
pub fn classify(name: &str) -> Option<FileKind> {
    let n = name.strip_suffix(".gz").unwrap_or(name);
    if !n.ends_with(".tsv") {
        return None;
    }
    if n.ends_with("_classical.tsv") {
        Some(FileKind::Classical)
    } else if n.ends_with("poori_tx.tsv") {
        Some(FileKind::PooriTx)
    } else if n.ends_with("tx_sent.tsv") {
        Some(FileKind::TxSent)
    } else if n.ends_with("_ground_speed.tsv") || n.ends_with(".inputs.tsv") || n.ends_with(".attempts.tsv") || n.ends_with("frames_log.tsv") || n.contains("smart_crop") {
        None
    } else {
        Some(FileKind::Main)
    }
}

/// The files of a folder a replay needs (the others, images included, are never read).
pub fn wanted(names: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut mains: Vec<&String> = names.iter().filter(|n| classify(n) == Some(FileKind::Main)).collect();
    // the main TSV is the shortest name of them (as the probe picks it); a .tsv beats its .gz copy
    mains.sort_by_key(|n| (n.len(), n.ends_with(".gz")));
    if let Some(m) = mains.first() {
        out.push((*m).clone());
    }
    for kind in [FileKind::Classical, FileKind::TxSent, FileKind::PooriTx] {
        let mut c: Vec<&String> = names.iter().filter(|n| classify(n) == Some(kind)).collect();
        c.sort_by_key(|n| (n.ends_with(".gz"), n.len()));
        if let Some(x) = c.first() {
            out.push((*x).clone());
        }
    }
    if names.iter().any(|n| n == "config_used.cfg") {
        out.push("config_used.cfg".into());
    }
    out
}

fn text_of(f: &RunFile) -> Result<String> {
    if f.name.ends_with(".gz") {
        let mut s = String::new();
        let mut d = flate2::read::MultiGzDecoder::new(&f.bytes[..]);
        let mut buf = Vec::new();
        d.read_to_end(&mut buf).map_err(|e| Error::Other(format!("{}: {e}", f.name)))?;
        s.push_str(&String::from_utf8_lossy(&buf));
        Ok(s)
    } else {
        Ok(String::from_utf8_lossy(&f.bytes).into_owned())
    }
}

/// A whole run, ready to play.
pub struct RunData {
    pub dir: String,
    pub name: String,
    pub cfg: RunConfig,
    pub tx_log: TxLog,
    pub frames: Vec<FrameRec>,
    pub classical: Vec<ClassicalRec>,
    /// Sent packets with their place on the frame timeline.
    pub sent: Vec<(f64, SentRec)>,
    pub t0: f64,
    pub t1: f64,
    /// Coarse marks for the timeline: (time, 1 matcher fix / 3 classical fix / 0 no fix).
    pub marks: Vec<(f64, u8)>,
    pub skipped: u64,
}

fn median(mut v: Vec<f64>) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    Some(v[v.len() / 2])
}

impl RunData {
    pub fn from_files(dir: &str, files: Vec<RunFile>) -> Result<RunData> {
        let mut cfg_text = None;
        let mut frames = Vec::new();
        let mut classical = Vec::new();
        let mut sent_raw = Vec::new();
        let mut kinds = Vec::new();
        let mut skipped = 0u64;
        for f in &files {
            if f.name == "config_used.cfg" {
                cfg_text = Some(String::from_utf8_lossy(&f.bytes).into_owned());
                continue;
            }
            let Some(kind) = classify(&f.name) else { continue };
            let text = text_of(f)?;
            let mut lines = text.lines();
            let Some(h) = lines.next() else { continue };
            let h = Header::parse(h);
            if FileKind::of_header(&h) != Some(kind) {
                continue;
            }
            kinds.push(kind);
            for l in lines {
                match parse_line(kind, &h, l) {
                    Some(Record::Frame(x)) => frames.push(x),
                    Some(Record::Classical(x)) => classical.push(x),
                    Some(Record::Sent(x)) => sent_raw.push(x),
                    None if !l.trim().is_empty() => skipped += 1,
                    None => {}
                }
            }
        }
        if frames.is_empty() {
            return Err(Error::NotFound(format!("{dir}: no frames in this folder (no BASIR results TSV)")));
        }
        let cfg = cfg_text.as_deref().map(RunConfig::parse).unwrap_or_default();
        // frames in time order; a dataset that looped keeps its order by index
        frames.sort_by(|a, b| a.t.total_cmp(&b.t).then(a.index.cmp(&b.index)));
        let mut files_map = std::collections::BTreeMap::new();
        if kinds.contains(&FileKind::TxSent) {
            files_map.insert("tx_sent".to_string(), String::new());
        }
        if kinds.contains(&FileKind::PooriTx) {
            files_map.insert("poori_tx".to_string(), String::new());
        }
        let tx_log = super::feed::tx_log_of(cfg.protocol, &files_map);
        // the TX rows on the frame timeline, by the frames their fixes were made from
        let by_index: std::collections::HashMap<i64, f64> = frames.iter().map(|f| (f.index, f.t)).collect();
        let by_fc: std::collections::HashMap<i64, f64> = frames.iter().filter_map(|f| f.fc.map(|c| (c, f.t))).collect();
        let pairs: Vec<f64> = sent_raw
            .iter()
            .filter(|s| s.fix.is_some())
            .filter_map(|s| {
                let ft = match (s.protocol, s.frame_index, s.fc) {
                    (Protocol::Poori, Some(i), _) => by_index.get(&i).copied(),
                    (Protocol::Mohajer, _, Some(fc)) => by_fc.get(&fc).copied(),
                    _ => None,
                }?;
                Some(s.wall - ft)
            })
            .collect();
        let t0 = frames.first().map(|f| f.t).unwrap_or(0.0);
        let t1 = frames.last().map(|f| f.t).unwrap_or(t0);
        let offset = median(pairs).unwrap_or_else(|| match sent_raw.first() {
            Some(s) if t0 > 1e9 && (s.wall - t0).abs() < 3600.0 => 0.0,
            Some(s) => s.wall - t0,
            None => 0.0,
        });
        let mut sent: Vec<(f64, SentRec)> = sent_raw.into_iter().map(|s| (s.wall - offset, s)).collect();
        sent.sort_by(|a, b| a.0.total_cmp(&b.0));
        classical.sort_by_key(|c| c.index);
        // timeline marks: per bucket, a matcher fix beats a classical fix beats none
        let buckets = 400usize;
        let span = (t1 - t0).max(1e-3);
        let mut marks = vec![(0.0, 255u8); buckets];
        let cls_fix: std::collections::HashSet<i64> = classical.iter().filter(|c| c.fix_pos().is_some()).map(|c| c.index).collect();
        for f in &frames {
            let b = (((f.t - t0) / span) * (buckets as f64 - 1.0)).round().clamp(0.0, buckets as f64 - 1.0) as usize;
            let k = if f.fix().is_some() { 1 } else if cls_fix.contains(&f.index) { 3 } else { 0 };
            let cur = marks[b].1;
            let better = |a: u8, b: u8| -> bool { b == 255 || (a == 1) || (a == 3 && b == 0) };
            if better(k, cur) {
                marks[b] = (t0 + span * b as f64 / (buckets as f64 - 1.0), k);
            }
        }
        let marks: Vec<(f64, u8)> = marks.into_iter().filter(|m| m.1 != 255).collect();
        let name = dir.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or(dir).to_string();
        Ok(RunData { dir: dir.to_string(), name, cfg, tx_log, frames, classical, sent, t0, t1, marks, skipped })
    }

    /// A run folder on this computer.
    pub fn load_dir(path: &Path) -> Result<RunData> {
        let rd = std::fs::read_dir(path).map_err(|e| Error::Other(format!("{}: {e}", path.display())))?;
        let names: Vec<String> = rd.flatten().filter(|e| e.path().is_file()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        let mut files = Vec::new();
        for n in wanted(&names) {
            let bytes = std::fs::read(path.join(&n)).map_err(|e| Error::Other(format!("{n}: {e}")))?;
            files.push(RunFile { name: n, bytes });
        }
        RunData::from_files(&path.display().to_string(), files)
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ReplayCmd {
    Play,
    Pause,
    Speed { x: f64 },
    Seek { t: f64 },
}

#[derive(Debug, Clone, Serialize)]
pub struct ReplayInfo {
    pub id: String,
    pub name: String,
    pub dir: String,
    pub t0: f64,
    pub t1: f64,
    pub frames: usize,
    pub sent: usize,
    pub protocol: Protocol,
}

/// A run being played.
pub struct Replay {
    data: Arc<RunData>,
    g: GroundState,
    t: f64,
    playing: bool,
    speed: f64,
    next_frame: usize,
    next_cls: usize,
    next_sent: usize,
    last_wall: Option<f64>,
    send_marks: bool,
}

impl Replay {
    pub fn new(data: Arc<RunData>) -> Replay {
        let mut g = GroundState::new(Mode::Replay);
        g.set_run(&data.dir, &data.dir, data.cfg.clone(), data.tx_log, None);
        let t = data.t0;
        Replay { data, g, t, playing: true, speed: 1.0, next_frame: 0, next_cls: 0, next_sent: 0, last_wall: None, send_marks: true }
    }

    pub fn data(&self) -> &RunData {
        &self.data
    }

    pub fn info(&self, id: &str) -> ReplayInfo {
        let d = &self.data;
        ReplayInfo { id: id.to_string(), name: d.name.clone(), dir: d.dir.clone(), t0: d.t0, t1: d.t1, frames: d.frames.len(), sent: d.sent.iter().filter(|s| s.1.fix.is_some()).count(), protocol: d.cfg.protocol }
    }

    pub fn time(&self) -> f64 {
        self.t
    }

    pub fn playing(&self) -> bool {
        self.playing
    }

    pub fn control(&mut self, cmd: ReplayCmd) {
        match cmd {
            ReplayCmd::Play => {
                if self.t >= self.data.t1 {
                    self.seek(self.data.t0);
                }
                self.playing = true;
            }
            ReplayCmd::Pause => self.playing = false,
            ReplayCmd::Speed { x } => {
                if x.is_finite() && x > 0.0 {
                    self.speed = x.clamp(0.1, 64.0);
                }
            }
            ReplayCmd::Seek { t } => self.seek(t),
        }
    }

    fn seek(&mut self, t: f64) {
        let t = if t.is_finite() { t.clamp(self.data.t0, self.data.t1) } else { self.data.t0 };
        if t >= self.t && t - self.t < 2.0 {
            self.t = t;
            return;
        }
        self.g.clear();
        self.next_frame = 0;
        self.next_cls = 0;
        self.next_sent = 0;
        self.t = t;
        self.send_marks = true;
        self.feed_until(t);
    }

    /// Classical rows go with their frame: the frame's time when it has one.
    fn cls_time(&self, i: usize) -> f64 {
        let c = &self.data.classical[i];
        c.t.unwrap_or(self.data.t0)
    }

    fn feed_until(&mut self, t: f64) {
        let d = self.data.clone();
        loop {
            let tf = d.frames.get(self.next_frame).map(|f| f.t).unwrap_or(f64::INFINITY);
            let tc = if self.next_cls < d.classical.len() { self.cls_time(self.next_cls) } else { f64::INFINITY };
            let ts = d.sent.get(self.next_sent).map(|s| s.0).unwrap_or(f64::INFINITY);
            let next = tf.min(tc).min(ts);
            if next > t || !next.is_finite() {
                break;
            }
            // a frame first, then its classical row, then what was sent
            if tf <= tc && tf <= ts {
                let f = d.frames[self.next_frame].clone();
                self.next_frame += 1;
                self.g.push(Record::Frame(f), tf, false);
            } else if tc <= ts {
                let c = d.classical[self.next_cls].clone();
                self.next_cls += 1;
                self.g.push(Record::Classical(c), tc, false);
            } else {
                let (at, s) = d.sent[self.next_sent].clone();
                self.next_sent += 1;
                let mut s = s;
                s.wall = at;
                self.g.push(Record::Sent(s), at, false);
            }
        }
    }

    /// The view at wall-clock `now` (seconds): the clock moves while playing.
    pub fn tick(&mut self, now: f64) -> GroundView {
        if let Some(last) = self.last_wall {
            if self.playing {
                let dt = (now - last).clamp(0.0, 1.0);
                self.t += dt * self.speed;
                if self.t >= self.data.t1 {
                    self.t = self.data.t1;
                    self.playing = false;
                }
            }
        }
        self.last_wall = Some(now);
        let t = self.t;
        self.feed_until(t);
        let mut v = self.g.view(t, None);
        if v.reset {
            thin_trail(&mut v.trail, t);
        }
        v.replay = Some(ReplayView {
            t,
            t0: self.data.t0,
            t1: self.data.t1,
            playing: self.playing,
            speed: self.speed,
            frames: self.data.frames.len(),
            marks: if std::mem::take(&mut self.send_marks) { self.data.marks.clone() } else { Vec::new() },
        });
        v
    }
}

/// A long history in one view (a seek, a replay's start): the input trail older than two minutes
/// keeps one point a second, and every kind keeps its newest 8000 points.
pub fn thin_trail(trail: &mut Vec<TrailPt>, t: f64) {
    if trail.len() < 4000 {
        return;
    }
    let mut last_input: Option<f64> = None;
    let mut out: Vec<TrailPt> = Vec::with_capacity(trail.len() / 2);
    for p in trail.iter() {
        if p.0 == K_INPUT && p.1 < t - 120.0 {
            if let Some(l) = last_input {
                if p.1 - l < 1.0 && p.1 >= l {
                    continue;
                }
            }
            last_input = Some(p.1);
        }
        out.push(*p);
    }
    let mut counts = [0usize; 8];
    let mut keep = vec![true; out.len()];
    for (i, p) in out.iter().enumerate().rev() {
        let k = (p.0 as usize).min(7);
        counts[k] += 1;
        if counts[k] > 8000 {
            keep[i] = false;
        }
    }
    let mut i = 0;
    out.retain(|_| {
        let k = keep[i];
        i += 1;
        k
    });
    *trail = out;
}

/// The recorded runs bundled for the demo boards and the browser preview.
pub mod demo {
    use super::*;

    macro_rules! file {
        ($dir:literal, $name:literal) => {
            RunFile { name: $name.to_string(), bytes: include_bytes!(concat!("../../../../fixtures/ground/", $dir, "/", $name)).to_vec() }
        };
    }

    /// LoMa on a Jetson, serial HIL over MOHAJER (Kashan_2, 120 s: matches, then the classical stage).
    pub fn mohajer_loma() -> RunData {
        let files = vec![
            file!("mohajer_loma", "config_used.cfg"),
            file!("mohajer_loma", "serial_loma416_cls_fallback_v3.tsv.gz"),
            file!("mohajer_loma", "serial_loma416_cls_fallback_v3_classical.tsv.gz"),
            file!("mohajer_loma", "basir_tx_sent.tsv.gz"),
        ];
        RunData::from_files("demo/run_mohajer_loma", files).expect("bundled run")
    }

    /// A board's Poori serial HIL (vns-04, 2026-11-08, LoMa + classical, build 7948b22: no TX log yet).
    pub fn poori_board() -> RunData {
        let files = vec![
            file!("poori_board", "config_used.cfg"),
            file!("poori_board", "basir_poori_hil.tsv.gz"),
            file!("poori_board", "basir_poori_hil_classical.tsv.gz"),
            file!("poori_board", "basir_tx_sent.tsv.gz"),
        ];
        RunData::from_files("demo/run_20261108_112707", files).expect("bundled run")
    }

    /// The desktop Poori loop with its TX log (Kashan_2, 120 s: SIFT and the classical stage, sigma on every fix).
    pub fn poori_desktop() -> RunData {
        let files = vec![
            file!("poori_desktop", "config_used.cfg"),
            file!("poori_desktop", "cls.tsv.gz"),
            file!("poori_desktop", "cls_classical.tsv.gz"),
            file!("poori_desktop", "basir_poori_tx.tsv.gz"),
            file!("poori_desktop", "basir_tx_sent.tsv.gz"),
        ];
        RunData::from_files("demo/run_poori_desktop", files).expect("bundled run")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground::geom::{self, Lens, PatchCfg};
    use crate::ground::{BasirState, FixSource, MatchStatus};

    #[test]
    fn files_of_a_run_folder() {
        let names: Vec<String> = ["basir.log", "config_used.cfg", "basir_tx_sent.tsv", "basir_serial_hil_python_like.tsv", "basir_serial_hil_python_like_classical.tsv", "basir_serial_hil_python_like_ground_speed.tsv", "basir_poori_tx.tsv", "frames_log.tsv", "basir_serial_hil_python_like_ground_speed.tsv.inputs.tsv"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(wanted(&names), vec!["basir_serial_hil_python_like.tsv", "basir_serial_hil_python_like_classical.tsv", "basir_tx_sent.tsv", "basir_poori_tx.tsv", "config_used.cfg"]);
        assert_eq!(classify("cls.tsv.gz"), Some(FileKind::Main));
        assert_eq!(classify("basir.log"), None);
    }

    #[test]
    fn the_mohajer_run_plays_with_its_fixes_on_their_frames() {
        let d = Arc::new(demo::mohajer_loma());
        assert_eq!(d.cfg.protocol, Protocol::Mohajer);
        assert_eq!(d.tx_log, TxLog::Mohajer);
        assert!(d.frames.len() > 400 && d.sent.len() > 400, "{} {}", d.frames.len(), d.sent.len());
        assert_eq!(d.skipped, 0);
        assert!(d.t1 - d.t0 > 110.0);
        let mut r = Replay::new(d.clone());
        r.control(ReplayCmd::Speed { x: 8.0 });
        let mut now = 0.0;
        let (mut matcher, mut classical, mut current, mut views) = (0, 0, 0, 0);
        let mut trail = 0;
        let mut last_t = d.t0;
        while r.playing() {
            let v = r.tick(now);
            now += 0.1;
            views += 1;
            trail += v.trail.len();
            let rv = v.replay.as_ref().unwrap();
            assert!(rv.t >= last_t, "the clock only moves forward");
            last_t = rv.t;
            if let Some(s) = &v.sent {
                assert!(s.confirmed);
                match s.source {
                    FixSource::Matcher => matcher += 1,
                    FixSource::ClassicalSingle | FixSource::ClassicalFilter => classical += 1,
                    FixSource::Unknown => {}
                }
                if s.current {
                    current += 1;
                    // the error vector joins the fix to its own frame's input
                    let f = v.frame.as_ref().unwrap();
                    assert_eq!(s.input, Some(f.pos));
                }
            }
            assert!(views < 400, "a 120 s run at 8x ends in about 150 views");
        }
        assert!(matcher > 50 && classical > 20 && current > 50, "matcher {matcher} classical {classical} current {current}");
        assert!(trail > 800, "{trail}");
        // the end is the end; play again starts over
        let v = r.tick(now + 1.0);
        assert!(!v.replay.as_ref().unwrap().playing);
        r.control(ReplayCmd::Play);
        let v = r.tick(now + 1.1);
        assert!(v.reset && v.replay.unwrap().t < d.t0 + 1.0);
    }

    #[test]
    fn a_seek_rebuilds_the_picture_up_to_that_moment() {
        let d = Arc::new(demo::poori_desktop());
        assert_eq!(d.cfg.protocol, Protocol::Poori);
        assert_eq!(d.tx_log, TxLog::Poori);
        let mut r = Replay::new(d.clone());
        let v = r.tick(0.0);
        assert!(v.reset && !v.replay.as_ref().unwrap().marks.is_empty(), "marks come with a reset view");
        assert!(r.tick(0.1).replay.unwrap().marks.is_empty(), "and only then");
        let mid = d.t0 + (d.t1 - d.t0) * 0.6;
        r.control(ReplayCmd::Pause);
        r.control(ReplayCmd::Seek { t: mid });
        let v = r.tick(0.2);
        assert!(v.reset);
        let f = v.frame.unwrap();
        assert!(f.t <= mid + 1e-9 && mid - f.t < 2.0, "{} vs {mid}", f.t);
        let inputs = v.trail.iter().filter(|p| p.0 == K_INPUT).count();
        assert!(inputs > 100, "the history up to the seek: {inputs}");
        assert!(v.trail.iter().all(|p| p.1 <= mid + 1e-6 || p.0 != K_INPUT));
        let s = v.sent.expect("a Poori fix before that moment");
        assert!(s.sigma_m.is_some() && s.confirmed);
        // pausing holds the clock
        let a = r.tick(0.3).replay.unwrap().t;
        let b = r.tick(5.0).replay.unwrap().t;
        assert_eq!(a, b);
        assert_eq!(r.tick(5.1).state == BasirState::NoFeed, false);
    }

    /// BASIR's patch sizing, run on the recorded frames of the Poori loop, gives the patch BASIR cut
    /// (map_patch_width_m / the source mpp): the footprint port against BASIR's own output.
    #[test]
    fn the_footprint_port_reproduces_basirs_map_patches() {
        let files = vec![demo_file("cls.tsv.gz"), demo_file("config_used.cfg")];
        let text = text_of(&files[0]).unwrap();
        let cfg = RunConfig::parse(&String::from_utf8_lossy(&files[1].bytes));
        assert!(cfg.patch.attitude_footprint_corners && cfg.patch.square_crop);
        let mut lines = text.lines();
        let h = Header::parse(lines.next().unwrap());
        let (mut n, mut exact, mut within) = (0, 0, 0);
        for l in lines {
            let r = super::super::tsv::Row::new(&h, l);
            let (Some(agl), Some(roll), Some(pitch), Some(yaw), Some(lat), Some(w_m)) = (r.f64("altitude_agl_m"), r.f64("fus_roll_deg"), r.f64("fus_pitch_deg"), r.f64("fus_yaw_deg"), r.f64("fus_lat_deg"), r.f64("map_patch_width_m")) else { continue };
            let zoom = r.i64("map_zoom").unwrap_or(18) as i32;
            let mpp = geom::meters_per_pixel(lat, zoom, 256);
            let lens: Lens = cfg.lens.for_image(1456, 1088);
            let pc: PatchCfg = cfg.patch;
            let (pw, _) = geom::compute_patch_size(&lens, agl, mpp, &pc, Some((roll, pitch, yaw)));
            let basir_px = w_m / mpp;
            n += 1;
            if (basir_px - pw as f64).abs() < 1.0 {
                exact += 1;
            }
            if (basir_px - pw as f64).abs() <= 33.0 {
                within += 1;
            }
            let _ = MatchStatus::Match;
        }
        eprintln!("patch sizes: {exact} of {n} exact, {within} within one 32 px step");
        assert!(n > 500, "{n}");
        assert_eq!(within, n, "every patch within one 32 px step");
        assert!(exact as f64 >= 0.97 * n as f64, "{exact} of {n} exact (AGL is logged at 0.1 m)");
    }

    /// A board run of a build without the Poori TX log: the fixes rebuilt by BASIR's selection rule are
    /// the ones the autopilot received (its own log of the wire, `wire_tx_log.tsv`).
    #[test]
    fn without_the_tx_log_the_rebuilt_fixes_are_what_the_board_sent() {
        let d = Arc::new(demo::poori_board());
        assert_eq!((d.cfg.protocol, d.tx_log), (Protocol::Poori, TxLog::None));
        assert!(!d.cfg.masih, "this test config had Masih off: every fix goes out");
        let mut r = Replay::new(d.clone());
        r.control(ReplayCmd::Speed { x: 16.0 });
        let mut rebuilt: Vec<(f64, f64, f64)> = Vec::new();
        let mut now = 0.0;
        while r.playing() {
            let v = r.tick(now);
            now += 0.1;
            rebuilt.extend(v.trail.iter().filter(|p| p.0 == super::super::state::K_SENT).map(|p| (p.1, p.2, p.3)));
            if let Some(s) = v.sent {
                assert!(!s.confirmed, "nothing here says what was sent");
            }
        }
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ground/poori_board/wire_tx_log.tsv.gz");
        let wire = text_of(&RunFile { name: "wire_tx_log.tsv.gz".into(), bytes: std::fs::read(p).unwrap() }).unwrap();
        let mut lines = wire.lines();
        let h = Header::parse(lines.next().unwrap());
        let (mut judged, mut same) = (0, 0);
        for l in lines {
            let row = super::super::tsv::Row::new(&h, l);
            if row.i64("status") != Some(6) {
                continue;
            }
            let (t, lat, lon) = (row.f64("time").unwrap(), row.f64("lat").unwrap(), row.f64("lon").unwrap());
            // the time echo is the autopilot sample the frame was picked by (within 0.12 s)
            let Some(f) = d.frames.iter().min_by(|a, b| (a.t - t).abs().total_cmp(&(b.t - t).abs())) else { continue };
            if (f.t - t).abs() > 0.12 {
                continue;
            }
            judged += 1;
            if rebuilt.iter().any(|x| x.0 == f.t && (x.1 - lat).abs() < 2.5e-6 && (x.2 - lon).abs() < 2.5e-6) {
                same += 1;
            }
        }
        assert!(judged > 400, "{judged}");
        assert_eq!(same, judged, "every fix the autopilot got, rebuilt at float32 precision");
        assert_eq!(rebuilt.len(), d.frames.iter().filter(|f| f.fix().is_some()).count());

        // and its Quality, from BASIR's tables: one view per frame to see every rebuilt fix
        let mut g = GroundState::new(Mode::Replay);
        g.set_run("q", "q", d.cfg.clone(), TxLog::None, None);
        let mut q_by_t = std::collections::HashMap::new();
        let mut ci = 0;
        for f in &d.frames {
            g.push(Record::Frame(f.clone()), f.t, false);
            while ci < d.classical.len() && d.classical[ci].index <= f.index {
                g.push(Record::Classical(d.classical[ci].clone()), f.t, false);
                ci += 1;
            }
            if let Some(s) = g.view(f.t, None).sent.filter(|s| s.current) {
                q_by_t.insert(f.t.to_bits(), (s.quality, s.sigma_m));
            }
        }
        let wire = text_of(&RunFile { name: "w.gz".into(), bytes: std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ground/poori_board/wire_tx_log.tsv.gz")).unwrap() }).unwrap();
        let mut lines = wire.lines();
        let h = Header::parse(lines.next().unwrap());
        let mut checked = 0;
        for l in lines {
            let row = super::super::tsv::Row::new(&h, l);
            if row.i64("status") != Some(6) {
                continue;
            }
            let t = row.f64("time").unwrap();
            let Some(f) = d.frames.iter().find(|f| (f.t - t).abs() <= 0.12) else { continue };
            let (q, sigma) = q_by_t.get(&f.t.to_bits()).copied().expect("a rebuilt fix for every frame sent");
            assert_eq!(q, row.i64("quality"), "frame {} sigma {sigma:?}", f.index);
            checked += 1;
        }
        assert!(checked > 400, "{checked}");
    }

    fn demo_file(name: &str) -> RunFile {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ground/poori_desktop").join(name);
        RunFile { name: name.to_string(), bytes: std::fs::read(p).unwrap() }
    }

    #[test]
    fn thinning_keeps_the_recent_past_whole() {
        let mut t: Vec<TrailPt> = (0..20000).map(|i| TrailPt(K_INPUT, i as f64 * 0.1, 33.9, 51.5)).collect();
        t.extend((0..9000).map(|i| TrailPt(2, i as f64 * 0.2, 33.9, 51.5)));
        thin_trail(&mut t, 2000.0);
        let inputs: Vec<&TrailPt> = t.iter().filter(|p| p.0 == K_INPUT).collect();
        assert!(inputs.len() < 3500, "{}", inputs.len());
        assert_eq!(inputs.iter().filter(|p| p.1 >= 1880.0).count(), 1200, "the last two minutes untouched");
        assert_eq!(t.iter().filter(|p| p.0 == 2).count(), 8000);
    }
}
