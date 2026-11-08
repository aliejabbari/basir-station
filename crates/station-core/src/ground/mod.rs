//! The ground station's picture of a BASIR run: where BASIR thinks the aircraft is (its input), where
//! the camera looks, what the matcher found, what the classical stage found, the fix that was sent
//! to the autopilot, and what BASIR is doing — condensed into one `GroundView` ten times a second.
//!
//! Live, the picture comes from the run folder of the running BASIR, tailed on the board by
//! `probe/basir_feed.py` (`feed`), and from BASIR's JSONL stream through the Masih bridge
//! (`crate::live`). A finished run is replayed from its folder (`replay`) through the same
//! `GroundState`, so a replay looks exactly like the live view did.
//!
//! * `tsv` reads BASIR's TSV files by their headers; `records` makes typed rows of them;
//! * `run` is the run's config (protocol, source, lens, mount, matchers);
//! * `geom` is BASIR's camera geometry, ported line for line (the footprint on the ground);
//! * `state` turns records into the view: playout, fix association, rates, staleness, trails.

pub mod feed;
pub mod geom;
pub mod quality;
pub mod records;
pub mod replay;
pub mod run;
pub mod state;
pub mod tsv;

use serde::Serialize;

pub use records::{ClsSource, FixSource, MatchStatus};
pub use run::{Protocol, RunConfig, Source};
pub use state::GroundState;

pub type LatLon = [f64; 2];

pub(crate) fn ll(p: (f64, f64)) -> LatLon {
    [p.0, p.1]
}

/// What BASIR is doing, in one word for the operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BasirState {
    /// Nothing reaches the station from the board (no feed, no bridge).
    #[default]
    NoFeed,
    /// No BASIR process runs on the board.
    Stopped,
    /// BASIR runs; nothing processed yet.
    Starting,
    /// No packets from the autopilot: BASIR has no input state to work with.
    WaitingAutopilot,
    /// The camera does not deliver frames (live-camera mode).
    NoCamera,
    /// Packets arrive, frames do not get processed.
    NoFrames,
    /// Fixes are being made.
    Tracking,
    /// Masih is searching the map for the aircraft (position TX held).
    Searching,
    /// Masih found a candidate and is confirming it (position TX held).
    Confirming,
    /// Masih lost the match and waits before searching.
    Lost,
    /// Frames are processed, no fix comes out of them.
    NoFix,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TxLog {
    /// No log of what was sent (a Poori build before the TX log, or no TX at all).
    #[default]
    None,
    Mohajer,
    Poori,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct RunView {
    /// The run folder (live) or the source of a replay.
    pub dir: String,
    pub name: String,
    pub protocol: Protocol,
    pub source: Source,
    /// The first enabled matcher's type (`loma_trt`), the one whose fixes go first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matcher: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub tx_log: TxLog,
    pub classical: bool,
    pub masih: bool,
    pub ui_serial: bool,
    /// The BASIR process is running (live only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alive: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tiles_root: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FrameView {
    pub index: i64,
    /// The frame's own time (camera_unix_sec).
    pub t: f64,
    /// Seconds since the frame became available (live), or behind the replay clock.
    pub age_s: f64,
    /// Older than the frames' pace explains: the values are shown grey.
    pub stale: bool,
    /// Time from the previous frame on screen, for an animation that keeps pace.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_s: Option<f64>,
    /// BASIR's input position (the autopilot's).
    pub pos: LatLon,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agl_m: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alt_m: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roll: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pitch: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub yaw: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heading_used: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heading_est: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed_mps: Option<f64>,
    /// Ground track (deg) from the input velocity.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub course_deg: Option<f64>,
    /// The camera's ground footprint (BASIR's corner rays), corners in drawing order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub footprint: Option<[LatLon; 4]>,
    /// The optical axis on the ground: where the raw match lands when the input is right.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub axis: Option<LatLon>,
    pub status: MatchStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matcher: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inliers: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matches: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reproj_px: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Matched position before the attitude correction.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw: Option<LatLon>,
    /// Matched position after the attitude correction.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub est: Option<LatLon>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub err_m: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub t_match_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub t_frame_ms: Option<f64>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SentView {
    pub pos: LatLon,
    /// Seconds since it was sent.
    pub age_s: f64,
    pub source: FixSource,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matcher: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inliers: Option<i64>,
    /// The classical single-frame margin over its gate.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub margin: Option<f64>,
    /// The classical filter's posterior mass.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mass: Option<f64>,
    /// Expected 68 % error (m), when the packet says (Poori's Quality).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sigma_m: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quality: Option<i64>,
    /// The input position of the fix's own frame.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<LatLon>,
    /// Distance from that input to the fix (Poori: the Pos Accuracy it sent).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub err_m: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame_index: Option<i64>,
    /// It belongs to the frame on screen.
    pub current: bool,
    /// Read from a TX log (what went out), not reconstructed.
    pub confirmed: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ClassicalView {
    pub index: i64,
    pub pos: LatLon,
    pub kind: ClsSource,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub margin: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mass: Option<f64>,
    /// Seconds between its frame and the frame on screen.
    pub behind_s: f64,
}

#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct MasihView {
    pub state: String,
    pub age_s: f64,
    /// The search's home: input + tracked offset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub home: Option<LatLon>,
    /// Half side of the square the spiral covers this lap (m).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reach_m: Option<f64>,
    /// Where this frame's crop is cut.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cell: Option<LatLon>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roi_m: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lap: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since_match_s: Option<f64>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct LinkView {
    pub protocol: Protocol,
    /// Autopilot packets per second into BASIR.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rx_hz: Option<f64>,
    /// `bridge` (BASIR's packet counter), `tx_log` (Poori's counters) or `frames` (frame counters).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rx_from: Option<&'static str>,
    /// Packets per second to the autopilot.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tx_hz: Option<f64>,
    /// Packets per second that carry a fresh fix.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix_hz: Option<f64>,
    /// Autopilot frames refused for their CRC (Poori), since BASIR started.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crc_errors: Option<u64>,
    /// Of those, in the last 10 s.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crc_recent: Option<u64>,
    /// Packets without a valid position, since BASIR started.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invalid: Option<u64>,
    /// Seconds since the autopilot's newest packet reached BASIR.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rx_age_s: Option<f64>,
    /// Seconds since the newest packet went out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tx_age_s: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tx_errors: Option<u64>,
}

/// One point for a trail: `k` 0 input, 1 matched (corrected), 2 sent fix, 3 classical fix.
#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
pub struct TrailPt(pub u8, pub f64, pub f64, pub f64);

#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct ReplayView {
    pub t: f64,
    pub t0: f64,
    pub t1: f64,
    pub playing: bool,
    pub speed: f64,
    pub frames: usize,
    /// The first matcher / classical / sent fix times, for the timeline's marks (coarse, 1 per bucket).
    pub marks: Vec<(f64, u8)>,
}

/// The autopilot's newest position while BASIR processes no frames (Poori TX log).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct LiveInput {
    pub pos: LatLon,
    pub age_s: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub yaw: Option<f64>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct FeedView {
    /// The board's run-folder feed is connected.
    pub connected: bool,
    /// BASIR's JSONL stream (the bridge) is coming in.
    pub bridge: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// What the board's feed cannot follow, while it is the newest news.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// Seconds since anything arrived from the run folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_age_s: Option<f64>,
    /// Display delay the playout holds frames back by, to show them at their own pace (s).
    pub delay_s: f64,
    /// The newest error lines of BASIR's log.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub log: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct GroundView {
    pub seq: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<RunView>,
    pub state: BasirState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame: Option<FrameView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent: Option<SentView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub classical: Option<ClassicalView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub masih: Option<MasihView>,
    pub link: LinkView,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub trail: Vec<TrailPt>,
    /// The trails start again: a new run, a seek.
    pub reset: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replay: Option<ReplayView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_input: Option<LiveInput>,
    pub feed: FeedView,
}
