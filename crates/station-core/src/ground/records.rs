//! One row of each of BASIR's run files as a typed record: a processed frame (the main TSV), the
//! classical stage's verdict on it (`<name>_classical.tsv`), and a packet sent to the autopilot
//! (`basir_tx_sent.tsv` for MOHAJER, `basir_poori_tx.tsv` for Poori).

use serde::Serialize;

use super::run::Protocol;
use super::tsv::{valid_ll, Header, Row};

/// Which run file a header belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    Main,
    Classical,
    TxSent,
    PooriTx,
}

impl FileKind {
    pub fn from_tag(s: &str) -> Option<FileKind> {
        Some(match s {
            "main" => FileKind::Main,
            "classical" => FileKind::Classical,
            "tx_sent" => FileKind::TxSent,
            "poori_tx" => FileKind::PooriTx,
            _ => return None,
        })
    }

    /// The kind a header says it is, whatever the file is called.
    pub fn of_header(h: &Header) -> Option<FileKind> {
        if h.is(&["frame_index", "fus_lat_deg", "basir_status"]) {
            Some(FileKind::Main)
        } else if h.is(&["frame_index", "ran", "reason", "evaluated"]) {
            Some(FileKind::Classical)
        } else if h.is(&["wall_unix_sec", "valid_LL", "lat_x1e7"]) {
            Some(FileKind::TxSent)
        } else if h.is(&["wall_unix_sec", "status", "quality", "lat_deg"]) {
            Some(FileKind::PooriTx)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MatchStatus {
    /// A position: the match passed every gate.
    Match,
    /// Features matched, no position (a gate refused the homography).
    FeatureOnly,
    NoMatch,
    /// No camera image or no map for the frame.
    NoData,
    #[default]
    Unknown,
}

/// One frame BASIR processed.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FrameRec {
    pub index: i64,
    /// The autopilot packet's frame counter (Poori: BASIR's count of received packets).
    pub fc: Option<i64>,
    /// The frame's own time (`camera_unix_sec`: capture time in camera mode, the dataset's in a replay).
    pub t: f64,
    /// BASIR's input position: the autopilot's (fused) position for this frame.
    pub pos: (f64, f64),
    pub alt_m: Option<f64>,
    pub roll: Option<f64>,
    pub pitch: Option<f64>,
    pub yaw: Option<f64>,
    pub vn: Option<f64>,
    pub ve: Option<f64>,
    pub speed: Option<f64>,
    /// Height above ground BASIR used (DEM, or the autopilot's own under Poori).
    pub agl: Option<f64>,
    pub status: MatchStatus,
    pub matcher: Option<String>,
    pub matches: Option<i64>,
    pub inliers: Option<i64>,
    pub reproj_px: Option<f64>,
    pub filter_reason: Option<String>,
    pub heading_used: Option<f64>,
    pub heading_est: Option<f64>,
    /// The map point under the optical axis (before the attitude correction).
    pub raw: Option<(f64, f64)>,
    /// The position after the attitude correction: what a matcher fix sends.
    pub est: Option<(f64, f64)>,
    pub err_m: Option<f64>,
    /// The matcher's whole wrapper (rotation, matching, homography, attitude), ms.
    pub t_match_ms: Option<f64>,
    pub t_frame_ms: Option<f64>,
    pub cam_speed: Option<f64>,
    pub cam_course: Option<f64>,
    pub patch_m: Option<(f64, f64)>,
}

impl FrameRec {
    /// A main-TSV row; rows without a frame index, time or input position are no frames.
    pub fn from_row(r: &Row) -> Option<FrameRec> {
        let index = r.i64("frame_index")?;
        let t = r.f64("camera_unix_sec")?;
        let pos = r.latlon("fus_lat_deg", "fus_lon_deg")?;
        let status = match r.str("basir_status") {
            Some("MATCH") => MatchStatus::Match,
            Some("FEATURE_ONLY") => MatchStatus::FeatureOnly,
            Some("NO_MATCH") => MatchStatus::NoMatch,
            Some("NO_DATA") => MatchStatus::NoData,
            _ => MatchStatus::Unknown,
        };
        let matched = status == MatchStatus::Match;
        let vn = r.f64("fus_vn_mps");
        let ve = r.f64("fus_ve_mps");
        Some(FrameRec {
            index,
            fc: r.i64("mohajer_frame_counter"),
            t,
            pos,
            alt_m: r.f64("fus_alt_m"),
            roll: r.f64("fus_roll_deg"),
            pitch: r.f64("fus_pitch_deg"),
            yaw: r.f64("fus_yaw_deg"),
            vn,
            ve,
            speed: r.f64("fus_speed_mps").or_else(|| Some(vn?.hypot(ve?))),
            agl: r.f64("altitude_agl_m").filter(|a| *a > 0.1),
            status,
            matcher: r.str("matcher_name").map(String::from),
            matches: r.i64("num_matches"),
            inliers: r.i64("num_inliers"),
            reproj_px: r.f64("homography_reproj_err_px").filter(|v| *v < 900.0),
            filter_reason: r.str("homography_filter_reason").map(String::from),
            heading_used: r.f64("heading_used_deg"),
            heading_est: r.f64("heading_estimated_deg"),
            raw: r.latlon("raw_lat_deg", "raw_lon_deg").filter(|_| matched),
            est: r.latlon("est_lat_deg", "est_lon_deg").filter(|_| matched),
            err_m: r.f64("err_from_fusion_m").filter(|_| matched),
            t_match_ms: r.f64("t_wrapper_ms"),
            t_frame_ms: r.f64("t_frame_total_ms"),
            cam_speed: r.f64("cam_speed"),
            cam_course: r.f64("cam_course_deg"),
            patch_m: match (r.f64("map_patch_width_m"), r.f64("map_patch_height_m")) {
                (Some(w), Some(h)) if w > 0.0 && h > 0.0 => Some((w, h)),
                _ => None,
            },
        })
    }

    /// The matcher's fix: corrected, else raw (as `build_*_from_match` picks them).
    pub fn fix(&self) -> Option<(f64, f64)> {
        if self.status != MatchStatus::Match {
            return None;
        }
        self.est.or(self.raw)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClsSource {
    Filter,
    Single,
}

/// The classical stage on one frame.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ClassicalRec {
    pub index: i64,
    pub t: Option<f64>,
    pub ran: bool,
    pub reason: Option<String>,
    pub evaluated: bool,
    /// The single-frame peak passed the gate.
    pub fix: bool,
    /// 1 sent, 0 rejected or held by the consistency check, -1 no gate-passing fix.
    pub accepted: Option<i64>,
    pub masih_state: Option<String>,
    pub single: Option<(f64, f64)>,
    pub margin: Option<f64>,
    pub gate: Option<f64>,
    pub filt_upd: bool,
    pub filt_mass: Option<f64>,
    pub filt_fix: bool,
    pub filt: Option<(f64, f64)>,
    /// The classical fix BASIR produced for the frame (what the TX may carry), if any.
    pub source: Option<ClsSource>,
    pub agl: Option<f64>,
}

impl ClassicalRec {
    pub fn from_row(r: &Row) -> Option<ClassicalRec> {
        let index = r.i64("frame_index")?;
        let fix = r.flag("fix").unwrap_or(false);
        let accepted = r.i64("accepted");
        let filt_fix = r.flag("filt_fix").unwrap_or(false);
        let source = if r.has_col("source") {
            match r.str("source") {
                Some("filter") => Some(ClsSource::Filter),
                Some("single") => Some(ClsSource::Single),
                _ => None,
            }
        } else if fix && accepted == Some(1) {
            // builds before the grid filter: an accepted single-frame fix was the classical fix
            Some(ClsSource::Single)
        } else {
            None
        };
        Some(ClassicalRec {
            index,
            t: r.f64("timestamp_sec"),
            ran: r.flag("ran").unwrap_or(false),
            reason: r.str("reason").filter(|s| *s != "-").map(String::from),
            evaluated: r.flag("evaluated").unwrap_or(false),
            fix,
            accepted,
            masih_state: r.str("masih_state").filter(|s| *s != "-").map(String::from),
            single: r.latlon("cls_lat_deg", "cls_lon_deg").filter(|_| fix),
            margin: r.f64("margin"),
            gate: r.f64("gate"),
            filt_upd: r.flag("filt_upd").unwrap_or(false),
            filt_mass: r.f64("filt_mass"),
            filt_fix,
            filt: r.latlon("filt_lat_deg", "filt_lon_deg").filter(|_| filt_fix),
            source,
            agl: r.f64("altitude_agl_m"),
        })
    }

    /// The position of the frame's classical fix, as BASIR made it.
    pub fn fix_pos(&self) -> Option<(f64, f64)> {
        match self.source? {
            ClsSource::Filter => self.filt,
            ClsSource::Single => self.single,
        }
    }

    /// The single-frame margin over its gate (>= 1 for a fix).
    pub fn margin_over_gate(&self) -> Option<f64> {
        match (self.margin, self.gate) {
            (Some(m), Some(g)) if g > 0.0 => Some(m / g),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FixSource {
    Matcher,
    ClassicalSingle,
    ClassicalFilter,
    #[default]
    Unknown,
}

impl FixSource {
    pub fn from_log(s: &str) -> FixSource {
        match s {
            "matcher" => FixSource::Matcher,
            "classical_single" => FixSource::ClassicalSingle,
            "classical_filter" => FixSource::ClassicalFilter,
            _ => FixSource::Unknown,
        }
    }
}

/// The autopilot's newest frame at a Poori TX tick.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct RxSample {
    pub t: Option<f64>,
    pub pos: Option<(f64, f64)>,
    pub h_gl: Option<f64>,
    pub roll: Option<f64>,
    pub pitch: Option<f64>,
    pub yaw: Option<f64>,
    pub vn: Option<f64>,
    pub ve: Option<f64>,
    pub age_ms: Option<f64>,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Default)]
pub struct LinkCounters {
    pub tx_packets: u64,
    pub tx_with_fix: u64,
    pub tx_errors: u64,
    pub rx_packets: u64,
    pub rx_crc_errors: u64,
    pub rx_resync_bytes: u64,
}

/// One packet BASIR sent to the autopilot.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SentRec {
    /// Board clock when it was sent.
    pub wall: f64,
    pub protocol: Protocol,
    pub ok: bool,
    /// The fresh fix this packet carried (MOHAJER valid_LL = 1, Poori Status bit 2), as on the wire.
    pub fix: Option<(f64, f64)>,
    /// MOHAJER: the fix before the attitude correction.
    pub raw: Option<(f64, f64)>,
    pub quality: Option<i64>,
    /// The fix's expected 68 % error (m): Poori's log, or 100 - Quality.
    pub sigma_m: Option<f64>,
    /// Poori's Pos Accuracy: the fix's distance from the autopilot position of its frame.
    pub accuracy_m: Option<f64>,
    pub source: FixSource,
    pub matcher: Option<String>,
    pub frame_index: Option<i64>,
    /// MOHAJER: the packet's frame counter (a fix's is the matched frame's).
    pub fc: Option<i64>,
    pub inliers: Option<i64>,
    /// The autopilot position of the fix's frame (Poori log).
    pub input: Option<(f64, f64)>,
    pub heading_deg: Option<f64>,
    pub rx: Option<RxSample>,
    pub counters: Option<LinkCounters>,
}

impl SentRec {
    /// A `basir_tx_sent.tsv` row (MOHAJER).
    pub fn from_mohajer(r: &Row) -> Option<SentRec> {
        let wall = r.f64("wall_unix_sec")?;
        let ll = |a: &str, b: &str| valid_ll(r.f64(a)? / 1e7, r.f64(b)? / 1e7);
        let new_fix = r.flag("valid_LL").unwrap_or(false);
        Some(SentRec {
            wall,
            protocol: Protocol::Mohajer,
            ok: r.flag("send_ok").unwrap_or(true),
            fix: ll("lat_x1e7", "lon_x1e7").filter(|_| new_fix),
            raw: ll("raw_lat_x1e7", "raw_lon_x1e7").filter(|_| new_fix),
            quality: None,
            sigma_m: None,
            accuracy_m: None,
            source: FixSource::Unknown,
            matcher: None,
            frame_index: None,
            fc: r.i64("mohajer_frame_counter"),
            inliers: None,
            input: None,
            heading_deg: r.f64("heading_deg").filter(|_| r.flag("valid_heading").unwrap_or(false) && new_fix),
            rx: None,
            counters: None,
        })
    }

    /// A `basir_poori_tx.tsv` row (Poori).
    pub fn from_poori(r: &Row) -> Option<SentRec> {
        let wall = r.f64("wall_unix_sec")?;
        let status = r.i64("status").unwrap_or(0);
        let has_fix = status & 0x04 != 0;
        let quality = r.i64("quality");
        let fix = r.latlon("lat_deg", "lon_deg").filter(|_| has_fix);
        let sigma = r.f64("sigma_m").or_else(|| quality.map(|q| (100 - q.clamp(0, 100)) as f64)).filter(|_| fix.is_some());
        let rx = r.f64("rx_time_sec").map(|t| RxSample {
            t: Some(t),
            pos: r.latlon("rx_lat_deg", "rx_lon_deg"),
            h_gl: r.f64("rx_h_gl_m"),
            roll: r.f64("rx_roll_deg"),
            pitch: r.f64("rx_pitch_deg"),
            yaw: r.f64("rx_yaw_deg"),
            vn: r.f64("rx_vn_ms"),
            ve: r.f64("rx_ve_ms"),
            age_ms: r.f64("rx_age_ms"),
        });
        let u = |k: &str| r.i64(k).filter(|v| *v >= 0).map(|v| v as u64);
        let counters = u("tx_packets").map(|tx| LinkCounters {
            tx_packets: tx,
            tx_with_fix: u("tx_with_fix").unwrap_or(0),
            tx_errors: u("tx_errors").unwrap_or(0),
            rx_packets: u("rx_packets").unwrap_or(0),
            rx_crc_errors: u("rx_crc_errors").unwrap_or(0),
            rx_resync_bytes: u("rx_resync_bytes").unwrap_or(0),
        });
        Some(SentRec {
            wall,
            protocol: Protocol::Poori,
            ok: r.flag("write_ok").unwrap_or(true),
            fix,
            raw: None,
            quality: quality.filter(|_| fix.is_some()),
            sigma_m: sigma,
            accuracy_m: r.f64("accuracy_m").filter(|_| fix.is_some()),
            source: if fix.is_some() { r.str("source").map(FixSource::from_log).unwrap_or_default() } else { FixSource::Unknown },
            matcher: r.str("matcher").filter(|s| *s != "-").map(String::from).filter(|_| fix.is_some()),
            frame_index: r.i64("frame_index").filter(|_| fix.is_some()),
            fc: None,
            inliers: r.i64("inliers").filter(|v| *v >= 0 && fix.is_some()),
            input: r.latlon("in_lat_deg", "in_lon_deg").filter(|_| fix.is_some()),
            heading_deg: r.f64("yaw_out_deg").filter(|_| fix.is_some()),
            rx,
            counters,
        })
    }
}

/// A parsed row of any run file.
#[derive(Debug, Clone, PartialEq)]
pub enum Record {
    Frame(FrameRec),
    Classical(ClassicalRec),
    Sent(SentRec),
}

/// Read one line of a run file of kind `kind` through its header.
pub fn parse_line(kind: FileKind, header: &Header, line: &str) -> Option<Record> {
    if line.trim().is_empty() {
        return None;
    }
    let r = Row::new(header, line);
    match kind {
        FileKind::Main => FrameRec::from_row(&r).map(Record::Frame),
        FileKind::Classical => ClassicalRec::from_row(&r).map(Record::Classical),
        FileKind::TxSent => SentRec::from_mohajer(&r).map(Record::Sent),
        FileKind::PooriTx => SentRec::from_poori(&r).map(Record::Sent),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUN: &str = "../../fixtures/ground/poori_desktop";

    fn lines(name: &str) -> Vec<String> {
        use std::io::Read;
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(RUN).join(format!("{name}.gz"));
        let bytes = std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
        let mut s = String::new();
        flate2::read::GzDecoder::new(&bytes[..]).read_to_string(&mut s).unwrap();
        s.lines().map(String::from).collect()
    }

    fn read(kind: FileKind, name: &str) -> Vec<Record> {
        let l = lines(name);
        let h = Header::parse(&l[0]);
        assert_eq!(FileKind::of_header(&h), Some(kind), "{name} is recognised by its header");
        l[1..].iter().filter_map(|x| parse_line(kind, &h, x)).collect()
    }

    #[test]
    fn a_recorded_poori_run_reads_whole() {
        let frames: Vec<FrameRec> = read(FileKind::Main, "cls.tsv").into_iter().filter_map(|r| if let Record::Frame(f) = r { Some(f) } else { None }).collect();
        assert!(frames.len() > 500, "{}", frames.len());
        assert!(frames.windows(2).all(|w| w[0].index < w[1].index), "frames in order");
        let m = frames.iter().filter(|f| f.status == MatchStatus::Match).count();
        assert!(m > 0);
        for f in frames.iter().filter(|f| f.status == MatchStatus::Match) {
            assert!(f.est.is_some() && f.raw.is_some() && f.err_m.is_some(), "{}", f.index);
        }
        assert!(frames.iter().filter(|f| f.status != MatchStatus::Match).all(|f| f.fix().is_none()));
        assert!(frames.iter().all(|f| f.agl.is_some() && f.roll.is_some() && f.yaw.is_some()));

        let cls: Vec<ClassicalRec> = read(FileKind::Classical, "cls_classical.tsv").into_iter().filter_map(|r| if let Record::Classical(c) = r { Some(c) } else { None }).collect();
        assert!(cls.iter().any(|c| c.source == Some(ClsSource::Filter) && c.filt.is_some()));
        assert!(cls.iter().any(|c| c.source == Some(ClsSource::Single) && c.single.is_some()));
        assert!(cls.iter().all(|c| c.source.is_none() || c.fix_pos().is_some()), "a classical fix always has its position");

        let sent: Vec<SentRec> = read(FileKind::PooriTx, "basir_poori_tx.tsv").into_iter().filter_map(|r| if let Record::Sent(s) = r { Some(s) } else { None }).collect();
        let fixes: Vec<&SentRec> = sent.iter().filter(|s| s.fix.is_some()).collect();
        assert!(!fixes.is_empty());
        for s in &fixes {
            assert!(s.sigma_m.is_some() && s.quality.is_some() && s.frame_index.is_some() && s.input.is_some(), "{s:?}");
            assert_ne!(s.source, FixSource::Unknown);
            // Pos Accuracy on the wire is the distance from the frame's input position, at 0.1 m
            let d = super::super::geom::distance_m(s.input.unwrap(), s.fix.unwrap());
            assert!((d - s.accuracy_m.unwrap()).abs() < 0.6, "{d} vs {:?}", s.accuracy_m);
        }
        assert!(sent.iter().filter(|s| s.fix.is_none()).all(|s| s.sigma_m.is_none() && s.source == FixSource::Unknown));
        let c = sent.last().unwrap().counters.unwrap();
        assert!(c.tx_packets as usize >= sent.len() && c.rx_packets > c.tx_packets, "{c:?}");
        assert!(sent.iter().any(|s| s.rx.as_ref().and_then(|r| r.pos).is_some()));
    }

    #[test]
    fn a_mohajer_tx_mirror_row() {
        let h = Header::parse("wall_unix_sec\tsend_ok\tmohajer_frame_counter\tvalid_LL\tlat_x1e7\tlon_x1e7\tH_DEM_m\tvalid_heading\theading_deg\tvalid_speed\tspeed_src\tspeed_vx\tspeed_vy\troll_deg\tpitch_deg\tyaw_deg\tdelay_ns\traw_lat_x1e7\traw_lon_x1e7");
        assert_eq!(FileKind::of_header(&h), Some(FileKind::TxSent));
        let fix = parse_line(FileKind::TxSent, &h, "1788799283.502771\t1\t312648\t1\t339888045\t515756315\t924.000\t1\t4.274\t1\tcam\t44.452\t5.559\t1.312\t0.372\t3.090\t4294967295\t339888840\t515753520");
        let Some(Record::Sent(s)) = fix else { panic!() };
        assert_eq!(s.fix, Some((33.9888045, 51.5756315)));
        assert_eq!(s.raw, Some((33.988884, 51.575352)));
        assert_eq!(s.fc, Some(312648));
        assert_eq!(s.heading_deg, Some(4.274));
        // a held tick carries the last fix with valid_LL = 0: no fresh fix
        let held = parse_line(FileKind::TxSent, &h, "1788799283.602771\t1\t312650\t0\t339888045\t515756315\t924.000\t0\t4.274\t0\tcam_held\t44.452\t5.559\t1.312\t0.372\t3.090\t4294967295\t339888840\t515753520");
        let Some(Record::Sent(s)) = held else { panic!() };
        assert_eq!((s.fix, s.heading_deg), (None, None));
    }

    #[test]
    fn an_old_classical_file_without_the_filter_columns() {
        let h = Header::parse("frame_index\ttimestamp_sec\tfus_lat_deg\tfus_lon_deg\tfus_roll_deg\tfus_pitch_deg\tfus_yaw_deg\taltitude_agl_m\tmatcher_inliers\tran\treason\tevaluated\tfix\taccepted\tconsistency\tcls_lat_deg\tcls_lon_deg\tcls_raw_lat_deg\tcls_raw_lon_deg\teast_m\tnorth_m\tbest\tsecond\tmargin\tgate\tedge_m\theading_corr_deg\tres_m\ttmpl_px\twin_px\tfft_px\tt_gray_ms\tt_cpu_ms\tt_gpu_ms\tt_locate_ms\tt_classical_ms\tt_tmpl_ms\tt_map_ms\tt_orient_ms\tt_ncc_ms\tt_peak_ms\tgpu_mb");
        assert_eq!(FileKind::of_header(&h), Some(FileKind::Classical));
        let skipped = "30915\t1782762549.020978\t33.98923111\t51.57582855\t1.3116\t0.3719\t3.0902\t1145.77\t128\t0\tmatcher_fix\t0\t0\t-1\t-\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t0.00\t0.00\t0.00\t0.00\t0.00\t0.00\t0.00\t0.00\t0.00\t0.00\t0.0";
        let Some(Record::Classical(c)) = parse_line(FileKind::Classical, &h, skipped) else { panic!() };
        assert_eq!((c.ran, c.reason.as_deref(), c.source), (false, Some("matcher_fix"), None));
        let fixed = "30920\t1782762550.0\t33.98\t51.57\t1.3\t0.3\t3.0\t1145.7\t3\t1\t-\t1\t1\t1\tmedian\t33.981\t51.571\t33.982\t51.572\t10\t20\t0.5\t0.3\t0.2\t0.1\t200\t1.0\t5\t300\t400\t512\t1\t1\t1\t1\t1\t1\t1\t1\t1\t1\t100";
        let Some(Record::Classical(c)) = parse_line(FileKind::Classical, &h, fixed) else { panic!() };
        assert_eq!(c.source, Some(ClsSource::Single));
        assert_eq!(c.fix_pos(), Some((33.981, 51.571)));
        assert!((c.margin_over_gate().unwrap() - 2.0).abs() < 1e-9);
    }
}
