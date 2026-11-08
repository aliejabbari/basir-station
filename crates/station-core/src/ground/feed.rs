//! The board side of the live view: `probe/basir_feed.py`, started over SSH next to a running
//! BASIR. It finds the run folder through the BASIR process's open files, follows the new folder when
//! BASIR restarts, and tails the run's TSV files from their end, passing complete lines on as JSON
//! lines. It parses nothing; the headers and rows are read here (`tsv`, `records`).
//!
//! Messages, one JSON object per line on the agent's stdout:
//!
//! | `t`     | fields | meaning |
//! |---------|--------|---------|
//! | `hello` | `v`, `now` | the agent started (board clock `now`) |
//! | `run`   | `dir`, `pid`, `alive`, `files` {kind: path}, `cfg` (text of config_used.cfg) | the run folder, again whenever its files change |
//! | `hdr`   | `f`, `line` | the header line of file kind `f` |
//! | `rows`  | `f`, `lines`, `bf`, `mtime` | complete new lines; `bf`: old lines read at attach, `mtime` the file's |
//! | `reset` | `f` | the file was truncated or replaced: its header comes again |
//! | `hb`    | `now`, `alive` | every second |
//! | `gone`  | | the BASIR process exited |
//! | `log`   | `lines` | error, warning, camera and link lines of BASIR's log |
//! | `err`   | `msg` | something the agent could not read |

use std::collections::{BTreeMap, HashMap};

use serde::Deserialize;

use super::records::{parse_line, FileKind};
use super::run::{Protocol, RunConfig};
use super::state::GroundState;
use super::tsv::Header;
use super::TxLog;

pub const FEED_SCRIPT: &str = include_str!("../../../../probe/basir_feed.py");

/// The remote command: low CPU and I/O priority (the probe's), the script on stdin.
pub fn command(interval_s: f64, backfill_rows: usize) -> String {
    let py = format!("python3 -I -B -u - --interval {interval_s:.2} --backfill {backfill_rows}");
    format!("cd / 2>/dev/null; if command -v ionice >/dev/null 2>&1; then exec nice -n 10 ionice -c 3 {py}; else exec nice -n 10 {py}; fi")
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum FeedMsg {
    Hello {
        #[serde(default)]
        v: Option<u32>,
        #[serde(default)]
        now: Option<f64>,
    },
    Run {
        dir: String,
        #[serde(default)]
        pid: Option<i64>,
        #[serde(default)]
        alive: Option<bool>,
        #[serde(default)]
        files: BTreeMap<String, String>,
        #[serde(default)]
        cfg: Option<String>,
    },
    Hdr {
        f: String,
        line: String,
    },
    Rows {
        f: String,
        lines: Vec<String>,
        #[serde(default)]
        bf: bool,
        #[serde(default)]
        mtime: Option<f64>,
    },
    Reset {
        f: String,
    },
    Hb {
        now: f64,
        #[serde(default)]
        alive: Option<bool>,
    },
    Gone {},
    Log {
        lines: Vec<String>,
    },
    Err {
        msg: String,
    },
    #[serde(other)]
    Other,
}

/// What a TX log the run has: Poori's own, MOHAJER's mirror, or none for this protocol.
pub fn tx_log_of(protocol: Protocol, files: &BTreeMap<String, String>) -> TxLog {
    match protocol {
        Protocol::Poori if files.contains_key("poori_tx") => TxLog::Poori,
        Protocol::Mohajer if files.contains_key("tx_sent") => TxLog::Mohajer,
        _ => TxLog::None,
    }
}

/// Applies the agent's messages to a `GroundState`, keeping each file's header.
#[derive(Default)]
pub struct Feed {
    headers: HashMap<FileKind, Header>,
    /// Lines that could not be read (no header yet, a header of another kind, a broken row).
    pub skipped: u64,
    pub lines: u64,
    board_offset: Option<f64>,
}

impl Feed {
    pub fn apply(&mut self, g: &mut GroundState, msg: FeedMsg, now: f64) {
        match msg {
            FeedMsg::Hello { now: Some(b), .. } | FeedMsg::Hb { now: b, alive: None } => {
                g.heartbeat(b, now);
                self.board_offset = Some(now - b);
            }
            FeedMsg::Hb { now: b, alive: Some(a) } => {
                g.heartbeat(b, now);
                self.board_offset = Some(now - b);
                g.set_alive(a);
            }
            FeedMsg::Hello { .. } => {}
            FeedMsg::Run { dir, pid, alive, files, cfg } => {
                let rc = cfg.as_deref().map(RunConfig::parse).unwrap_or_default();
                let tx = tx_log_of(rc.protocol, &files);
                // a run is its process: without a run archive two runs write the same folder
                let id = format!("{dir}#{}", pid.unwrap_or(0));
                if g.run_id() != Some(id.as_str()) {
                    self.headers.clear();
                }
                g.set_run(&id, &dir, rc, tx, alive);
            }
            FeedMsg::Hdr { f, line } => {
                let Some(kind) = FileKind::from_tag(&f) else { return };
                let h = Header::parse(&line);
                // a header that is not what the file name says is not trusted with its rows
                if FileKind::of_header(&h) == Some(kind) {
                    self.headers.insert(kind, h);
                } else {
                    self.headers.remove(&kind);
                }
            }
            FeedMsg::Rows { f, lines, bf, mtime } => {
                let Some(kind) = FileKind::from_tag(&f) else { return };
                let Some(h) = self.headers.get(&kind) else {
                    self.skipped += lines.len() as u64;
                    return;
                };
                // history rows are as old as the file was when the agent attached
                let arrival = match (bf, mtime, self.board_offset) {
                    (true, Some(m), Some(o)) => (m + o).min(now),
                    _ => now,
                };
                for l in &lines {
                    self.lines += 1;
                    match parse_line(kind, h, l) {
                        Some(rec) => g.push(rec, arrival, bf),
                        None => self.skipped += 1,
                    }
                }
            }
            FeedMsg::Reset { f } => {
                if let Some(kind) = FileKind::from_tag(&f) {
                    self.headers.remove(&kind);
                }
            }
            FeedMsg::Gone {} => g.set_alive(false),
            FeedMsg::Log { lines } => {
                for l in lines {
                    g.log_line(&l, now);
                }
            }
            FeedMsg::Err { msg } => {
                g.feed_warning(&msg, now);
                g.log_line(&format!("[feed/WRN] {msg}"), now);
            }
            FeedMsg::Other => {}
        }
    }
}

/// One line of the agent's stdout, or None when it is not a message (a partial or foreign line).
pub fn parse_msg(line: &str) -> Option<FeedMsg> {
    let l = line.trim();
    if !l.starts_with('{') {
        return None;
    }
    serde_json::from_str(l).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground::state::Mode;
    use crate::ground::BasirState;

    #[test]
    fn messages_parse() {
        assert_eq!(parse_msg(r#"{"t":"hb","now":12.5,"alive":true}"#), Some(FeedMsg::Hb { now: 12.5, alive: Some(true) }));
        assert_eq!(parse_msg(r#"{"t":"rows","f":"main","lines":["a","b"]}"#), Some(FeedMsg::Rows { f: "main".into(), lines: vec!["a".into(), "b".into()], bf: false, mtime: None }));
        assert_eq!(parse_msg(r#"{"t":"future_kind","x":1}"#), Some(FeedMsg::Other));
        assert_eq!(parse_msg("garbage"), None);
        assert_eq!(parse_msg(r#"{"t":"rows","f":"main","lin"#), None);
        assert!(FEED_SCRIPT.starts_with("#!/usr/bin/env python3"));
        assert!(command(0.1, 400).contains("python3 -I -B -u - --interval 0.10 --backfill 400"));
    }

    #[test]
    fn rows_need_their_header_and_follow_a_new_run() {
        let mut g = GroundState::new(Mode::Live);
        let mut f = Feed::default();
        g.set_feed(true, None);
        let files: BTreeMap<String, String> = [("main".to_string(), "/r/run_1/cls.tsv".to_string()), ("poori_tx".to_string(), "/r/run_1/basir_poori_tx.tsv".to_string())].into_iter().collect();
        f.apply(&mut g, FeedMsg::Hello { v: Some(1), now: Some(500.0) }, 1000.0);
        f.apply(&mut g, FeedMsg::Run { dir: "/r/run_1".into(), pid: Some(4), alive: Some(true), files: files.clone(), cfg: Some("[poori]\nenabled = true\n".into()) }, 1000.0);
        // a row before its header is not guessed at
        f.apply(&mut g, FeedMsg::Rows { f: "main".into(), lines: vec!["1\t2".into()], bf: false, mtime: None }, 1000.1);
        assert_eq!(f.skipped, 1);
        let hdr = "frame_index\tmohajer_frame_counter\tcamera_unix_sec\tfus_lat_deg\tfus_lon_deg\tbasir_status";
        f.apply(&mut g, FeedMsg::Hdr { f: "main".into(), line: hdr.into() }, 1000.1);
        f.apply(&mut g, FeedMsg::Rows { f: "main".into(), lines: vec!["7\t70\t10.0\t33.9\t51.5\tNO_MATCH".into()], bf: true, mtime: Some(495.0) }, 1000.2);
        let v = g.view(1000.3, None);
        let fr = v.frame.unwrap();
        assert_eq!(fr.index, 7);
        assert!((fr.age_s - 5.3).abs() < 0.01, "history rows are as old as their file: {}", fr.age_s);
        assert_eq!(v.run.as_ref().unwrap().tx_log, TxLog::Poori);
        // a header of another kind under this name: its rows are refused
        f.apply(&mut g, FeedMsg::Hdr { f: "classical".into(), line: hdr.into() }, 1000.4);
        f.apply(&mut g, FeedMsg::Rows { f: "classical".into(), lines: vec!["8\t80\t10.1\t33.9\t51.5\tMATCH".into()], bf: false, mtime: None }, 1000.4);
        assert_eq!(f.skipped, 2);
        // BASIR restarted in the same folder (no run archive): a new run all the same
        f.apply(&mut g, FeedMsg::Run { dir: "/r/run_1".into(), pid: Some(5), alive: Some(true), files: files.clone(), cfg: None }, 1000.9);
        assert!(g.view(1000.95, None).reset);
        // BASIR restarted: a new folder, the old headers are dropped
        f.apply(&mut g, FeedMsg::Run { dir: "/r/run_2".into(), pid: Some(9), alive: Some(true), files, cfg: None }, 1001.0);
        f.apply(&mut g, FeedMsg::Rows { f: "main".into(), lines: vec!["1\t10\t1.0\t33.9\t51.5\tNO_MATCH".into()], bf: false, mtime: None }, 1001.0);
        let v = g.view(1001.1, None);
        assert!(v.reset && v.frame.is_none());
        assert_eq!(f.skipped, 3);
        f.apply(&mut g, FeedMsg::Gone {}, 1002.0);
        assert_eq!(g.view(1002.1, None).state, BasirState::Stopped);
    }
}
