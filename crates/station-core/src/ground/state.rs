//! `GroundState`: BASIR's run records in, one `GroundView` out per tick.
//!
//! **Playout.** BASIR flushes its main TSV every ten rows in live-camera mode and its classical TSV
//! every fifty frames, so rows reach the station in bursts. Shown as they arrive, the aircraft would
//! jump a second at a time. Each frame is shown instead at its own time plus a delay that covers the
//! bursts: `offset` is the smallest (arrival - frame time) seen in the last 30 s, `delay` the 95th
//! percentile of the excess over it. A frame that comes later than that is shown at once. In a
//! dataset run (flushed per row) the delay is a few tens of milliseconds.
//!
//! **One frame, one picture.** The aircraft, its camera footprint, the raw and corrected match and the
//! error vector all belong to the frame on screen. A sent fix is shown with the frame it was made
//! from (Poori's log names the frame; a MOHAJER packet carries the frame's counter), so the error
//! vector always joins a fix to the input position of its own frame, never to a later one.
//!
//! **Sent means sent.** The sent fix comes from the TX logs, what went out on the wire. Only for a
//! Poori build older than its TX log is it reconstructed from BASIR's selection rule, and then it is
//! marked `confirmed = false`.

use std::collections::{BTreeMap, VecDeque};

use serde_json::Value;

use super::geom::{self, camera_footprint, distance_m, ned_offset_to_latlon};
use super::records::{ClassicalRec, ClsSource, FixSource, FrameRec, LinkCounters, Record, RxSample, SentRec};
use super::run::{Protocol, RunConfig, Source};
use super::{ll, BasirState, ClassicalView, FeedView, FrameView, GroundView, LiveInput, LinkView, MasihView, RunView, SentView, TrailPt, TxLog};

/// Trail kinds.
pub const K_INPUT: u8 = 0;
pub const K_MATCH: u8 = 1;
pub const K_SENT: u8 = 2;
pub const K_CLASSICAL: u8 = 3;
/// The input trail starts a new line here (the frame time jumped: a dataset looped).
pub const K_BREAK: u8 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Rows arrive as BASIR writes them; `now` is the station's clock.
    Live,
    /// Rows are fed at their own times; `now` is the replay clock (frame time).
    Replay,
}

#[derive(Debug, Default)]
struct Playout {
    win: VecDeque<(f64, f64)>,
    offset: Option<f64>,
    delay: f64,
}

impl Playout {
    fn observe(&mut self, arrival: f64, t: f64) {
        let l = arrival - t;
        self.win.push_back((arrival, l));
        while self.win.front().map(|x| x.0 < arrival - 30.0).unwrap_or(false) {
            self.win.pop_front();
        }
        let off = self.win.iter().map(|x| x.1).fold(f64::INFINITY, f64::min);
        self.offset = Some(off);
        let mut ex: Vec<f64> = self.win.iter().map(|x| x.1 - off).collect();
        ex.sort_by(|a, b| a.total_cmp(b));
        let p95 = ex[((ex.len() - 1) as f64 * 0.95).round() as usize];
        self.delay = (p95 + 0.03).clamp(0.0, 2.5);
    }

    fn due(&self, t: f64) -> f64 {
        match self.offset {
            Some(o) => t + o + self.delay,
            None => f64::NEG_INFINITY,
        }
    }

    /// When a frame of time `t` became available, as best known.
    fn available(&self, t: f64) -> Option<f64> {
        self.offset.map(|o| t + o)
    }

    fn reset(&mut self) {
        *self = Playout::default();
    }
}

#[derive(Debug, Clone)]
struct Shown {
    rec: FrameRec,
    view: FrameView,
    /// When the frame became available (station clock / replay clock).
    available: f64,
}

/// What the station keeps of a frame once shown, to place the fixes made from it.
#[derive(Debug, Clone)]
struct Brief {
    index: i64,
    fc: Option<i64>,
    t: f64,
    pos: (f64, f64),
    fix: Option<(f64, f64)>,
    inliers: Option<i64>,
    matcher: Option<String>,
    agl: Option<f64>,
}

#[derive(Debug, Clone)]
struct ShownSent {
    view: SentView,
    wall: f64,
    frame_index: Option<i64>,
    fc: Option<i64>,
}

pub struct GroundState {
    mode: Mode,
    seq: u64,
    cfg: RunConfig,
    run: Option<RunView>,
    run_id: Option<String>,
    pending: VecDeque<(FrameRec, f64)>,
    playout: Playout,
    shown: Option<Shown>,
    recent: VecDeque<Brief>,
    steps: VecDeque<f64>,
    classical: BTreeMap<i64, ClassicalRec>,
    cls_shown: Option<ClassicalRec>,
    sent_pending: VecDeque<(SentRec, f64)>,
    sent_shown: Option<ShownSent>,
    ticks: VecDeque<(f64, bool, bool)>,
    tick_total: u64,
    tick_failed: u64,
    counters: VecDeque<(f64, LinkCounters)>,
    /// MOHAJER's frame counter in the TX ticks that carry no fix: the newest packet BASIR received.
    mohajer_fc: VecDeque<(f64, i64)>,
    rx: Option<(RxSample, f64)>,
    tx_log: TxLog,
    last_data: Option<f64>,
    last_fix_at: Option<f64>,
    last_t: Option<f64>,
    board_offset: Option<f64>,
    alive: Option<bool>,
    feed_connected: bool,
    feed_error: Option<String>,
    /// What the board's feed could not do (BASIR under another user, no results file yet).
    feed_warn: Option<(f64, String)>,
    log: VecDeque<(f64, String)>,
    camera_fail_at: Option<f64>,
    unpaired_at: Option<f64>,
    trail: Vec<TrailPt>,
    last_input: Option<(f64, (f64, f64))>,
    reset: bool,
}

fn num(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(|x| x.as_f64()).filter(|x| x.is_finite())
}

fn near(a: (f64, f64), b: (f64, f64)) -> bool {
    // TSV positions are printed at 1e-6 deg, MOHAJER's at 1e-7: same fix within 0.15 m
    (a.0 - b.0).abs() <= 1.3e-6 && (a.1 - b.1).abs() <= 1.3e-6
}

fn course(vn: Option<f64>, ve: Option<f64>) -> Option<f64> {
    let (n, e) = (vn?, ve?);
    if n.hypot(e) < 0.5 {
        return None;
    }
    Some((e.atan2(n).to_degrees() + 360.0) % 360.0)
}

impl GroundState {
    pub fn new(mode: Mode) -> GroundState {
        GroundState {
            mode,
            seq: 0,
            cfg: RunConfig::default(),
            run: None,
            run_id: None,
            pending: VecDeque::new(),
            playout: Playout::default(),
            shown: None,
            recent: VecDeque::new(),
            steps: VecDeque::new(),
            classical: BTreeMap::new(),
            cls_shown: None,
            sent_pending: VecDeque::new(),
            sent_shown: None,
            ticks: VecDeque::new(),
            tick_total: 0,
            tick_failed: 0,
            counters: VecDeque::new(),
            mohajer_fc: VecDeque::new(),
            rx: None,
            tx_log: TxLog::None,
            last_data: None,
            last_fix_at: None,
            last_t: None,
            board_offset: None,
            alive: None,
            feed_connected: false,
            feed_error: None,
            feed_warn: None,
            log: VecDeque::new(),
            camera_fail_at: None,
            unpaired_at: None,
            trail: Vec::new(),
            last_input: None,
            reset: true,
        }
    }

    pub fn config(&self) -> &RunConfig {
        &self.cfg
    }

    pub fn run_dir(&self) -> Option<&str> {
        self.run.as_ref().map(|r| r.dir.as_str())
    }

    pub fn run_id(&self) -> Option<&str> {
        self.run_id.as_deref()
    }

    /// The run on screen, `id` naming it (folder and process). A different run starts the picture
    /// again; the same one only refreshes what is known of it.
    pub fn set_run(&mut self, id: &str, dir: &str, cfg: RunConfig, tx_log: TxLog, alive: Option<bool>) {
        let same = self.run_id.as_deref() == Some(id);
        if !same {
            self.clear();
            self.run_id = Some(id.to_string());
        }
        let name = dir.trim_end_matches('/').rsplit('/').next().unwrap_or(dir).to_string();
        self.tx_log = tx_log;
        self.run = Some(RunView {
            dir: dir.to_string(),
            name,
            protocol: cfg.protocol,
            source: cfg.source,
            matcher: cfg.matchers.first().map(|m| m.kind.clone()),
            label: cfg.label.clone(),
            tx_log,
            classical: cfg.classical,
            masih: cfg.masih,
            ui_serial: cfg.ui_serial,
            alive,
            tiles_root: cfg.tiles_root.clone(),
        });
        self.cfg = cfg;
        self.alive = alive;
    }

    /// Forget the run's picture (the feed and the clock stay).
    pub fn clear(&mut self) {
        self.pending.clear();
        self.playout.reset();
        self.shown = None;
        self.recent.clear();
        self.steps.clear();
        self.classical.clear();
        self.cls_shown = None;
        self.sent_pending.clear();
        self.sent_shown = None;
        self.ticks.clear();
        self.tick_total = 0;
        self.tick_failed = 0;
        self.counters.clear();
        self.mohajer_fc.clear();
        self.rx = None;
        self.last_data = None;
        self.last_fix_at = None;
        self.last_t = None;
        self.log.clear();
        self.camera_fail_at = None;
        self.unpaired_at = None;
        self.trail.clear();
        self.last_input = None;
        self.reset = true;
    }

    pub fn set_alive(&mut self, alive: bool) {
        self.alive = Some(alive);
        if let Some(r) = self.run.as_mut() {
            r.alive = Some(alive);
        }
    }

    pub fn set_feed(&mut self, connected: bool, error: Option<String>) {
        self.feed_connected = connected;
        self.feed_error = error;
    }

    /// The board's feed says what it cannot follow; shown while nothing else comes.
    pub fn feed_warning(&mut self, msg: &str, now: f64) {
        self.feed_warn = Some((now, msg.chars().take(200).collect()));
    }

    /// The board's clock at `station_now` (from the feed's heartbeat).
    pub fn heartbeat(&mut self, board_now: f64, station_now: f64) {
        let o = station_now - board_now;
        self.board_offset = Some(match self.board_offset {
            Some(p) if (p - o).abs() < 2.0 => p + 0.2 * (o - p),
            _ => o,
        });
    }

    fn board_now(&self, now: f64) -> f64 {
        match self.mode {
            Mode::Live => now - self.board_offset.unwrap_or(0.0),
            Mode::Replay => now,
        }
    }

    /// A line of BASIR's log the feed passed on (errors, warnings, camera and link lines).
    pub fn log_line(&mut self, line: &str, now: f64) {
        let l = line.trim();
        if l.is_empty() {
            return;
        }
        let low = l.to_ascii_lowercase();
        if low.contains("camera") && (low.contains("fail") || low.contains("timed out") || low.contains("stall")) {
            self.camera_fail_at = Some(now);
        }
        if low.contains("camera recovered") {
            self.camera_fail_at = None;
        }
        if low.contains("unpaired") || low.contains("idle…") || low.contains("waiting for mohajer") || low.contains("no dataset row") {
            self.unpaired_at = Some(now);
        }
        if l.contains("/ERR]") || l.contains("/WRN]") {
            self.log.push_back((now, l.chars().take(240).collect()));
            while self.log.len() > 6 {
                self.log.pop_front();
            }
        }
    }

    /// A parsed row. `arrival`: when it reached the station (live) or its own time (replay);
    /// `history`: an old row read when the feed attached, shown at once, outside the playout.
    pub fn push(&mut self, rec: Record, arrival: f64, history: bool) {
        // the feed came back (a dropped link, a restarted agent) and sends the run's last rows again:
        // what was already seen of this run is not seen twice
        if history && self.seen_before(&rec) {
            return;
        }
        self.last_data = Some(self.last_data.map(|d| d.max(arrival)).unwrap_or(arrival));
        match rec {
            Record::Frame(f) => self.push_frame(f, arrival, history),
            Record::Classical(c) => self.push_classical(c, arrival),
            Record::Sent(s) => self.push_sent(s, arrival),
        }
    }

    fn seen_before(&self, rec: &Record) -> bool {
        match rec {
            Record::Frame(f) => self.shown.as_ref().map(|s| f.index <= s.rec.index && f.t <= s.rec.t).unwrap_or(false) || self.pending.iter().any(|p| p.0.index == f.index),
            Record::Classical(c) => self.classical.contains_key(&c.index) || self.cls_shown.as_ref().map(|p| c.index <= p.index).unwrap_or(false),
            Record::Sent(s) => self.ticks.back().map(|t| s.wall <= t.0).unwrap_or(false),
        }
    }

    fn push_frame(&mut self, f: FrameRec, arrival: f64, history: bool) {
        // the frame time went back or leapt: a dataset looped or BASIR was restarted in place
        if let Some(lt) = self.last_t {
            if f.t < lt - 1.0 || f.t > lt + 120.0 {
                while let Some((p, a)) = self.pending.pop_front() {
                    self.show(p, a);
                }
                self.playout.reset();
                self.trail.push(TrailPt(K_BREAK, f.t, f.pos.0, f.pos.1));
                self.last_input = None;
            }
        }
        self.last_t = Some(f.t);
        if history || self.mode == Mode::Replay {
            while let Some((p, a)) = self.pending.pop_front() {
                self.show(p, a);
            }
            self.show(f, arrival);
            return;
        }
        self.playout.observe(arrival, f.t);
        self.pending.push_back((f, arrival));
        // a backlog this long is no burst: catch up
        while self.pending.len() > 300 {
            if let Some((p, a)) = self.pending.pop_front() {
                self.show(p, a);
            }
        }
    }

    fn push_classical(&mut self, c: ClassicalRec, _arrival: f64) {
        let shown_index = self.shown.as_ref().map(|s| s.rec.index);
        if shown_index.map(|i| c.index <= i).unwrap_or(false) {
            // its frame is already on screen (the classical TSV is flushed every 50 frames)
            self.attach_classical(c, true);
        } else {
            self.classical.insert(c.index, c);
            while self.classical.len() > 4000 {
                let first = *self.classical.keys().next().unwrap();
                self.classical.remove(&first);
            }
        }
    }

    /// A classical row whose frame is on screen or behind it. `late`: it came after its frame.
    fn attach_classical(&mut self, c: ClassicalRec, late: bool) {
        let newer = self.cls_shown.as_ref().map(|p| c.index > p.index).unwrap_or(true);
        if let Some(p) = c.fix_pos() {
            let t = self.recent.iter().rev().find(|b| b.index == c.index).map(|b| b.t).or(c.t).unwrap_or(0.0);
            self.trail.push(TrailPt(K_CLASSICAL, t, p.0, p.1));
            if newer {
                self.cls_shown = Some(c.clone());
            }
            // without a TX log the classical fix BASIR would publish is reconstructed
            if late {
                self.reconstruct_from_classical(&c);
            }
        }
        // the fix on screen came from this frame before its classical row did: complete it
        if let Some(ss) = self.sent_shown.as_mut().filter(|s| s.frame_index == Some(c.index) && s.view.confirmed) {
            let v = &mut ss.view;
            if v.source == FixSource::Unknown {
                if let Some(p) = c.fix_pos().filter(|p| near(*p, (v.pos[0], v.pos[1]))) {
                    let _ = p;
                    v.source = if c.source == Some(ClsSource::Filter) { FixSource::ClassicalFilter } else { FixSource::ClassicalSingle };
                }
            }
            match v.source {
                FixSource::ClassicalSingle if v.margin.is_none() => v.margin = c.margin_over_gate(),
                FixSource::ClassicalFilter if v.mass.is_none() => v.mass = c.filt_mass,
                _ => {}
            }
        }
        // keep it for the MOHAJER source test and the Poori fix details
        self.classical.insert(c.index, c);
        while self.classical.len() > 4000 {
            let first = *self.classical.keys().next().unwrap();
            self.classical.remove(&first);
        }
    }

    fn push_sent(&mut self, s: SentRec, arrival: f64) {
        self.tick_total += 1;
        if !s.ok {
            self.tick_failed += 1;
        }
        self.ticks.push_back((s.wall, s.fix.is_some(), s.ok));
        while self.ticks.front().map(|x| x.0 < s.wall - 12.0).unwrap_or(false) {
            self.ticks.pop_front();
        }
        if let Some(c) = s.counters {
            self.counters.push_back((s.wall, c));
            while self.counters.front().map(|x| x.0 < s.wall - 12.0).unwrap_or(false) {
                self.counters.pop_front();
            }
        }
        if let Some(rx) = &s.rx {
            self.rx = Some((rx.clone(), s.wall));
        }
        // the scheduler's ticks without a fix carry the newest MOHAJER counter: the link's pulse
        if s.protocol == Protocol::Mohajer && s.fix.is_none() {
            if let Some(fc) = s.fc {
                self.mohajer_fc.push_back((s.wall, fc));
                while self.mohajer_fc.front().map(|x| x.0 < s.wall - 12.0).unwrap_or(false) {
                    self.mohajer_fc.pop_front();
                }
            }
        }
        if s.fix.is_some() {
            self.sent_pending.push_back((s, arrival));
            while self.sent_pending.len() > 400 {
                self.sent_pending.pop_front();
            }
        }
    }

    fn show(&mut self, f: FrameRec, arrival: f64) {
        let available = match self.mode {
            Mode::Replay => f.t,
            Mode::Live => self.playout.available(f.t).map(|a| a.min(arrival)).unwrap_or(arrival),
        };
        let step = self.shown.as_ref().map(|s| f.t - s.rec.t).filter(|d| *d > 0.0 && *d < 5.0);
        if let Some(d) = step {
            self.steps.push_back(d);
            while self.steps.len() > 30 {
                self.steps.pop_front();
            }
        }
        let fp = match (f.agl, f.roll, f.pitch, f.yaw) {
            (Some(agl), Some(r), Some(p), Some(y)) => camera_footprint(&self.cfg.lens, agl, r, p, y, self.cfg.heading_offset_deg, self.cfg.attitude_uses_offset),
            _ => None,
        };
        let at = |ne: (f64, f64)| ll(ned_offset_to_latlon(f.pos.0, f.pos.1, ne.0, ne.1));
        let view = FrameView {
            index: f.index,
            t: f.t,
            age_s: 0.0,
            stale: false,
            step_s: step,
            pos: ll(f.pos),
            agl_m: f.agl,
            alt_m: f.alt_m,
            roll: f.roll,
            pitch: f.pitch,
            yaw: f.yaw,
            heading_used: f.heading_used,
            heading_est: f.heading_est,
            speed_mps: f.speed,
            course_deg: course(f.vn, f.ve),
            footprint: fp.map(|p| [at(p.corners_ne[0]), at(p.corners_ne[1]), at(p.corners_ne[2]), at(p.corners_ne[3])]),
            axis: fp.map(|p| at(p.axis_ne)),
            status: f.status,
            matcher: f.matcher.clone(),
            inliers: f.inliers,
            matches: f.matches,
            reproj_px: f.reproj_px,
            reason: f.filter_reason.clone(),
            raw: f.raw.map(ll),
            est: f.est.map(ll),
            err_m: f.err_m,
            t_match_ms: f.t_match_ms,
            t_frame_ms: f.t_frame_ms,
        };
        // trails: the input every 0.18 s or 3 m, every match
        let emit = match self.last_input {
            None => true,
            Some((t0, p0)) => f.t - t0 >= 0.18 || f.t < t0 || distance_m(p0, f.pos) >= 3.0,
        };
        if emit {
            self.trail.push(TrailPt(K_INPUT, f.t, f.pos.0, f.pos.1));
            self.last_input = Some((f.t, f.pos));
        }
        if let Some(e) = f.fix() {
            self.trail.push(TrailPt(K_MATCH, f.t, e.0, e.1));
            self.last_fix_at = Some(available);
        }
        self.recent.push_back(Brief { index: f.index, fc: f.fc, t: f.t, pos: f.pos, fix: f.fix(), inliers: f.inliers, matcher: f.matcher.clone(), agl: f.agl });
        while self.recent.len() > 3000 {
            self.recent.pop_front();
        }
        let index = f.index;
        self.shown = Some(Shown { rec: f, view, available });
        // classical rows that came before their frame wait here for it
        let ready: Vec<ClassicalRec> = self
            .classical
            .range(..=index)
            .map(|(_, c)| c)
            .filter(|c| c.fix_pos().is_some() && self.cls_shown.as_ref().map(|p| c.index > p.index).unwrap_or(true))
            .cloned()
            .collect();
        for c in ready {
            self.attach_classical(c, false);
        }
        self.reconstruct_from_frame(index);
    }

    /// No TX log (a Poori build before it): the fix BASIR's selection rule picks, marked unconfirmed.
    fn reconstruct_wanted(&self) -> bool {
        self.tx_log == TxLog::None && self.cfg.source != Source::Offline && self.cfg.source != Source::Unknown
    }

    fn reconstruct_from_frame(&mut self, index: i64) {
        if !self.reconstruct_wanted() {
            return;
        }
        let Some(b) = self.recent.back().filter(|b| b.index == index).cloned() else { return };
        let cls = self.classical.get(&index).filter(|c| self.cfg.classical_tx && c.fix_pos().is_some()).cloned();
        let matcher_wins = b.fix.is_some() && (cls.is_none() || b.inliers.unwrap_or(0) >= self.cfg.prefer_over_inliers);
        if matcher_wins {
            let fix = b.fix.unwrap();
            self.show_reconstructed(&b, fix, FixSource::Matcher, None);
        } else if let Some(c) = cls {
            let src = if c.source == Some(ClsSource::Filter) { FixSource::ClassicalFilter } else { FixSource::ClassicalSingle };
            self.show_reconstructed(&b, c.fix_pos().unwrap(), src, Some(&c));
        }
    }

    fn reconstruct_from_classical(&mut self, c: &ClassicalRec) {
        if !self.reconstruct_wanted() || !self.cfg.classical_tx {
            return;
        }
        let Some(b) = self.recent.iter().rev().find(|b| b.index == c.index).cloned() else { return };
        let matcher_wins = b.fix.is_some() && b.inliers.unwrap_or(0) >= self.cfg.prefer_over_inliers;
        // a fix of a later frame is on screen already: this one is history (its trail point stays)
        if matcher_wins || self.sent_shown.as_ref().map(|s| s.frame_index > Some(c.index)).unwrap_or(false) {
            return;
        }
        let src = if c.source == Some(ClsSource::Filter) { FixSource::ClassicalFilter } else { FixSource::ClassicalSingle };
        if let Some(p) = c.fix_pos() {
            self.show_reconstructed(&b, p, src, Some(c));
        }
    }

    fn show_reconstructed(&mut self, b: &Brief, fix: (f64, f64), source: FixSource, c: Option<&ClassicalRec>) {
        let margin = c.and_then(|c| c.margin_over_gate()).filter(|_| source == FixSource::ClassicalSingle);
        let mass = c.and_then(|c| c.filt_mass).filter(|_| source == FixSource::ClassicalFilter);
        // Poori's Quality is a function of the fix: BASIR's own tables give what it sent
        let sigma = (self.cfg.protocol == Protocol::Poori).then(|| {
            let kind = b.matcher.as_deref().and_then(|m| self.cfg.matcher_kind(m));
            let agl = if source == FixSource::Matcher { b.agl } else { c.and_then(|c| c.agl).or(b.agl) };
            super::quality::predicted_sigma_m(source, agl, kind, b.inliers, margin, mass)
        });
        let view = SentView {
            pos: ll(fix),
            age_s: 0.0,
            source,
            matcher: if source == FixSource::Matcher { b.matcher.clone() } else { None },
            inliers: if source == FixSource::Matcher { b.inliers } else { None },
            margin,
            mass,
            sigma_m: sigma,
            quality: sigma.map(super::quality::quality_from_sigma),
            input: Some(ll(b.pos)),
            err_m: Some(distance_m(b.pos, fix)),
            frame_index: Some(b.index),
            current: true,
            confirmed: false,
        };
        self.trail.push(TrailPt(K_SENT, b.t, fix.0, fix.1));
        let at = self.shown.as_ref().map(|s| s.available).unwrap_or(b.t);
        self.last_fix_at = Some(at);
        self.sent_shown = Some(ShownSent { view, wall: at, frame_index: Some(b.index), fc: b.fc });
    }

    /// Fixes whose frame is now on screen, or that waited long enough.
    fn release_sent(&mut self, now: f64) {
        let hold = match self.mode {
            Mode::Live => self.playout.delay + 2.0,
            Mode::Replay => 0.0,
        };
        let (shown_index, shown_fc) = match &self.shown {
            Some(s) => (Some(s.rec.index), s.rec.fc),
            None => (None, None),
        };
        while let Some((s, arrival)) = self.sent_pending.front() {
            let ready_by_frame = match (s.protocol, s.frame_index, s.fc) {
                (Protocol::Poori, Some(i), _) => shown_index.map(|x| x >= i).unwrap_or(false),
                (Protocol::Mohajer, _, Some(fc)) => shown_fc.map(|x| x >= fc).unwrap_or(false),
                _ => true,
            };
            if !(ready_by_frame || now - arrival >= hold) {
                break;
            }
            let (s, arrival) = self.sent_pending.pop_front().unwrap();
            self.show_sent(s, arrival);
        }
    }

    fn show_sent(&mut self, s: SentRec, arrival: f64) {
        let Some(fix) = s.fix else { return };
        let mut view = SentView {
            pos: ll(fix),
            age_s: 0.0,
            source: s.source,
            matcher: s.matcher.clone(),
            inliers: s.inliers,
            margin: None,
            mass: None,
            sigma_m: s.sigma_m,
            quality: s.quality,
            input: s.input.map(ll),
            err_m: s.accuracy_m.or_else(|| s.input.map(|i| distance_m(i, fix))),
            frame_index: s.frame_index,
            current: false,
            confirmed: true,
        };
        // the frame it was made from: by index (Poori), by frame counter (MOHAJER)
        let brief = match (s.frame_index, s.fc) {
            (Some(i), _) => self.recent.iter().rev().find(|b| b.index == i).cloned(),
            (None, Some(fc)) => self.recent.iter().rev().find(|b| b.fc == Some(fc)).cloned(),
            _ => None,
        };
        let mut t = brief.as_ref().map(|b| b.t);
        if let Some(b) = &brief {
            view.frame_index = Some(b.index);
            if view.input.is_none() {
                view.input = Some(ll(b.pos));
                view.err_m = Some(distance_m(b.pos, fix));
            }
            let cls = self.classical.get(&b.index);
            if view.source == FixSource::Unknown {
                if b.fix.map(|m| near(m, fix)).unwrap_or(false) {
                    view.source = FixSource::Matcher;
                } else if let Some(c) = cls.filter(|c| c.fix_pos().map(|p| near(p, fix)).unwrap_or(false)) {
                    view.source = if c.source == Some(ClsSource::Filter) { FixSource::ClassicalFilter } else { FixSource::ClassicalSingle };
                }
            }
            if view.source == FixSource::Matcher {
                view.inliers = view.inliers.or(b.inliers);
                view.matcher = view.matcher.or_else(|| b.matcher.clone());
            }
            if let Some(c) = cls {
                match view.source {
                    FixSource::ClassicalSingle => view.margin = c.margin_over_gate(),
                    FixSource::ClassicalFilter => view.mass = c.filt_mass,
                    _ => {}
                }
            }
        }
        if t.is_none() {
            t = self.shown.as_ref().map(|x| x.rec.t);
        }
        self.trail.push(TrailPt(K_SENT, t.unwrap_or(0.0), fix.0, fix.1));
        let at = match self.mode {
            Mode::Live => arrival,
            Mode::Replay => s.wall,
        };
        self.last_fix_at = Some(self.last_fix_at.map(|x| x.max(at)).unwrap_or(at));
        self.sent_shown = Some(ShownSent { view, wall: s.wall, frame_index: brief.as_ref().map(|b| b.index).or(s.frame_index), fc: s.fc.or(brief.and_then(|b| b.fc)) });
    }

    fn release_frames(&mut self, now: f64) {
        while let Some((f, _)) = self.pending.front() {
            if self.playout.due(f.t) > now {
                break;
            }
            let (f, a) = self.pending.pop_front().unwrap();
            self.show(f, a);
        }
    }

    fn median_step(&self) -> f64 {
        if self.steps.is_empty() {
            return 0.25;
        }
        let mut v: Vec<f64> = self.steps.iter().copied().collect();
        v.sort_by(|a, b| a.total_cmp(b));
        v[v.len() / 2]
    }

    /// Seconds after which the frame on screen counts as stale.
    pub fn stale_after(&self) -> f64 {
        (self.median_step() * 4.0).max(1.5) + if self.mode == Mode::Live { self.playout.delay } else { 0.0 }
    }

    fn masih(&self, now: f64, bridge: Option<&crate::live::LiveView>) -> Option<MasihView> {
        let tel = bridge.and_then(|b| b.telemetry.as_ref().map(|t| (t, b.telemetry_age_s.unwrap_or(f64::INFINITY))));
        if let Some((t, age)) = tel.filter(|(_, age)| *age < 5.0) {
            let state = t.get("state").and_then(|s| s.as_str()).unwrap_or("").to_string();
            if !state.is_empty() && state != "DISABLED" {
                let ins = match (num(t, "ins_lat"), num(t, "ins_lon")) {
                    (Some(a), Some(b)) => super::tsv::valid_ll(a, b),
                    _ => None,
                };
                let searching = state == "MASIH_SEARCH" || state == "MASIH_CONFIRM";
                let off_n = num(t, "manual_offset_n").unwrap_or(0.0) + num(t, "offset_n").unwrap_or(0.0);
                let off_e = num(t, "manual_offset_e").unwrap_or(0.0) + num(t, "offset_e").unwrap_or(0.0);
                let cell = match (num(t, "map_center_lat"), num(t, "map_center_lon")) {
                    (Some(a), Some(b)) => super::tsv::valid_ll(a, b).map(ll),
                    _ => None,
                };
                return Some(MasihView {
                    state,
                    age_s: age,
                    home: ins.map(|p| ll(ned_offset_to_latlon(p.0, p.1, off_n, off_e))).filter(|_| searching),
                    reach_m: num(t, "reach_m").filter(|r| *r > 1.0 && searching),
                    cell: cell.filter(|_| searching),
                    roi_m: num(t, "roi_m").filter(|r| *r > 1.0 && searching),
                    lap: t.get("lap").and_then(|x| x.as_i64()).filter(|l| *l > 0),
                    since_match_s: num(t, "seconds_since_match"),
                });
            }
        }
        // without the bridge: the state the classical row recorded, while it is recent
        let c = self.classical.values().next_back().or(self.cls_shown.as_ref())?;
        let st = c.masih_state.clone()?;
        let shown_t = self.shown.as_ref().map(|s| s.rec.t)?;
        let age = (shown_t - c.t.unwrap_or(shown_t)).abs();
        let _ = now;
        (age < 10.0).then(|| MasihView { state: st, age_s: age, ..Default::default() })
    }

    fn link(&self, now: f64, bridge: Option<&crate::live::LiveView>) -> LinkView {
        let bnow = self.board_now(now);
        let mut v = LinkView { protocol: self.cfg.protocol, ..Default::default() };
        if self.tx_log != TxLog::None || !self.ticks.is_empty() {
            let first = self.ticks.front().map(|x| x.0).unwrap_or(bnow);
            let span3 = (bnow - first).clamp(1.0, 3.0);
            let span10 = (bnow - first).clamp(1.0, 10.0);
            let n3 = self.ticks.iter().filter(|x| x.0 > bnow - 3.0 && x.0 <= bnow + 0.5).count();
            let f10 = self.ticks.iter().filter(|x| x.1 && x.0 > bnow - 10.0 && x.0 <= bnow + 0.5).count();
            if !self.ticks.is_empty() {
                v.tx_hz = Some(n3 as f64 / span3);
                v.fix_hz = Some(f10 as f64 / span10);
                v.tx_age_s = self.ticks.back().map(|x| (bnow - x.0).max(0.0));
            }
            v.tx_errors = Some(self.counters.back().map(|c| c.1.tx_errors).unwrap_or(self.tick_failed));
        }
        if let (Some(last), Some(first)) = (self.counters.back(), self.counters.iter().find(|x| x.0 >= self.counters.back().map(|l| l.0).unwrap_or(0.0) - 3.0)) {
            if last.0 - first.0 > 0.5 && bnow - last.0 < 2.0 {
                v.rx_hz = Some((last.1.rx_packets.saturating_sub(first.1.rx_packets)) as f64 / (last.0 - first.0));
                v.rx_from = Some("tx_log");
            }
            v.crc_errors = Some(last.1.rx_crc_errors);
            let ten = self.counters.iter().find(|x| x.0 >= last.0 - 10.0).map(|x| x.1.rx_crc_errors).unwrap_or(last.1.rx_crc_errors);
            v.crc_recent = Some(last.1.rx_crc_errors.saturating_sub(ten));
        }
        if let Some((rx, wall)) = &self.rx {
            v.rx_age_s = Some(rx.age_ms.unwrap_or(0.0) / 1000.0 + (bnow - wall).max(0.0));
        }
        if let Some(b) = bridge {
            let fresh = b.status_age_s.map(|a| a < 5.0).unwrap_or(false);
            if fresh {
                if v.rx_hz.is_none() || self.cfg.protocol == Protocol::Mohajer {
                    if let Some(hz) = b.mohajer_hz {
                        v.rx_hz = Some(hz);
                        v.rx_from = Some("bridge");
                    }
                }
                v.invalid = b.status.as_ref().and_then(|s| s.get("link_invalid_frames")).and_then(|x| x.as_u64());
            }
        }
        if v.rx_hz.is_none() && self.cfg.protocol == Protocol::Mohajer {
            // MOHAJER packets per second from the counter its TX ticks echo (100 Hz when it sends)
            if let Some(&(w1, _)) = self.mohajer_fc.back() {
                let win: Vec<&(f64, i64)> = self.mohajer_fc.iter().filter(|x| x.0 >= w1 - 3.0).collect();
                let (w0, f0) = (win[0].0, win[0].1);
                let f1 = win.iter().map(|x| x.1).max().unwrap_or(f0);
                if w1 - w0 > 0.5 && bnow - w1 < 2.0 {
                    v.rx_hz = Some(((f1 - f0).max(0)) as f64 / (w1 - w0));
                    v.rx_from = Some("tx_log");
                }
            }
        }
        if v.rx_hz.is_none() && self.cfg.source != Source::Offline && self.cfg.source != Source::Unknown {
            // the frames' packet counters over their own time: MOHAJER's frame counter (100 Hz), or
            // under Poori BASIR's own count of the autopilot packets it received
            let fresh = self.shown.as_ref().map(|s| now - s.available < self.stale_after()).unwrap_or(false);
            let pts: Vec<(f64, i64)> = self.recent.iter().rev().take(40).filter_map(|b| b.fc.map(|fc| (b.t, fc))).collect();
            if fresh && pts.len() >= 3 {
                let (t1, c1) = pts[0];
                if let Some(&(t0, c0)) = pts.iter().find(|p| t1 - p.0 >= 2.0).or(pts.last()) {
                    if t1 - t0 > 0.5 && c1 > c0 {
                        v.rx_hz = Some((c1 - c0) as f64 / (t1 - t0));
                        v.rx_from = Some("frames");
                    }
                }
            }
        }
        v
    }

    fn state(&self, now: f64, frame_fresh: bool, bridge: Option<&crate::live::LiveView>, masih: Option<&MasihView>, link: &LinkView) -> BasirState {
        let bridge_fresh = bridge.map(|b| b.status_age_s.map(|a| a < 5.0).unwrap_or(false) || b.telemetry_age_s.map(|a| a < 5.0).unwrap_or(false)).unwrap_or(false);
        if self.mode == Mode::Live {
            if !self.feed_connected && !bridge_fresh {
                return BasirState::NoFeed;
            }
            if self.alive == Some(false) {
                return BasirState::Stopped;
            }
        }
        let status = bridge.filter(|b| b.status_age_s.map(|a| a < 5.0).unwrap_or(false)).and_then(|b| b.status.as_ref());
        let phase = status.and_then(|s| s.get("state")).and_then(|x| x.as_str()).unwrap_or("");
        let cam_err = status.and_then(|s| s.get("camera_error")).and_then(|x| x.as_str()).map(|e| !e.is_empty()).unwrap_or(false);
        if !frame_fresh {
            let recent = |t: Option<f64>| t.map(|x| now - x < 30.0).unwrap_or(false);
            if self.cfg.source == Source::Camera && (cam_err || phase.contains("camera start FAILED") || phase.contains("camera recovery FAILED") || phase == "waiting camera" || recent(self.camera_fail_at)) {
                return BasirState::NoCamera;
            }
            let rx_silent = link.rx_age_s.map(|a| a > 1.5).unwrap_or(false) || link.rx_hz.map(|h| h < 0.5).unwrap_or(false);
            if phase.contains("waiting MOHAJER") || phase == "unpaired frame" || rx_silent || (recent(self.unpaired_at) && self.mode == Mode::Live) {
                return BasirState::WaitingAutopilot;
            }
            if self.shown.is_none() {
                return BasirState::Starting;
            }
            return BasirState::NoFrames;
        }
        if let Some(m) = masih {
            match m.state.as_str() {
                "MASIH_SEARCH" => return BasirState::Searching,
                "MASIH_CONFIRM" => return BasirState::Confirming,
                "LOST_WAIT" => return BasirState::Lost,
                "TRACKING" => return BasirState::Tracking,
                _ => {}
            }
        }
        let recent_fix = self.last_fix_at.map(|t| now - t < 3.0 + self.median_step() * 2.0).unwrap_or(false);
        if recent_fix { BasirState::Tracking } else { BasirState::NoFix }
    }

    /// The picture at `now`; takes the trail points added since the last call.
    pub fn view(&mut self, now: f64, bridge: Option<&crate::live::LiveView>) -> GroundView {
        if self.mode == Mode::Live {
            self.release_frames(now);
        }
        self.release_sent(now);
        self.seq += 1;
        let stale_after = self.stale_after();
        let frame = self.shown.as_ref().map(|s| {
            let mut v = s.view.clone();
            v.age_s = (now - s.available).max(0.0);
            v.stale = v.age_s > stale_after;
            v
        });
        let frame_fresh = frame.as_ref().map(|f| f.age_s < stale_after).unwrap_or(false);
        let (shown_index, shown_fc, shown_t) = match &self.shown {
            Some(s) => (Some(s.rec.index), s.rec.fc, Some(s.rec.t)),
            None => (None, None, None),
        };
        let bnow = self.board_now(now);
        let sent = self.sent_shown.as_ref().map(|s| {
            let mut v = s.view.clone();
            v.age_s = match self.mode {
                Mode::Live if v.confirmed => (bnow - s.wall).max(0.0),
                _ => (now - s.wall).max(0.0),
            };
            v.current = match (s.frame_index, shown_index) {
                (Some(a), Some(b)) => a == b,
                _ => matches!((s.fc, shown_fc), (Some(a), Some(b)) if a == b),
            };
            v
        });
        let classical = self.cls_shown.as_ref().and_then(|c| {
            let pos = c.fix_pos()?;
            let t = self.recent.iter().rev().find(|b| b.index == c.index).map(|b| b.t).or(c.t);
            Some(ClassicalView {
                index: c.index,
                pos: ll(pos),
                kind: c.source?,
                margin: c.margin_over_gate().filter(|_| c.source == Some(ClsSource::Single)),
                mass: c.filt_mass.filter(|_| c.source == Some(ClsSource::Filter)),
                behind_s: match (shown_t, t) {
                    (Some(a), Some(b)) => (a - b).max(0.0),
                    _ => 0.0,
                },
            })
        });
        let masih = self.masih(now, bridge);
        let link = self.link(now, bridge);
        let state = self.state(now, frame_fresh, bridge, masih.as_ref(), &link);
        let live_input = match (&self.rx, self.mode) {
            (Some((rx, wall)), Mode::Live) if !frame_fresh => {
                let age = rx.age_ms.unwrap_or(0.0) / 1000.0 + (bnow - wall).max(0.0);
                rx.pos.filter(|_| age < 2.0).map(|p| LiveInput { pos: ll(p), age_s: age, yaw: rx.yaw })
            }
            _ => None,
        };
        let bridge_on = bridge.map(|b| b.streaming && (b.status_age_s.map(|a| a < 5.0).unwrap_or(false) || b.telemetry_age_s.map(|a| a < 5.0).unwrap_or(false))).unwrap_or(false);
        let feed = FeedView {
            connected: self.feed_connected || self.mode == Mode::Replay,
            bridge: bridge_on,
            error: self.feed_error.clone(),
            data_age_s: self.last_data.map(|d| (now - d).max(0.0)),
            warning: self.feed_warn.as_ref().filter(|w| now - w.0 < 15.0 && self.last_data.map(|d| d < w.0).unwrap_or(true)).map(|w| w.1.clone()),
            delay_s: if self.mode == Mode::Live { self.playout.delay } else { 0.0 },
            log: self.log.iter().rev().take(3).map(|x| x.1.clone()).collect(),
        };
        let reset = std::mem::take(&mut self.reset);
        GroundView {
            seq: self.seq,
            run: self.run.clone(),
            state,
            frame: frame.map(|mut f| {
                if f.age_s > stale_after {
                    // a frame this old is shown for what it is: its age says so
                    f.step_s = None;
                }
                f
            }),
            sent,
            classical,
            masih,
            link,
            trail: std::mem::take(&mut self.trail),
            reset,
            replay: None,
            live_input,
            feed,
        }
    }

    /// The shown frame's index, for a replay's bookkeeping.
    pub fn shown_index(&self) -> Option<i64> {
        self.shown.as_ref().map(|s| s.rec.index)
    }
}

/// The ground footprint and axis of one frame (lat/lon), for the tests and the demo tools.
pub fn footprint_latlon(cfg: &RunConfig, f: &FrameRec) -> Option<[(f64, f64); 4]> {
    let p = camera_footprint(&cfg.lens, f.agl?, f.roll?, f.pitch?, f.yaw?, cfg.heading_offset_deg, cfg.attitude_uses_offset)?;
    Some(p.corners_ne.map(|ne| geom::ned_offset_to_latlon(f.pos.0, f.pos.1, ne.0, ne.1)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground::records::{FileKind, MatchStatus};

    fn frame(index: i64, t: f64, lat: f64) -> FrameRec {
        FrameRec {
            index,
            fc: Some(1000 + index * 10),
            t,
            pos: (lat, 51.5),
            alt_m: Some(1600.0),
            roll: Some(1.0),
            pitch: Some(-1.0),
            yaw: Some(90.0),
            vn: Some(0.0),
            ve: Some(50.0),
            speed: Some(50.0),
            agl: Some(600.0),
            status: MatchStatus::Match,
            matcher: Some("loma_trt".into()),
            matches: Some(300),
            inliers: Some(120),
            reproj_px: Some(1.2),
            filter_reason: None,
            heading_used: Some(270.0),
            heading_est: Some(269.0),
            raw: Some((lat + 0.0005, 51.5003)),
            est: Some((lat + 0.0004, 51.5002)),
            err_m: Some(50.0),
            t_match_ms: Some(140.0),
            t_frame_ms: Some(180.0),
            cam_speed: None,
            cam_course: None,
            patch_m: None,
        }
    }

    fn poori_cfg() -> RunConfig {
        let mut c = RunConfig::parse("[poori]\nenabled = true\n[hil_camera_serial]\nenabled = true\n[matcher.1]\nname = loma\ntype = loma_trt\n[classical]\nenabled = true\nfilter = true\n[data]\nheading_offset_deg = 180\n[processing]\nattitude_correction_use_heading_offset = false\n[map]\nlens_width = 1456\nlens_height = 1088\nlens_dfov = 87\n");
        c.label = None;
        c
    }

    fn poori_fix(frame_index: i64, wall: f64, lat: f64) -> SentRec {
        SentRec {
            wall,
            protocol: Protocol::Poori,
            ok: true,
            fix: Some((lat + 0.0004, 51.5002)),
            raw: None,
            quality: Some(90),
            sigma_m: Some(9.6),
            accuracy_m: Some(49.9),
            source: FixSource::Matcher,
            matcher: Some("loma".into()),
            frame_index: Some(frame_index),
            fc: None,
            inliers: Some(120),
            input: Some((lat, 51.5)),
            heading_deg: Some(269.0),
            rx: None,
            counters: Some(LinkCounters { tx_packets: frame_index as u64, rx_packets: frame_index as u64 * 5, ..Default::default() }),
        }
    }

    #[test]
    fn bursts_play_out_at_their_own_pace() {
        let mut g = GroundState::new(Mode::Live);
        g.set_run("/r/run_1", "/r/run_1", poori_cfg(), TxLog::Poori, Some(true));
        g.set_feed(true, None);
        // ten frames at 10 Hz arrive at once every second (BASIR's flush every ten rows)
        let mut shown = Vec::new();
        let mut now = 1000.0;
        for burst in 0..6 {
            let base = burst as f64;
            for k in 0..10 {
                let i = burst * 10 + k;
                g.push(Record::Frame(frame(i, base + k as f64 * 0.1, 33.9 + i as f64 * 1e-5)), 1000.0 + base + 1.0, false);
            }
            for _ in 0..10 {
                let v = g.view(now, None);
                shown.push((now, v.frame.as_ref().map(|f| f.index)));
                now += 0.1;
            }
        }
        // after the first burst the frames come one per tick, in order, none skipped
        let late: Vec<i64> = shown.iter().filter(|x| x.0 > 1003.0).filter_map(|x| x.1).collect();
        assert!(late.windows(2).all(|w| w[1] - w[0] <= 2 && w[1] >= w[0]), "{late:?}");
        let jumps = late.windows(2).filter(|w| w[1] - w[0] > 1).count();
        assert!(jumps <= 2, "smooth after warm-up: {late:?}");
        assert!(g.playout.delay > 0.8 && g.playout.delay <= 1.1, "delay covers the burst: {}", g.playout.delay);
    }

    #[test]
    fn a_sent_fix_waits_for_its_frame_and_measures_from_its_own_input() {
        let mut g = GroundState::new(Mode::Live);
        g.set_run("/r/run_1", "/r/run_1", poori_cfg(), TxLog::Poori, Some(true));
        g.set_feed(true, None);
        g.heartbeat(5000.0, 1000.0);
        // the TX log is real time; the frames come a burst later
        g.push(Record::Sent(poori_fix(4, 5000.5, 33.9 + 4e-5)), 1000.5, false);
        let v = g.view(1000.6, None);
        assert!(v.sent.is_none(), "not before its frame");
        for i in 0..10 {
            g.push(Record::Frame(frame(i, 100.0 + i as f64 * 0.1, 33.9 + i as f64 * 1e-5)), 1001.0, false);
        }
        let mut seen = None;
        let mut t = 1001.0;
        while t < 1004.0 {
            let v = g.view(t, None);
            if let (Some(s), Some(f)) = (&v.sent, &v.frame) {
                seen.get_or_insert((f.index, s.clone()));
            }
            t += 0.05;
        }
        let (idx, s) = seen.expect("the fix is shown");
        assert_eq!(idx, 4, "with its own frame");
        assert!(s.confirmed && s.current);
        assert_eq!(s.input, Some([33.9 + 4e-5, 51.5]));
        assert_eq!(s.err_m, Some(49.9), "Poori's own accuracy");
        assert_eq!(s.sigma_m, Some(9.6));
    }

    #[test]
    fn a_mohajer_fix_is_placed_by_its_frame_counter_and_its_source_found() {
        let mut g = GroundState::new(Mode::Replay);
        let cfg = RunConfig::parse("[hil_serial]\nenabled = true\ntx_rate_hz = 10\n[matcher.1]\nname = loma\ntype = loma_trt\n[classical]\nenabled = true\n");
        g.set_run("/r/run_2", "/r/run_2", cfg, TxLog::Mohajer, None);
        let f = frame(7, 50.0, 33.9);
        let fix = f.est.unwrap();
        g.push(Record::Frame(f), 50.0, false);
        let mut s = poori_fix(7, 50.05, 33.9);
        s.protocol = Protocol::Mohajer;
        s.frame_index = None;
        s.fc = Some(1070);
        s.source = FixSource::Unknown;
        s.input = None;
        s.accuracy_m = None;
        s.sigma_m = None;
        s.quality = None;
        s.matcher = None;
        s.inliers = None;
        s.fix = Some(((fix.0 * 1e7).round() / 1e7, (fix.1 * 1e7).round() / 1e7));
        g.push(Record::Sent(s), 50.05, false);
        let v = g.view(50.1, None);
        let sent = v.sent.unwrap();
        assert_eq!(sent.source, FixSource::Matcher);
        assert_eq!(sent.inliers, Some(120));
        assert_eq!(sent.frame_index, Some(7));
        assert!((sent.err_m.unwrap() - distance_m((33.9, 51.5), fix)).abs() < 0.1);
        assert_eq!(sent.sigma_m, None, "MOHAJER sends no sigma");
        assert!(v.trail.iter().any(|p| p.0 == K_SENT) && v.trail.iter().any(|p| p.0 == K_MATCH) && v.trail.iter().any(|p| p.0 == K_INPUT));
    }

    #[test]
    fn stale_data_says_so_and_the_state_follows() {
        let mut g = GroundState::new(Mode::Live);
        g.set_run("/r/run_3", "/r/run_3", poori_cfg(), TxLog::Poori, Some(true));
        g.set_feed(true, None);
        g.heartbeat(2000.0, 1000.0);
        for i in 0..20 {
            g.push(Record::Frame(frame(i, 10.0 + i as f64 * 0.1, 33.9)), 1000.0 + i as f64 * 0.1, false);
            g.push(Record::Sent(poori_fix(i, 2000.0 + i as f64 * 0.1, 33.9)), 1000.0 + i as f64 * 0.1, false);
        }
        let v = g.view(1002.2, None);
        assert_eq!(v.state, BasirState::Tracking);
        assert!(v.frame.as_ref().unwrap().age_s < 0.5);
        assert!(v.link.tx_hz.unwrap() > 5.0);
        // nothing more: ages grow, the state leaves "tracking", the link reads silent
        let v = g.view(1010.0, None);
        assert!(v.frame.as_ref().unwrap().age_s > 7.0, "{:?}", v.frame.as_ref().map(|f| f.age_s));
        assert_ne!(v.state, BasirState::Tracking);
        assert_eq!(v.link.tx_hz, Some(0.0));
        assert!(v.sent.unwrap().age_s > 7.0);
        g.set_alive(false);
        assert_eq!(g.view(1011.0, None).state, BasirState::Stopped);
        g.set_feed(false, Some("ssh".into()));
        assert_eq!(g.view(1012.0, None).state, BasirState::NoFeed);
    }

    #[test]
    fn mohajers_pulse_comes_from_the_tx_ticks() {
        let mut g = GroundState::new(Mode::Live);
        let cfg = RunConfig::parse("[hil_camera_serial]\nenabled = true\n[hil_serial]\ntx_rate_hz = 10\n[matcher.1]\nname = loma\ntype = loma_trt\n");
        g.set_run("/r/m", "/r/m", cfg, TxLog::Mohajer, Some(true));
        g.set_feed(true, None);
        g.heartbeat(3000.0, 1000.0);
        let tick = |fc: i64, wall: f64| SentRec {
            wall,
            protocol: Protocol::Mohajer,
            ok: true,
            fix: None,
            raw: None,
            quality: None,
            sigma_m: None,
            accuracy_m: None,
            source: FixSource::Unknown,
            matcher: None,
            frame_index: None,
            fc: Some(fc),
            inliers: None,
            input: None,
            heading_deg: None,
            rx: None,
            counters: None,
        };
        for i in 0..40 {
            g.push(Record::Sent(tick(500 + i * 10, 3000.0 + i as f64 * 0.1)), 1000.0 + i as f64 * 0.1, false);
        }
        let v = g.view(1004.0, None);
        let hz = v.link.rx_hz.unwrap();
        assert!((hz - 100.0).abs() < 1.0, "{hz}");
        assert_eq!(v.link.rx_from, Some("tx_log"));
        assert!((v.link.tx_hz.unwrap() - 10.0).abs() < 0.5);
        // MOHAJER goes quiet: the ticks go on, their counter stands still
        for i in 40..80 {
            g.push(Record::Sent(tick(890, 3000.0 + i as f64 * 0.1)), 1000.0 + i as f64 * 0.1, false);
        }
        let v = g.view(1008.0, None);
        assert_eq!(v.link.rx_hz, Some(0.0));
        assert_eq!(v.state, BasirState::WaitingAutopilot, "no frames and a silent link");
    }

    #[test]
    fn the_same_history_twice_is_seen_once() {
        let mut g = GroundState::new(Mode::Live);
        g.set_run("/r/run_h", "/r/run_h", poori_cfg(), TxLog::Poori, Some(true));
        g.set_feed(true, None);
        let send = |g: &mut GroundState| {
            for i in 0..20 {
                g.push(Record::Frame(frame(i, 10.0 + i as f64 * 0.2, 33.9 + i as f64 * 1e-4)), 1000.0, true);
                g.push(Record::Sent(poori_fix(i, 2000.0 + i as f64 * 0.2, 33.9 + i as f64 * 1e-4)), 1000.0, true);
            }
        };
        send(&mut g);
        let v = g.view(1000.1, None);
        let n = v.trail.len();
        assert!(n >= 40, "{n}");
        assert_eq!(v.frame.as_ref().unwrap().index, 19);
        // the link dropped, the feed attached again and sent the same rows
        send(&mut g);
        let v = g.view(1000.2, None);
        assert!(v.trail.is_empty(), "nothing new: {:?}", v.trail.len());
        assert_eq!(v.frame.as_ref().unwrap().index, 19);
        assert!(!v.trail.iter().any(|p| p.0 == K_BREAK), "and no break in the line");
    }

    #[test]
    fn a_new_run_folder_starts_the_picture_again() {
        let mut g = GroundState::new(Mode::Live);
        g.set_run("/r/run_a", "/r/run_a", poori_cfg(), TxLog::Poori, Some(true));
        g.push(Record::Frame(frame(1, 1.0, 33.9)), 1000.0, true);
        let v = g.view(1000.1, None);
        assert!(v.reset && v.frame.is_some());
        assert!(!g.view(1000.2, None).reset);
        g.set_run("/r/run_a", "/r/run_a", poori_cfg(), TxLog::Poori, Some(true));
        assert!(!g.view(1000.3, None).reset && g.shown.is_some(), "the same folder again keeps it");
        g.set_run("/r/run_b", "/r/run_b", poori_cfg(), TxLog::Poori, Some(true));
        let v = g.view(1000.4, None);
        assert!(v.reset && v.frame.is_none() && v.sent.is_none());
        assert_eq!(v.run.unwrap().name, "run_b");
    }

    #[test]
    fn without_a_poori_tx_log_the_fix_is_reconstructed_and_marked_so() {
        let mut g = GroundState::new(Mode::Replay);
        g.set_run("/r/old", "/r/old", poori_cfg(), TxLog::None, None);
        let mut weak = frame(3, 3.0, 33.9);
        weak.inliers = Some(12);
        g.push(Record::Frame(weak), 3.0, false);
        let v = g.view(3.0, None);
        let s = v.sent.unwrap();
        assert_eq!((s.source, s.confirmed), (FixSource::Matcher, false));
        // a classical fix for the same frame beats a matcher fix under prefer_over_inliers (30)
        let h = super::super::tsv::Header::parse("frame_index\ttimestamp_sec\tran\treason\tevaluated\tfix\taccepted\tconsistency\tmasih_state\tcls_lat_deg\tcls_lon_deg\tmargin\tgate\tfilt_upd\tfilt_mass\tfilt_fix\tfilt_lat_deg\tfilt_lon_deg\tsource");
        let line = "3\t3.0\t1\t-\t1\t1\t1\tmedian\t-\t33.91\t51.51\t0.3\t0.2\t0\t\t0\t\t\tsingle";
        let rec = super::super::records::parse_line(FileKind::Classical, &h, line).unwrap();
        g.push(rec, 3.0, false);
        let v = g.view(3.05, None);
        let s = v.sent.unwrap();
        assert_eq!(s.source, FixSource::ClassicalSingle);
        assert_eq!(s.pos, [33.91, 51.51]);
        assert!((s.margin.unwrap() - 1.5).abs() < 1e-9);
        assert!(!s.confirmed);
        assert_eq!(v.classical.unwrap().kind, ClsSource::Single);
    }

    #[test]
    fn the_footprint_is_the_frames_own() {
        let mut g = GroundState::new(Mode::Replay);
        g.set_run("/r/x", "/r/x", poori_cfg(), TxLog::Poori, None);
        let f = frame(1, 1.0, 33.9);
        let want = footprint_latlon(g.config(), &f).unwrap();
        g.push(Record::Frame(f.clone()), 1.0, false);
        let v = g.view(1.0, None).frame.unwrap();
        let fp = v.footprint.unwrap();
        for i in 0..4 {
            assert_eq!(fp[i], [want[i].0, want[i].1]);
        }
        // the axis point is north/east of the input by the tilt (raw yaw: use_heading_offset = false)
        let ax = geom::optical_axis_ground_offset_ned_m(1.0, -1.0, 90.0, 600.0).unwrap();
        let (n, e) = geom::ne_between(f.pos, (v.axis.unwrap()[0], v.axis.unwrap()[1]));
        assert!((n - ax.0).abs() < 1e-3 && (e - ax.1).abs() < 1e-3);
    }
}
