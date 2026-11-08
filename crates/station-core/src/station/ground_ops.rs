//! The ground-control view: a board's live run, and finished runs played again.
//!
//! Live, two streams run side by side through the board's SSH connection, and either may be down
//! without taking the other with it: BASIR's JSONL stream through the Masih bridge (`live`), and the
//! run-folder feed (`probe/basir_feed.py`, `ground::feed`). One task merges them into a `LiveView`
//! ten times a second. A demo board plays a bundled recorded run instead.
//!
//! A replay reads a run folder (on this computer, or on the board over SFTP), and plays it through
//! the same `GroundState`; its views go out as `live` events keyed `replay:<id>`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::sync::{mpsc, watch};

use super::{backoff, Board, Link, Station};
use crate::error::{Error, Result};
use crate::ground::feed::{self, Feed};
use crate::ground::replay::{self, Replay, ReplayCmd, ReplayInfo, RunData, RunFile};
use crate::ground::state::{GroundState, Mode};
use crate::ground::tsv::LineBuffer;
use crate::live::{self, Aggregator, LiveView};
use crate::probe;

/// Views per second to the UI.
const TICK: Duration = Duration::from_millis(100);

struct Shared {
    agg: Aggregator,
    ground: GroundState,
    feed: Feed,
    bridge_up: bool,
    bridge_error: Option<crate::error::ErrorInfo>,
}

pub(crate) struct ReplaySlot {
    ctl: mpsc::UnboundedSender<ReplayCmd>,
    stop: watch::Sender<bool>,
}

/// Where a replay's run folder is.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReplaySource {
    /// A folder on this computer.
    Local { path: String },
    /// A run folder on a connected board.
    Board { board_key: String, dir: String },
}

fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Station {
    pub(super) async fn live_task(self: Arc<Self>, board: Arc<Board>, stop: watch::Receiver<bool>) {
        if matches!(&*board.link.lock().await, Link::Demo(_)) {
            return self.demo_live(board, stop).await;
        }
        let shared = Arc::new(std::sync::Mutex::new(Shared { agg: Aggregator::default(), ground: GroundState::new(Mode::Live), feed: Feed::default(), bridge_up: false, bridge_error: None }));
        let bridge = tokio::spawn(self.clone().bridge_loop(board.clone(), shared.clone(), stop.clone()));
        let feeder = tokio::spawn(self.clone().feed_loop(board.clone(), shared.clone(), stop.clone()));
        let mut stop_rx = stop.clone();
        let mut iv = tokio::time::interval(TICK);
        iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = iv.tick() => {}
                _ = stop_rx.changed() => break,
            }
            if *stop_rx.borrow() {
                break;
            }
            let now = probe::now_unix();
            let v = {
                let mut s = lock(&shared);
                let up = s.bridge_up;
                let mut lv = s.agg.view(now, up);
                lv.error = if s.bridge_up { None } else { s.bridge_error.clone() };
                let gv = s.ground.view(now, Some(&lv));
                *lock(&board.ground_tiles) = gv.run.as_ref().and_then(|r| r.tiles_root.clone()).filter(|r| r.starts_with('/'));
                lv.ground = Some(gv);
                lv
            };
            self.events.live(&board.key, &v);
        }
        // both loops watch the same stop; give them a moment to close their channels cleanly
        let _ = tokio::time::timeout(Duration::from_secs(3), async {
            let _ = bridge.await;
            let _ = feeder.await;
        })
        .await;
    }

    /// BASIR's JSONL stream through the Masih bridge (status, Masih telemetry).
    async fn bridge_loop(self: Arc<Self>, board: Arc<Board>, shared: Arc<std::sync::Mutex<Shared>>, mut stop: watch::Receiver<bool>) {
        let mut failures = 0u32;
        loop {
            if *stop.borrow() {
                return;
            }
            let session = match &*board.link.lock().await {
                Link::Ssh { session, .. } => session.clone(),
                Link::Demo(_) => return,
            };
            let err = match session.tunnel("127.0.0.1", live::BRIDGE_PORT).await {
                Err(e) => e,
                Ok(stream) => {
                    let sh = shared.clone();
                    let reader = live::read_events(stream, move |m| {
                        let mut s = lock(&sh);
                        s.bridge_up = true;
                        s.agg.push(probe::now_unix(), m);
                        true
                    });
                    tokio::pin!(reader);
                    let ended = tokio::select! {
                        r = &mut reader => r,
                        _ = stop.changed() => return,
                    };
                    failures = 0;
                    match ended {
                        Ok(()) => Error::Other("the Masih bridge closed the stream".into()),
                        Err(e) => e,
                    }
                }
            };
            failures += 1;
            {
                let mut s = lock(&shared);
                s.bridge_up = false;
                s.bridge_error = Some(err.info());
            }
            tokio::select! {
                _ = tokio::time::sleep(backoff(failures)) => {}
                _ = stop.changed() => return,
            }
        }
    }

    /// The run-folder feed: `basir_feed.py` on the board, its lines into the ground state.
    async fn feed_loop(self: Arc<Self>, board: Arc<Board>, shared: Arc<std::sync::Mutex<Shared>>, mut stop: watch::Receiver<bool>) {
        let mut failures = 0u32;
        loop {
            if *stop.borrow() {
                return;
            }
            let session = match &*board.link.lock().await {
                Link::Ssh { session, .. } => session.clone(),
                Link::Demo(_) => return,
            };
            let error = match session.spawn(&feed::command(0.1, 400)).await {
                Err(e) => e.to_string(),
                Ok(mut proc) => {
                    let started = async {
                        let mut w = proc.stdin();
                        w.write_all(feed::FEED_SCRIPT.as_bytes()).await?;
                        w.flush().await?;
                        drop(w);
                        Ok::<_, std::io::Error>(())
                    }
                    .await;
                    let _ = proc.close_stdin().await;
                    if let Err(e) = started {
                        e.to_string()
                    } else {
                        let mut lines = LineBuffer::default();
                        let mut got_any = false;
                        loop {
                            tokio::select! {
                                chunk = proc.next_stdout() => match chunk {
                                    Some(bytes) => {
                                        let now = probe::now_unix();
                                        let mut s = lock(&shared);
                                        let s = &mut *s;
                                        for l in lines.push(&bytes) {
                                            if let Some(m) = feed::parse_msg(&l) {
                                                if !got_any {
                                                    got_any = true;
                                                    failures = 0;
                                                    s.ground.set_feed(true, None);
                                                }
                                                s.feed.apply(&mut s.ground, m, now);
                                            }
                                        }
                                    }
                                    None => break,
                                },
                                _ = stop.changed() => {
                                    proc.kill().await;
                                    return;
                                }
                            }
                        }
                        let err = proc.stderr_text();
                        match proc.exit {
                            Some(127) => "python3 is not installed on the board".to_string(),
                            _ if !err.is_empty() => err.lines().last().unwrap_or_default().to_string(),
                            _ => "the board's feed ended".to_string(),
                        }
                    }
                }
            };
            failures += 1;
            tracing::warn!(board = %board.key, failures, "ground feed: {error}");
            lock(&shared).ground.set_feed(false, Some(error));
            tokio::select! {
                _ = tokio::time::sleep(backoff(failures)) => {}
                _ = stop.changed() => return,
            }
        }
    }

    /// A demo board: a bundled recorded run, played as if it were live, round and round.
    async fn demo_live(self: Arc<Self>, board: Arc<Board>, mut stop: watch::Receiver<bool>) {
        let data = Arc::new(if board.key == "demo-troubled" { replay::demo::mohajer_loma() } else { replay::demo::poori_board() });
        let mut r = Replay::new(data);
        let mut iv = tokio::time::interval(TICK);
        loop {
            tokio::select! {
                _ = iv.tick() => {}
                _ = stop.changed() => return,
            }
            if !r.playing() {
                r.control(ReplayCmd::Play);
            }
            let mut v = r.tick(probe::now_unix());
            v.replay = None;
            v.feed.connected = true;
            if let Some(run) = v.run.as_mut() {
                run.alive = Some(true);
            }
            let lv = LiveView { streaming: true, ground: Some(v), ..Default::default() };
            self.events.live(&board.key, &lv);
        }
    }

    // ─────────────────────────── replays ───────────────────────────

    /// Open a finished run for replay; its views arrive as `live` events keyed `replay:<id>`.
    pub async fn replay_open(self: &Arc<Self>, src: ReplaySource) -> Result<ReplayInfo> {
        let data = match &src {
            ReplaySource::Local { path } => {
                let p = std::path::PathBuf::from(path);
                tokio::task::spawn_blocking(move || RunData::load_dir(&p)).await.map_err(|e| Error::Other(e.to_string()))??
            }
            ReplaySource::Board { board_key, dir } => self.read_board_run(board_key, dir).await?,
        };
        let id = format!("{}", self.replay_seq.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1);
        let mut r = Replay::new(Arc::new(data));
        let info = r.info(&id);
        let (ctl, mut rx) = mpsc::unbounded_channel::<ReplayCmd>();
        let (stop_tx, mut stop) = watch::channel(false);
        self.replays.lock().await.insert(id.clone(), ReplaySlot { ctl, stop: stop_tx });
        let me = self.clone();
        let key = format!("replay:{id}");
        tracing::info!(replay = %id, run = %info.dir, frames = info.frames, "replay opened");
        tokio::spawn(async move {
            let mut iv = tokio::time::interval(TICK);
            let mut quiet = 0u32;
            loop {
                tokio::select! {
                    _ = iv.tick() => {}
                    _ = stop.changed() => break,
                }
                if *stop.borrow() {
                    break;
                }
                let mut touched = false;
                while let Ok(c) = rx.try_recv() {
                    r.control(c);
                    touched = true;
                }
                let v = r.tick(probe::now_unix());
                // a paused replay changes nothing: one view a second keeps the page sure it is there
                if !touched && !v.replay.as_ref().map(|x| x.playing).unwrap_or(false) && v.trail.is_empty() && !v.reset {
                    quiet += 1;
                    if quiet % 10 != 0 {
                        continue;
                    }
                } else {
                    quiet = 0;
                }
                let lv = LiveView { streaming: true, ground: Some(v), ..Default::default() };
                me.events.live(&key, &lv);
            }
        });
        Ok(info)
    }

    pub async fn replay_control(&self, id: &str, cmd: ReplayCmd) -> Result<()> {
        let g = self.replays.lock().await;
        let slot = g.get(id).ok_or_else(|| Error::NotFound(format!("replay {id}")))?;
        slot.ctl.send(cmd).map_err(|_| Error::Other("the replay ended".into()))
    }

    pub async fn replay_close(&self, id: &str) {
        if let Some(s) = self.replays.lock().await.remove(id) {
            let _ = s.stop.send(true);
            tracing::info!(replay = %id, "replay closed");
        }
    }

    /// A run folder on a board, read over SFTP: the TSVs and the config, never the images.
    async fn read_board_run(&self, key: &str, dir: &str) -> Result<RunData> {
        let b = self.board(key).await?;
        let session = match &*b.link.lock().await {
            Link::Ssh { session, .. } => session.clone(),
            Link::Demo(_) => {
                return Ok(if key == "demo-troubled" { replay::demo::mohajer_loma() } else { replay::demo::poori_board() });
            }
        };
        let sftp = session.sftp().await?;
        let names: Vec<String> = tokio::time::timeout(Duration::from_secs(20), sftp.read_dir(dir.to_string()))
            .await
            .map_err(|_| Error::Timeout { what: format!("list {dir}"), addr: session.target.addr() })?
            .map_err(|e| Error::Other(format!("{dir}: {e}")))?
            .map(|e| e.file_name())
            .collect();
        let mut files = Vec::new();
        for n in replay::wanted(&names) {
            let path = format!("{}/{n}", dir.trim_end_matches('/'));
            let bytes = tokio::time::timeout(Duration::from_secs(120), sftp.read(path.clone()))
                .await
                .map_err(|_| Error::Timeout { what: format!("read {path}"), addr: session.target.addr() })?
                .map_err(|e| Error::Other(format!("{path}: {e}")))?;
            files.push(RunFile { name: n, bytes });
        }
        let _ = sftp.close().await;
        let dir = dir.to_string();
        tokio::task::spawn_blocking(move || RunData::from_files(&dir, files)).await.map_err(|e| Error::Other(e.to_string()))?
    }

    pub(super) fn replays_new() -> tokio::sync::Mutex<HashMap<String, ReplaySlot>> {
        tokio::sync::Mutex::new(HashMap::new())
    }
}
