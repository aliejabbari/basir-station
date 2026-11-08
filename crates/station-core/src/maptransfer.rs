//! Moving map tiles: from this computer (or a disk on it) to a board, from one board to another, or
//! from a board to this computer.
//!
//! The list of files comes from the set difference of two indexes (`maps::missing_paths`), so a
//! copy carries exactly what the target is short of; re-running an interrupted copy is free because
//! whatever arrived is no longer missing. Tiles are ~15 kB and there are hundreds of thousands, the
//! worst case for per-file protocols, so the bytes travel as one tar stream per batch over a single
//! SSH channel (the old station measured this as several times faster than rsync or SFTP). Board to
//! board goes through this computer, so it works from Windows and needs no keys between boards.
//!
//! The target's metadata.json is never copied: it is derived afterwards from the tiles the target
//! really has, because a metadata.json describing someone else's map is how a board ends up
//! ignoring levels it carries.
//!
//! Tiles and DEM files go the safe way (`Mode::Tiles`, `Mode::Files`). The source checks every
//! tile before it leaves (a complete 256x256 JPEG or PNG, `tilecheck`) and computes its md5 as it
//! reads it; the md5 travels right after the file, as a `.basir-md5` member. The target
//! (`probe/basir_tiles_io.py` on a board, `LocalSink` here) checks the file again, writes it as
//! `.<name>.part`, compares the md5, and only then gives it its final name — on a board after the
//! file system has been synced, a group at a time. A copy killed, cancelled or cut at any point
//! leaves whole verified tiles or nothing, never a truncated file under a tile's name. Every file
//! comes back as one line (`ok`/`have`/`bad`/`mismatch`), so the station knows per file that what
//! arrived is byte for byte what left, in one pass and without reading anything twice.
//! `Mode::Raw` (BASIR software, whole folders with links and permissions) stays plain tar.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use serde::Serialize;
use tokio::io::AsyncWriteExt;
use tokio::sync::{mpsc, oneshot, watch};

use crate::error::{Error, Result};
use crate::maps;
use crate::ssh::{shell_quote, Session};
use crate::tilecheck::{self, TILE_MAX};

/// The board-side map script (the old station's map_index.py).
pub const MAPS_SCRIPT: &str = include_str!("../../../probe/basir_maps.py");
/// The board's end of a safe copy (receiver and sender).
pub const TILES_IO: &str = include_str!("../../../probe/basir_tiles_io.py");

const BATCH: usize = 2000;
/// Files per receiver run in the safe modes (one Python process on the target each).
const BATCH_SAFE: usize = 5000;
/// Files listed in `Progress::problems` (the counts are always complete).
const PROBLEMS_SHOWN: usize = 200;
const SIDECAR: &str = ".basir-md5";
const END: &str = ".basir-end";

#[derive(Clone)]
pub enum Side {
    Local(PathBuf),
    Board { session: Arc<Session>, root: String },
}

impl Side {
    fn describe(&self) -> String {
        match self {
            Side::Local(p) => p.display().to_string(),
            Side::Board { session, root } => format!("{}:{root}", session.target.host),
        }
    }
}

/// How files travel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// Plain tar both ends: folders, links and permissions (BASIR software).
    #[default]
    Raw,
    /// Map tiles: each checked at both ends, md5-verified, renamed into place only when whole.
    Tiles,
    /// Other files (DEM): md5-verified and renamed into place only when whole.
    Files,
}

pub struct Spec {
    pub id: String,
    pub src: Side,
    pub dst: Side,
    /// Paths relative to both roots (`18/x/y.png`).
    pub files: Vec<String>,
    /// Estimated payload, from the source index.
    pub est_bytes: u64,
    /// Re-derive the target's metadata.json at the end.
    pub fix_meta: bool,
    /// With `fix_meta`: name exactly these levels in metadata.json (minzoom/maxzoom = their range)
    /// instead of every level on disk, and do it even when nothing new arrived.
    pub meta_zooms: Option<Vec<u32>>,
    pub mode: Mode,
    /// Replace good files the target already has (otherwise they are kept and compared).
    pub overwrite: bool,
}

/// One file that did not arrive as it left.
#[derive(Debug, Clone, Serialize, Default, PartialEq)]
pub struct FileProblem {
    pub rel: String,
    /// source | target
    pub side: String,
    /// A reason code (`truncated`, `html`, `size:512x512`, `mismatch`, `lost`, ...).
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Progress {
    pub id: String,
    /// running | done | failed | cancelled
    pub state: String,
    pub files_total: u64,
    pub files_done: u64,
    pub bytes: u64,
    pub bytes_total: u64,
    pub rate_bps: f64,
    pub eta_s: Option<f64>,
    pub error: Option<String>,
    pub meta: Option<String>,
    pub source: String,
    pub target: String,
    /// copy | meta | verify
    pub phase: String,
    /// Safe modes: files that left the source, checked and with their md5.
    pub sent: u64,
    /// Files on the target now that are byte for byte the source's (md5), this copy's and those
    /// that were there already (`kept`).
    pub verified: u64,
    pub kept: u64,
    pub rejected_source: u64,
    pub rejected_target: u64,
    /// Arrived different from what left (refused by the target), or a different good file kept.
    pub mismatched: u64,
    /// Sent but never answered for (the stream was cut).
    pub lost: u64,
    /// Gone from the source between the comparison and the copy.
    pub vanished: u64,
    /// The first files with a problem, with the reason.
    pub problems: Vec<FileProblem>,
    /// The target checked after the copy (set by the map page's copy).
    pub verify: Option<maps::Verification>,
    /// Every file refused at the source (for the verification; not sent to the page).
    #[serde(skip)]
    pub refused_source: Vec<String>,
}

impl Progress {
    fn problem(&mut self, rel: &str, side: &str, reason: &str) {
        if self.problems.len() < PROBLEMS_SHOWN {
            self.problems.push(FileProblem { rel: rel.into(), side: side.into(), reason: reason.into() });
        }
    }
}

/// Run a copy to the end, reporting as it goes. Cancelling stops after the current chunk; whatever
/// arrived stays (it is valid tiles), and the next run sends only the rest.
pub async fn run(spec: Spec, mut cancel: watch::Receiver<bool>, report: &(dyn Fn(&Progress) + Send + Sync)) -> Progress {
    let total = spec.files.len() as u64;
    let mut p = Progress {
        id: spec.id.clone(),
        state: "running".into(),
        files_total: total,
        bytes_total: spec.est_bytes + total * 1024,
        source: spec.src.describe(),
        target: spec.dst.describe(),
        phase: "copy".into(),
        ..Default::default()
    };
    report(&p);
    let started = Instant::now();
    let mut last_report = Instant::now();
    let per = if spec.mode == Mode::Raw { BATCH } else { BATCH_SAFE };
    for batch in spec.files.chunks(per) {
        if *cancel.borrow() {
            p.state = "cancelled".into();
            break;
        }
        let mut bytes = p.bytes;
        let mut tick = |n: u64, p: &Progress| {
            bytes += n;
            if last_report.elapsed().as_millis() > 400 {
                last_report = Instant::now();
                let secs = started.elapsed().as_secs_f64().max(0.001);
                let mut q = p.clone();
                q.bytes = bytes;
                q.rate_bps = bytes as f64 / secs;
                q.eta_s = (q.rate_bps > 0.0).then(|| q.bytes_total.saturating_sub(bytes) as f64 / q.rate_bps);
                report(&q);
            }
        };
        let r = if spec.mode == Mode::Raw {
            let snapshot = p.clone();
            copy_batch(&spec.src, &spec.dst, batch, &mut cancel, &mut |n| tick(n, &snapshot)).await
        } else {
            copy_batch_safe(&spec, batch, &mut cancel, &mut p, &mut tick).await
        };
        p.bytes = bytes;
        match r {
            Ok(true) => p.files_done += batch.len() as u64,
            Ok(false) => {
                p.state = "cancelled".into();
                break;
            }
            Err(e) => {
                p.state = "failed".into();
                p.error = Some(e.to_string());
                break;
            }
        }
    }
    if p.state == "running" {
        p.state = "done".into();
    }
    // even after a cancel the tiles that arrived are real, so the metadata follows them
    let arrived = if spec.mode == Mode::Raw { p.files_done } else { p.verified.saturating_sub(p.kept) };
    let limited = spec.meta_zooms.as_ref().filter(|z| !z.is_empty());
    if spec.fix_meta && (arrived > 0 || (limited.is_some() && p.state == "done")) {
        p.phase = "meta".into();
        report(&p);
        match fix_meta_for(&spec.dst, limited.map(|z| z.as_slice())).await {
            Ok(m) => p.meta = Some(m),
            Err(e) => p.meta = Some(format!("metadata.json: {e}")),
        }
    }
    p.rate_bps = p.bytes as f64 / started.elapsed().as_secs_f64().max(0.001);
    p.eta_s = None;
    report(&p);
    p
}

/// Rewrite metadata.json from the tiles present (the old one is kept as metadata.json.bak).
pub async fn fix_meta(side: &Side) -> Result<String> {
    fix_meta_for(side, None).await
}

/// `fix_meta`, or with `only` a metadata.json naming exactly those levels (`maps::derive_meta_for`).
pub async fn fix_meta_for(side: &Side, only: Option<&[u32]>) -> Result<String> {
    let zl = only.filter(|z| !z.is_empty()).map(|z| z.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(","));
    match side {
        Side::Board { session, root } => {
            let extra = zl.as_ref().map(|z| format!(" --zooms {}", shell_quote(z))).unwrap_or_default();
            let out = session.exec(&format!("python3 - --fix-meta {}{extra}", shell_quote(root)), Some(MAPS_SCRIPT.as_bytes()), std::time::Duration::from_secs(900)).await?;
            if out.ok() {
                Ok(out.stdout_text().trim().to_string())
            } else {
                Err(Error::Other(format!("fix-meta: {}", out.stderr_text().trim())))
            }
        }
        Side::Local(root) => {
            let root = root.clone();
            let only: Option<Vec<u32>> = only.filter(|z| !z.is_empty()).map(|z| z.to_vec());
            tokio::task::spawn_blocking(move || {
                let idx = maps::scan_local(&root, &|_, _| {});
                let meta = maps::derive_meta_for(&idx, only.as_deref()).ok_or_else(|| Error::Other("no tiles".into()))?;
                // the same minimal reader BASIR uses must find what was written
                let text = serde_json::to_string_pretty(&meta).unwrap_or_default();
                let path = root.join("metadata.json");
                if path.exists() {
                    let _ = std::fs::rename(&path, root.join("metadata.json.bak"));
                }
                let tmp = root.join("metadata.json.tmp");
                std::fs::write(&tmp, text.as_bytes()).map_err(|e| Error::Other(e.to_string()))?;
                std::fs::rename(&tmp, &path).map_err(|e| Error::Other(e.to_string()))?;
                Ok(format!("metadata.json: minzoom={} maxzoom={} ({} tiles)", meta["minzoom"], meta["maxzoom"], idx.n))
            })
            .await
            .map_err(|e| Error::Other(e.to_string()))?
        }
    }
}

/// One batch as one tar stream. Ok(false) = cancelled.
async fn copy_batch(src: &Side, dst: &Side, files: &[String], cancel: &mut watch::Receiver<bool>, counted: &mut (dyn FnMut(u64) + Send)) -> Result<bool> {
    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(16);
    let producer = produce(src.clone(), files.to_vec(), tx);
    let consumer = async {
        let mut sink = Sink::open(dst).await?;
        let mut cancelled = false;
        loop {
            tokio::select! {
                chunk = rx.recv() => match chunk {
                    Some(c) => {
                        counted(c.len() as u64);
                        sink.write(&c).await?;
                    }
                    None => break,
                },
                _ = cancel.changed() => if *cancel.borrow() { cancelled = true; break; },
            }
        }
        if cancelled {
            sink.abort().await;
            return Ok(false);
        }
        sink.finish().await?;
        Ok::<bool, Error>(true)
    };
    let (prod, cons) = tokio::join!(producer, consumer);
    let done = cons?;
    if done {
        prod?;
    }
    Ok(done)
}

/// The source side: a tar stream of `files`, in chunks.
async fn produce(src: Side, files: Vec<String>, tx: mpsc::Sender<Vec<u8>>) -> Result<()> {
    match src {
        Side::Local(root) => {
            for rel in files {
                let Ok(data) = tokio::fs::read(root.join(&rel)).await else { continue };
                let mut chunk = tar_header(&rel, data.len() as u64).to_vec();
                chunk.extend_from_slice(&data);
                chunk.resize(chunk.len() + pad(data.len() as u64), 0);
                if tx.send(chunk).await.is_err() {
                    return Ok(());
                }
            }
            let _ = tx.send(vec![0u8; 1024]).await;
            Ok(())
        }
        Side::Board { session, root } => {
            let mut proc = session.spawn(&format!("tar -C {} --ignore-failed-read -cf - -T -", shell_quote(&root))).await?;
            let mut list = files.join("\n").into_bytes();
            list.push(b'\n');
            let mut w = proc.stdin();
            w.write_all(&list).await.map_err(|e| Error::Ssh(e.to_string()))?;
            w.flush().await.map_err(|e| Error::Ssh(e.to_string()))?;
            drop(w);
            proc.close_stdin().await?;
            while let Some(c) = proc.next_stdout().await {
                if tx.send(c).await.is_err() {
                    proc.kill().await;
                    return Ok(());
                }
            }
            // 2 = some files could not be read (deleted meanwhile): they stay missing and are counted next time
            match proc.exit {
                Some(0) | Some(2) => Ok(()),
                other => Err(Error::Other(format!("tar on the source ({other:?}): {}", proc.stderr_text()))),
            }
        }
    }
}

enum Sink {
    Board { proc: crate::ssh::Process, w: Box<dyn tokio::io::AsyncWrite + Send + Unpin> },
    Local(TarWriterFs),
}

impl Sink {
    async fn open(dst: &Side) -> Result<Sink> {
        match dst {
            Side::Board { session, root } => {
                let q = shell_quote(root);
                let proc = session.spawn(&format!("mkdir -p {q} && tar -C {q} -xf -")).await?;
                let w = Box::new(proc.stdin());
                Ok(Sink::Board { proc, w })
            }
            Side::Local(root) => {
                std::fs::create_dir_all(root).map_err(|e| Error::Other(format!("{}: {e}", root.display())))?;
                Ok(Sink::Local(TarWriterFs::new(root.clone())))
            }
        }
    }

    async fn write(&mut self, data: &[u8]) -> Result<()> {
        match self {
            Sink::Board { w, proc } => {
                if w.write_all(data).await.is_err() {
                    proc.finish().await;
                    return Err(Error::Other(format!("tar on the target stopped: {}", proc.stderr_text())));
                }
                Ok(())
            }
            Sink::Local(t) => t.feed(data),
        }
    }

    async fn finish(self) -> Result<()> {
        match self {
            Sink::Board { mut proc, mut w } => {
                let _ = w.flush().await;
                drop(w);
                proc.close_stdin().await?;
                match proc.finish().await {
                    Some(0) => Ok(()),
                    other => Err(Error::Other(format!("tar on the target ({other:?}): {}", proc.stderr_text()))),
                }
            }
            Sink::Local(t) => t.done(),
        }
    }

    async fn abort(self) {
        if let Sink::Board { proc, .. } = self {
            proc.kill().await;
        }
    }
}


// ───────────────────────────── the safe modes ─────────────────────────────

/// What the source side hands the target side, file by file.
#[derive(Debug)]
enum Item {
    Begin { rel: String, size: u64 },
    Data(Vec<u8>),
    /// The file is complete; its md5 (None: it changed while being read, the target drops it).
    End { md5: Option<String> },
    Refused { rel: String, reason: String },
    Vanished,
}

/// One line of the target's answer.
#[derive(Debug, Clone, PartialEq)]
pub enum RxLine {
    Ok { rel: String, md5: String },
    Have { rel: String, md5: String },
    Bad { rel: String, reason: String },
    Mismatch { rel: String, got: String, want: String },
}

impl RxLine {
    pub fn parse(line: &str) -> Option<RxLine> {
        let f: Vec<&str> = line.split('\t').collect();
        let s = |i: usize| f.get(i).map(|v| v.to_string()).unwrap_or_default();
        Some(match *f.first()? {
            "ok" => RxLine::Ok { rel: s(1), md5: s(2) },
            "have" => RxLine::Have { rel: s(1), md5: s(2) },
            "bad" => RxLine::Bad { rel: s(1), reason: s(2) },
            "mismatch" => RxLine::Mismatch { rel: s(1), got: s(2), want: s(3) },
            _ => return None,
        })
    }
}

/// The target's verdict on one batch.
struct RxOutcome {
    lines: Vec<RxLine>,
    /// The stream reached its end marker.
    complete: bool,
    error: Option<String>,
}

/// One batch, the safe way. Ok(false) = cancelled. Counts go into `p` either way.
async fn copy_batch_safe(spec: &Spec, files: &[String], cancel: &mut watch::Receiver<bool>, p: &mut Progress, tick: &mut (dyn FnMut(u64, &Progress) + Send)) -> Result<bool> {
    let (tx, mut rx) = mpsc::channel::<Item>(64);
    let producer = produce_safe(spec.src.clone(), files.to_vec(), spec.mode, tx);
    let mut expected: HashMap<String, String> = HashMap::new();
    let consumer = async {
        let mut sink = SafeSink::open(&spec.dst, spec.mode, spec.overwrite).await?;
        let mut cur: Option<String> = None;
        let mut cancelled = false;
        let mut failed: Option<Error> = None;
        loop {
            tokio::select! {
                item = rx.recv() => match item {
                    Some(Item::Begin { rel, size }) => {
                        if let Err(e) = sink.begin(&rel, size).await { failed = Some(e); break; }
                        cur = Some(rel);
                    }
                    Some(Item::Data(d)) => {
                        tick(d.len() as u64, p);
                        if let Err(e) = sink.data(&d).await { failed = Some(e); break; }
                    }
                    Some(Item::End { md5 }) => {
                        let want = md5.clone().unwrap_or_else(|| "broken".into());
                        if let Err(e) = sink.end(&want).await { failed = Some(e); break; }
                        if let Some(rel) = cur.take() {
                            match md5 {
                                Some(m) => {
                                    p.sent += 1;
                                    expected.insert(rel, m);
                                }
                                None => {
                                    p.rejected_source += 1;
                                    p.problem(&rel, "source", "changed_while_read");
                                    p.refused_source.push(rel);
                                }
                            }
                        }
                    }
                    Some(Item::Refused { rel, reason }) => {
                        p.rejected_source += 1;
                        p.problem(&rel, "source", &reason);
                        p.refused_source.push(rel);
                    }
                    Some(Item::Vanished) => p.vanished += 1,
                    None => break,
                },
                _ = cancel.changed() => if *cancel.borrow() { cancelled = true; break; },
            }
        }
        let complete = !cancelled && failed.is_none() && cur.is_none();
        let out = sink.close(complete).await;
        Ok::<(RxOutcome, bool, Option<Error>), Error>((out, cancelled, failed))
    };
    let (prod, cons) = tokio::join!(producer, consumer);
    let (out, cancelled, failed) = cons?;
    tally(p, &expected, &out.lines);
    if cancelled {
        return Ok(false);
    }
    if let Some(e) = failed {
        return Err(match out.error {
            Some(x) if !x.trim().is_empty() => Error::Other(format!("{e} ({})", x.trim())),
            _ => e,
        });
    }
    prod?;
    if !out.complete {
        return Err(Error::Other(format!("the target stopped before the end of the batch: {}", out.error.unwrap_or_default())));
    }
    Ok(true)
}

/// The target's lines against what was sent.
fn tally(p: &mut Progress, expected: &HashMap<String, String>, lines: &[RxLine]) {
    let mut answered = std::collections::HashSet::new();
    for l in lines {
        match l {
            RxLine::Ok { rel, md5 } => {
                answered.insert(rel.as_str());
                if expected.get(rel) == Some(md5) {
                    p.verified += 1;
                } else {
                    p.mismatched += 1;
                    p.problem(rel, "target", "mismatch");
                }
            }
            RxLine::Have { rel, md5 } => {
                answered.insert(rel.as_str());
                if expected.get(rel) == Some(md5) {
                    p.verified += 1;
                    p.kept += 1;
                } else {
                    p.mismatched += 1;
                    p.problem(rel, "target", "differs_kept");
                }
            }
            RxLine::Bad { rel, reason } => {
                answered.insert(rel.as_str());
                p.rejected_target += 1;
                p.problem(rel, "target", reason);
            }
            RxLine::Mismatch { rel, .. } => {
                answered.insert(rel.as_str());
                p.mismatched += 1;
                p.problem(rel, "target", "mismatch");
            }
        }
    }
    let mut lost: Vec<&String> = expected.keys().filter(|r| !answered.contains(r.as_str())).collect();
    lost.sort();
    for r in lost {
        p.lost += 1;
        p.problem(r, "target", "lost");
    }
}

/// The source side: every file checked, read once, with its md5.
async fn produce_safe(src: Side, files: Vec<String>, mode: Mode, tx: mpsc::Sender<Item>) -> Result<()> {
    match src {
        Side::Local(root) => tokio::task::spawn_blocking(move || produce_local(&root, &files, mode, &tx)).await.map_err(|e| Error::Other(e.to_string()))?,
        Side::Board { session, root } => {
            let flag = if mode == Mode::Files { " --files" } else { "" };
            let mut proc = session.spawn(&format!("python3 -c {} --send {}{flag}", shell_quote(TILES_IO), shell_quote(&root))).await?;
            let mut list = files.join("\n").into_bytes();
            list.push(b'\n');
            let mut w = proc.stdin();
            w.write_all(&list).await.map_err(|e| Error::Ssh(e.to_string()))?;
            w.flush().await.map_err(|e| Error::Ssh(e.to_string()))?;
            drop(w);
            proc.close_stdin().await?;
            let mut frames = Frames::default();
            let mut ended = false;
            while let Some(c) = proc.next_stdout().await {
                let mut items = Vec::new();
                frames.feed(&c, &mut items).map_err(Error::Other)?;
                for it in items {
                    if tx.send(it).await.is_err() {
                        proc.kill().await;
                        return Ok(());
                    }
                }
                ended = frames.ended;
            }
            match proc.exit {
                Some(0) if ended => Ok(()),
                other => Err(Error::Other(format!("the sender on the source stopped ({other:?}): {}", proc.stderr_text()))),
            }
        }
    }
}

fn produce_local(root: &Path, files: &[String], mode: Mode, tx: &mpsc::Sender<Item>) -> Result<()> {
    let send = |it: Item| tx.blocking_send(it).is_ok();
    for rel in files {
        let path = root.join(rel);
        if mode == Mode::Tiles {
            let data = match std::fs::File::open(&path) {
                Ok(f) => {
                    let mut d = Vec::new();
                    match f.take(TILE_MAX + 1).read_to_end(&mut d) {
                        Ok(_) => d,
                        Err(e) => {
                            if !send(Item::Refused { rel: rel.clone(), reason: format!("io:{e}") }) {
                                return Ok(());
                            }
                            continue;
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    if !send(Item::Vanished) {
                        return Ok(());
                    }
                    continue;
                }
                Err(e) => {
                    if !send(Item::Refused { rel: rel.clone(), reason: format!("io:{e}") }) {
                        return Ok(());
                    }
                    continue;
                }
            };
            let why = if data.len() as u64 > TILE_MAX { Some("too_big".to_string()) } else { tilecheck::check_tile(&data) };
            if let Some(reason) = why {
                if !send(Item::Refused { rel: rel.clone(), reason }) {
                    return Ok(());
                }
                continue;
            }
            let md5 = format!("{:x}", md5::compute(&data));
            if !(send(Item::Begin { rel: rel.clone(), size: data.len() as u64 }) && send(Item::Data(data)) && send(Item::End { md5: Some(md5) })) {
                return Ok(());
            }
            continue;
        }
        let mut f = match std::fs::File::open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if !send(Item::Vanished) {
                    return Ok(());
                }
                continue;
            }
            Err(e) => {
                if !send(Item::Refused { rel: rel.clone(), reason: format!("io:{e}") }) {
                    return Ok(());
                }
                continue;
            }
        };
        let size = f.metadata().map(|m| m.len()).unwrap_or(0);
        let mut buf = vec![0u8; 1 << 20];
        let first = f.read(&mut buf[..16]).unwrap_or(0);
        if let Some(reason) = tilecheck::check_file(&buf[..first], size, rel) {
            if !send(Item::Refused { rel: rel.clone(), reason }) {
                return Ok(());
            }
            continue;
        }
        if !send(Item::Begin { rel: rel.clone(), size }) {
            return Ok(());
        }
        let mut ctx = md5::Context::new();
        let mut left = size;
        let mut chunk = buf[..first].to_vec();
        loop {
            let take = (chunk.len() as u64).min(left) as usize;
            chunk.truncate(take);
            if !chunk.is_empty() {
                ctx.consume(&chunk);
                left -= take as u64;
                if !send(Item::Data(std::mem::take(&mut chunk))) {
                    return Ok(());
                }
            }
            if left == 0 {
                break;
            }
            let n = f.read(&mut buf[..(left.min(1 << 20)) as usize]).unwrap_or(0);
            if n == 0 {
                break;
            }
            chunk = buf[..n].to_vec();
        }
        if left > 0 {
            // shrank while being read: the target is told to drop it
            while left > 0 {
                let k = left.min(1 << 20);
                if !send(Item::Data(vec![0u8; k as usize])) {
                    return Ok(());
                }
                left -= k;
            }
            if !send(Item::End { md5: None }) {
                return Ok(());
            }
            continue;
        }
        if !send(Item::End { md5: Some(format!("{:x}", ctx.compute())) }) {
            return Ok(());
        }
    }
    Ok(())
}

/// The board sender's frames (`basir_tiles_io.py --send`) back into items.
#[derive(Default)]
struct Frames {
    line: Vec<u8>,
    /// Bytes of the current file still to come.
    left: u64,
    /// After a file's bytes: its `M`/`X` line is next.
    trailer: bool,
    ended: bool,
}

impl Frames {
    fn feed(&mut self, mut data: &[u8], out: &mut Vec<Item>) -> std::result::Result<(), String> {
        while !data.is_empty() {
            if self.left > 0 {
                let n = (self.left as usize).min(data.len());
                out.push(Item::Data(data[..n].to_vec()));
                self.left -= n as u64;
                data = &data[n..];
                if self.left == 0 {
                    self.trailer = true;
                }
                continue;
            }
            let Some(nl) = data.iter().position(|&b| b == b'\n') else {
                self.line.extend_from_slice(data);
                if self.line.len() > 1 << 16 {
                    return Err("sender: line too long".into());
                }
                return Ok(());
            };
            self.line.extend_from_slice(&data[..nl]);
            data = &data[nl + 1..];
            let line = String::from_utf8_lossy(&std::mem::take(&mut self.line)).into_owned();
            let f: Vec<&str> = line.splitn(3, '\t').collect();
            if self.trailer {
                self.trailer = false;
                match f[0] {
                    "M" if f.len() >= 2 => out.push(Item::End { md5: Some(f[1].trim().to_string()) }),
                    "X" => out.push(Item::End { md5: None }),
                    _ => return Err(format!("sender: no checksum after a file ({line})")),
                }
                continue;
            }
            match (f[0], f.len()) {
                ("F", 3) => {
                    let size: u64 = f[1].parse().map_err(|_| format!("sender: {line}"))?;
                    out.push(Item::Begin { rel: f[2].to_string(), size });
                    self.left = size;
                    self.trailer = size == 0;
                }
                ("R", 3) => out.push(Item::Refused { rel: f[1].to_string(), reason: f[2].to_string() }),
                ("V", _) => out.push(Item::Vanished),
                ("E", _) => self.ended = true,
                _ => return Err(format!("sender: {line}")),
            }
        }
        Ok(())
    }
}

/// The target side of a safe copy.
enum SafeSink {
    Board(BoardSink),
    Local(LocalSink),
}

struct BoardSink {
    w: Box<dyn tokio::io::AsyncWrite + Send + Unpin>,
    buf: Vec<u8>,
    pad: usize,
    reader: tokio::task::JoinHandle<(Vec<RxLine>, Option<u32>, String, bool)>,
    kill: Option<oneshot::Sender<()>>,
}

impl SafeSink {
    async fn open(dst: &Side, mode: Mode, overwrite: bool) -> Result<SafeSink> {
        match dst {
            Side::Board { session, root } => {
                let mut cmd = format!("python3 -c {} --recv {}", shell_quote(TILES_IO), shell_quote(root));
                if mode == Mode::Files {
                    cmd.push_str(" --files");
                }
                if overwrite {
                    cmd.push_str(" --overwrite");
                }
                let mut proc = session.spawn(&cmd).await?;
                let w = Box::new(proc.stdin());
                let (kill, mut kill_rx) = oneshot::channel::<()>();
                let reader = tokio::spawn(async move {
                    let mut lines = Vec::new();
                    let mut ended = false;
                    let mut part = Vec::new();
                    let mut killed = false;
                    loop {
                        let chunk = tokio::select! {
                            c = proc.next_stdout() => c,
                            r = &mut kill_rx, if !killed => {
                                killed = true;
                                if r.is_ok() { proc.kill().await; }
                                continue;
                            }
                        };
                        let Some(c) = chunk else { break };
                        part.extend_from_slice(&c);
                        while let Some(nl) = part.iter().position(|&b| b == b'\n') {
                            let l = String::from_utf8_lossy(&part[..nl]).into_owned();
                            part.drain(..=nl);
                            if l.starts_with("end\t") {
                                tracing::debug!(target: "maptransfer", "receiver: {}", &l[4..]);
                                ended = l.contains("\"complete\":true");
                            } else if let Some(x) = RxLine::parse(&l) {
                                lines.push(x);
                            }
                        }
                    }
                    let err = proc.stderr_text();
                    (lines, proc.exit, err, ended)
                });
                Ok(SafeSink::Board(BoardSink { w, buf: Vec::with_capacity(1 << 18), pad: 0, reader, kill: Some(kill) }))
            }
            Side::Local(root) => {
                std::fs::create_dir_all(root).map_err(|e| Error::Other(format!("{}: {e}", root.display())))?;
                Ok(SafeSink::Local(LocalSink::new(root.clone(), mode, overwrite)))
            }
        }
    }

    async fn begin(&mut self, rel: &str, size: u64) -> Result<()> {
        match self {
            SafeSink::Board(b) => {
                b.buf.extend_from_slice(&tar_header(rel, size));
                b.pad = pad(size);
                b.flush_if(1 << 18).await
            }
            SafeSink::Local(l) => {
                l.begin(rel, size);
                Ok(())
            }
        }
    }

    async fn data(&mut self, d: &[u8]) -> Result<()> {
        match self {
            SafeSink::Board(b) => {
                b.buf.extend_from_slice(d);
                b.flush_if(1 << 18).await
            }
            SafeSink::Local(l) => {
                l.data(d);
                Ok(())
            }
        }
    }

    async fn end(&mut self, md5: &str) -> Result<()> {
        match self {
            SafeSink::Board(b) => {
                let p = b.pad;
                b.buf.resize(b.buf.len() + p, 0);
                b.pad = 0;
                b.member(SIDECAR, md5.as_bytes());
                b.flush_if(1 << 18).await
            }
            SafeSink::Local(l) => {
                l.end(md5);
                Ok(())
            }
        }
    }

    /// Finish (`complete`: the end marker goes too) or abort, and collect the target's answer.
    async fn close(self, complete: bool) -> RxOutcome {
        match self {
            SafeSink::Board(mut b) => {
                let mut err = None;
                if complete {
                    b.member(END, b"");
                    b.buf.extend_from_slice(&[0u8; 1024]);
                    if let Err(e) = b.flush_if(0).await {
                        err = Some(e.to_string());
                    }
                    let _ = b.w.flush().await;
                    let _ = b.w.shutdown().await; // EOF
                } else if let Some(k) = b.kill.take() {
                    let _ = k.send(());
                }
                drop(b.w);
                let (lines, exit, stderr, ended) = b.reader.await.unwrap_or_default();
                if err.is_none() && !(ended && exit == Some(0)) {
                    err = Some(format!("receiver exit {exit:?}: {stderr}"));
                }
                RxOutcome { lines, complete: complete && ended, error: err }
            }
            SafeSink::Local(mut l) => {
                l.abort_current();
                RxOutcome { lines: std::mem::take(&mut l.lines), complete, error: None }
            }
        }
    }
}

impl BoardSink {
    fn member(&mut self, name: &str, data: &[u8]) {
        self.buf.extend_from_slice(&tar_header(name, data.len() as u64));
        self.buf.extend_from_slice(data);
        self.buf.resize(self.buf.len() + pad(data.len() as u64), 0);
    }

    async fn flush_if(&mut self, at: usize) -> Result<()> {
        if self.buf.len() >= at.max(1) {
            if self.w.write_all(&self.buf).await.is_err() {
                return Err(Error::Other("the receiver on the target stopped".into()));
            }
            self.buf.clear();
        }
        Ok(())
    }
}

/// The receiver on this computer: the same rules as the board's (`basir_tiles_io.Receiver`).
/// Files are renamed into place only when whole and md5-equal; no fsync (a computer's disk is not
/// unplugged the way a board's power is).
pub struct LocalSink {
    root: PathBuf,
    mode: Mode,
    overwrite: bool,
    cur: Option<Incoming>,
    pub lines: Vec<RxLine>,
}

struct Incoming {
    rel: String,
    /// None: refused (still consumed until its end).
    target: Option<(PathBuf, PathBuf)>,
    /// Tiles: the whole file; other files: the first bytes.
    data: Vec<u8>,
    file: Option<std::fs::File>,
    ctx: md5::Context,
    size: u64,
    got: u64,
    have: Option<String>,
}

impl LocalSink {
    pub fn new(root: PathBuf, mode: Mode, overwrite: bool) -> Self {
        LocalSink { root, mode, overwrite, cur: None, lines: Vec::new() }
    }

    fn bad(&mut self, rel: &str, reason: &str) {
        self.lines.push(RxLine::Bad { rel: rel.into(), reason: reason.into() });
    }

    pub fn begin(&mut self, rel: &str, size: u64) {
        self.abort_current();
        let tiles = self.mode == Mode::Tiles;
        let mut inc = Incoming { rel: rel.into(), target: None, data: Vec::new(), file: None, ctx: md5::Context::new(), size, got: 0, have: None };
        let safe = tilecheck::safe_rel(rel, tiles).filter(|r| Path::new(r).components().all(|c| matches!(c, Component::Normal(_))));
        let Some(safe) = safe else {
            self.bad(rel, "unsafe_name");
            self.cur = Some(inc);
            return;
        };
        if tiles && size > TILE_MAX {
            self.bad(rel, "too_big");
            self.cur = Some(inc);
            return;
        }
        let fin = self.root.join(&safe);
        if let Some(parent) = fin.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                self.bad(rel, &format!("dir:{e}"));
                self.cur = Some(inc);
                return;
            }
        }
        if !self.overwrite && fin.exists() {
            if tiles {
                if let Ok(old) = std::fs::read(&fin) {
                    if tilecheck::check_tile(&old).is_none() {
                        inc.have = Some(format!("{:x}", md5::compute(&old)));
                    }
                }
            } else if std::fs::metadata(&fin).map(|m| m.len()).ok() == Some(size) {
                inc.have = md5_of(&fin);
            }
        }
        let part = fin.with_file_name(format!(".{}.part", fin.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
        if inc.have.is_none() && !tiles {
            match std::fs::File::create(&part) {
                Ok(f) => inc.file = Some(f),
                Err(e) => {
                    self.bad(rel, &format!("io:{e}"));
                    self.cur = Some(inc);
                    return;
                }
            }
        }
        inc.target = Some((fin, part));
        self.cur = Some(inc);
    }

    pub fn data(&mut self, d: &[u8]) {
        let Some(inc) = &mut self.cur else { return };
        inc.got += d.len() as u64;
        if inc.target.is_none() || inc.have.is_some() {
            return;
        }
        inc.ctx.consume(d);
        if let Some(f) = &mut inc.file {
            if inc.data.len() < 16 {
                inc.data.extend_from_slice(&d[..d.len().min(16 - inc.data.len())]);
            }
            if let Err(e) = f.write_all(d) {
                let rel = inc.rel.clone();
                if let Some((_, part)) = inc.target.take() {
                    let _ = std::fs::remove_file(part);
                }
                self.bad(&rel, &format!("io:{e}"));
            }
        } else {
            inc.data.extend_from_slice(d);
        }
    }

    pub fn end(&mut self, want: &str) {
        let Some(inc) = self.cur.take() else { return };
        let Some((fin, part)) = inc.target else { return };
        let rel = inc.rel;
        if inc.got != inc.size {
            let _ = std::fs::remove_file(&part);
            self.bad(&rel, "incomplete");
            return;
        }
        if let Some(m) = inc.have {
            self.lines.push(RxLine::Have { rel, md5: m });
            return;
        }
        let why = match self.mode {
            Mode::Tiles => tilecheck::check_tile(&inc.data),
            _ => tilecheck::check_file(&inc.data, inc.got, &rel),
        };
        if let Some(reason) = why {
            let _ = std::fs::remove_file(&part);
            self.bad(&rel, &reason);
            return;
        }
        let md5 = format!("{:x}", inc.ctx.compute());
        if md5 != want {
            let _ = std::fs::remove_file(&part);
            if want == "broken" {
                self.bad(&rel, "source_broken");
            } else {
                self.lines.push(RxLine::Mismatch { rel, got: md5, want: want.into() });
            }
            return;
        }
        let written = match inc.file {
            Some(f) => f.sync_data().map(|_| ()).or(Ok::<(), std::io::Error>(())),
            None => std::fs::write(&part, &inc.data),
        };
        match written.and_then(|_| std::fs::rename(&part, &fin)) {
            Ok(()) => self.lines.push(RxLine::Ok { rel, md5 }),
            Err(e) => {
                let _ = std::fs::remove_file(&part);
                self.bad(&rel, &format!("io:{e}"));
            }
        }
    }

    /// A file that never got its end: its .part goes, nothing takes its name.
    pub fn abort_current(&mut self) {
        if let Some(inc) = self.cur.take() {
            if let Some((_, part)) = inc.target {
                let _ = std::fs::remove_file(part);
                if inc.have.is_none() {
                    self.bad(&inc.rel, "incomplete");
                }
            }
        }
    }
}

fn md5_of(p: &Path) -> Option<String> {
    let mut f = std::fs::File::open(p).ok()?;
    let mut ctx = md5::Context::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        ctx.consume(&buf[..n]);
    }
    Some(format!("{:x}", ctx.compute()))
}

fn pad(len: u64) -> usize {
    ((512 - (len % 512)) % 512) as usize
}

/// A ustar header for a regular file (names here are short: `18/167655/105601.png`).
pub fn tar_header(name: &str, size: u64) -> [u8; 512] {
    let mut h = [0u8; 512];
    let n = name.as_bytes();
    let (prefix, base) = if n.len() > 100 {
        match name[..name.len().min(155)].rfind('/') {
            Some(i) if name.len() - i - 1 <= 100 => (&n[..i], &n[i + 1..]),
            _ => (&n[..0], &n[..100]),
        }
    } else {
        (&n[..0], n)
    };
    h[..base.len()].copy_from_slice(base);
    let octal = |h: &mut [u8; 512], at: usize, width: usize, v: u64| {
        let s = format!("{v:0w$o}\0", w = width - 1);
        h[at..at + width].copy_from_slice(s.as_bytes());
    };
    octal(&mut h, 100, 8, 0o644);
    octal(&mut h, 108, 8, 0);
    octal(&mut h, 116, 8, 0);
    octal(&mut h, 124, 12, size);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    octal(&mut h, 136, 12, now);
    h[156] = b'0';
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    h[345..345 + prefix.len()].copy_from_slice(prefix);
    h[148..156].copy_from_slice(b"        ");
    let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
    let s = format!("{sum:06o}\0 ");
    h[148..156].copy_from_slice(s.as_bytes());
    h
}

/// Unpacks a tar stream into a folder as it arrives. Only plain relative paths are accepted: a
/// board is not allowed to write outside the folder the user picked.
pub struct TarWriterFs {
    root: PathBuf,
    buf: Vec<u8>,
    /// The file being written: path, bytes left, padding after it.
    cur: Option<(PathBuf, std::fs::File, u64, usize)>,
    skip: u64,
    long_name: Option<String>,
    pub files: u64,
    ended: bool,
}

impl TarWriterFs {
    pub fn new(root: PathBuf) -> Self {
        TarWriterFs { root, buf: Vec::new(), cur: None, skip: 0, long_name: None, files: 0, ended: false }
    }

    fn safe(&self, name: &str) -> Option<PathBuf> {
        let p = Path::new(name.trim_start_matches("./"));
        if p.as_os_str().is_empty() || !p.components().all(|c| matches!(c, Component::Normal(_))) {
            return None;
        }
        Some(self.root.join(p))
    }

    pub fn feed(&mut self, mut data: &[u8]) -> Result<()> {
        use std::io::Write;
        let io = |e: std::io::Error| Error::Other(e.to_string());
        while !data.is_empty() {
            if self.skip > 0 {
                let n = (self.skip as usize).min(data.len());
                self.skip -= n as u64;
                data = &data[n..];
                continue;
            }
            if let Some((path, f, left, padding)) = &mut self.cur {
                let n = (*left as usize).min(data.len());
                f.write_all(&data[..n]).map_err(io)?;
                *left -= n as u64;
                data = &data[n..];
                if *left == 0 {
                    let (tmp, padding) = (path.clone(), *padding);
                    self.cur = None;
                    let target = PathBuf::from(tmp.to_string_lossy().trim_end_matches(".stpart").to_string());
                    std::fs::rename(&tmp, &target).map_err(io)?;
                    self.files += 1;
                    self.skip = padding as u64;
                }
                continue;
            }
            let need = 512 - self.buf.len();
            let n = need.min(data.len());
            self.buf.extend_from_slice(&data[..n]);
            data = &data[n..];
            if self.buf.len() < 512 {
                continue;
            }
            let h = std::mem::take(&mut self.buf);
            if h.iter().all(|&b| b == 0) {
                self.ended = true;
                continue;
            }
            let field = |a: usize, b: usize| String::from_utf8_lossy(&h[a..b]).trim_end_matches('\0').to_string();
            let size = u64::from_str_radix(field(124, 136).trim().trim_end_matches('\0'), 8).unwrap_or(0);
            let kind = h[156];
            let mut name = field(0, 100);
            let prefix = field(345, 500);
            if !prefix.is_empty() {
                name = format!("{prefix}/{name}");
            }
            if let Some(l) = self.long_name.take() {
                name = l;
            }
            let padding = pad(size);
            match kind {
                b'L' => {
                    // GNU long name: the next `size` bytes are the name of the following entry
                    let mut nb = Vec::new();
                    let mut left = size as usize;
                    let take = left.min(data.len());
                    nb.extend_from_slice(&data[..take]);
                    left -= take;
                    data = &data[take..];
                    if left > 0 {
                        return Err(Error::Other("tar: split long name".into()));
                    }
                    self.long_name = Some(String::from_utf8_lossy(&nb).trim_end_matches('\0').to_string());
                    self.skip = padding as u64;
                }
                b'0' | 0 => {
                    let target = self.safe(&name).ok_or_else(|| Error::Other(format!("tar: refused path {name}")))?;
                    if let Some(parent) = target.parent() {
                        std::fs::create_dir_all(parent).map_err(io)?;
                    }
                    let tmp = PathBuf::from(format!("{}.stpart", target.display()));
                    let f = std::fs::File::create(&tmp).map_err(io)?;
                    if size == 0 {
                        drop(f);
                        std::fs::rename(&tmp, &target).map_err(io)?;
                        self.files += 1;
                        self.skip = padding as u64;
                    } else {
                        self.cur = Some((tmp, f, size, padding));
                    }
                }
                b'5' => {
                    if let Some(d) = self.safe(&name) {
                        std::fs::create_dir_all(d).map_err(io)?;
                    }
                    self.skip = size + padding as u64;
                }
                _ => self.skip = size + padding as u64,
            }
        }
        Ok(())
    }

    pub fn done(self) -> Result<()> {
        if self.cur.is_some() {
            return Err(Error::Other("tar stream ended inside a file".into()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn local_to_local_copies_exactly_the_list() {
        let base = std::env::temp_dir().join(format!("maptransfer_{}", std::process::id()));
        let (a, b) = (base.join("a"), base.join("b"));
        let _ = std::fs::remove_dir_all(&base);
        let mut files = Vec::new();
        for (x, y, len) in [(1u32, 2u32, 700usize), (1, 3, 512), (2, 9, 0), (2, 10, 1)] {
            let rel = format!("18/{x}/{y}.png");
            std::fs::create_dir_all(a.join(format!("18/{x}"))).unwrap();
            std::fs::write(a.join(&rel), (0..len).map(|i| (i % 251) as u8).collect::<Vec<_>>()).unwrap();
            files.push(rel);
        }
        files.push("18/7/7.png".into()); // vanished meanwhile: skipped, not fatal
        let (_tx, rx) = watch::channel(false);
        let spec = Spec { id: "t".into(), src: Side::Local(a.clone()), dst: Side::Local(b.clone()), files: files.clone(), est_bytes: 1213, fix_meta: true, meta_zooms: None, mode: Mode::Raw, overwrite: false };
        let p = run(spec, rx, &|_| {}).await;
        assert_eq!(p.state, "done", "{:?}", p.error);
        for f in &files[..4] {
            assert_eq!(std::fs::read(a.join(f)).unwrap(), std::fs::read(b.join(f)).unwrap(), "{f}");
        }
        let meta: serde_json::Value = serde_json::from_slice(&std::fs::read(b.join("metadata.json")).unwrap()).unwrap();
        assert_eq!(meta["maxzoom"], 18);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Tiles the safe way, folder to folder: the good ones arrive byte for byte with their md5
    /// checked; a cut-off tile, an error page, an empty file and a 512x512 tile are refused at the
    /// source with their reason; a good tile already there is kept; a truncated one is replaced.
    #[tokio::test]
    async fn tiles_are_checked_and_verified() {
        use crate::tilecheck::samples::{jpeg, png};
        let base = std::env::temp_dir().join(format!("maptransfer_safe_{}", std::process::id()));
        let (a, b) = (base.join("a"), base.join("b"));
        let _ = std::fs::remove_dir_all(&base);
        let put = |root: &Path, rel: &str, d: &[u8]| {
            std::fs::create_dir_all(root.join(rel).parent().unwrap()).unwrap();
            std::fs::write(root.join(rel), d).unwrap();
        };
        let good: Vec<(String, Vec<u8>)> = (0..30u8).map(|i| (format!("18/{}/{}.png", 100 + i % 4, 50 + i), if i % 5 == 0 { png(256, 256) } else { jpeg(256, 256, i) })).collect();
        for (r, d) in &good {
            put(&a, r, d);
        }
        let j = jpeg(256, 256, 77);
        put(&a, "18/200/1.png", &j[..j.len() / 2]);
        put(&a, "18/200/2.png", b"<html><body>Service Unavailable</body></html>");
        put(&a, "18/200/3.png", b"");
        put(&a, "18/200/4.png", &jpeg(512, 512, 1));
        // the target already has two of them: one good (kept), one truncated by an old copy (replaced)
        put(&b, &good[0].0, &good[0].1);
        put(&b, &good[1].0, &good[1].1[..100]);
        let mut files: Vec<String> = good.iter().map(|(r, _)| r.clone()).collect();
        files.extend((1..=4).map(|i| format!("18/200/{i}.png")));
        files.push("18/200/9.png".into());
        let (_tx, rx) = watch::channel(false);
        let spec = Spec { id: "s".into(), src: Side::Local(a.clone()), dst: Side::Local(b.clone()), files, est_bytes: 0, fix_meta: true, meta_zooms: None, mode: Mode::Tiles, overwrite: false };
        let p = run(spec, rx, &|_| {}).await;
        assert_eq!(p.state, "done", "{:?}", p.error);
        assert_eq!((p.sent, p.verified, p.kept, p.rejected_source, p.rejected_target, p.mismatched, p.lost, p.vanished), (30, 30, 1, 4, 0, 0, 0, 1), "{:?}", p.problems);
        let reasons: Vec<(&str, &str)> = p.problems.iter().map(|x| (x.rel.as_str(), x.reason.as_str())).collect();
        assert_eq!(reasons, vec![("18/200/1.png", "truncated"), ("18/200/2.png", "html"), ("18/200/3.png", "empty"), ("18/200/4.png", "size:512x512")]);
        for (r, d) in &good {
            assert_eq!(&std::fs::read(b.join(r)).unwrap(), d, "{r}");
        }
        assert!(!b.join("18/200").exists(), "nothing of the refused tiles");
        let leftovers: Vec<_> = walk(&b).into_iter().filter(|f| f.contains(".part")).collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        let meta = std::fs::read_to_string(b.join("metadata.json")).unwrap();
        assert_eq!((maps::basir_meta_int(&meta, "minzoom"), maps::basir_meta_int(&meta, "maxzoom"), maps::basir_meta_int(&meta, "tilesize")), (18, 18, 256));
        let _ = std::fs::remove_dir_all(&base);
    }

    fn walk(root: &Path) -> Vec<String> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                if e.path().is_dir() {
                    stack.push(e.path());
                } else {
                    // the board's names, '/' on every OS (Windows lists them with '\\')
                    out.push(e.path().strip_prefix(root).unwrap().display().to_string().replace('\\', "/"));
                }
            }
        }
        out
    }

    /// A stream cut inside a tile, or before its md5: nothing under the tile's name, no .part.
    #[test]
    fn a_cut_stream_leaves_nothing_behind() {
        use crate::tilecheck::samples::jpeg;
        let root = std::env::temp_dir().join(format!("localsink_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let j = jpeg(256, 256, 4);
        let md5 = format!("{:x}", md5::compute(&j));
        let mut s = LocalSink::new(root.clone(), Mode::Tiles, false);
        s.begin("18/1/1.png", j.len() as u64);
        s.data(&j);
        s.end(&md5);
        s.begin("18/1/2.png", j.len() as u64);
        s.data(&j[..j.len() / 2]);
        s.abort_current();
        s.begin("18/1/3.png", j.len() as u64);
        s.data(&j);
        s.end(&"0".repeat(32));
        assert_eq!(walk(&root), vec!["18/1/1.png".to_string()]);
        assert_eq!(s.lines[0], RxLine::Ok { rel: "18/1/1.png".into(), md5: md5.clone() });
        assert_eq!(s.lines[1], RxLine::Bad { rel: "18/1/2.png".into(), reason: "incomplete".into() });
        assert!(matches!(&s.lines[2], RxLine::Mismatch { rel, .. } if rel == "18/1/3.png"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn sender_frames_parse_in_any_chunking() {
        let mut wire = b"F\t5\t18/1/1.png\nhelloM\tabc\nR\t18/1/2.png\thtml\nV\t18/1/3.png\nF\t3\tx.tif\nxyzX\tshrank\nE\t{}\n".to_vec();
        for step in [1usize, 2, 7, wire.len()] {
            let mut f = Frames::default();
            let mut items = Vec::new();
            for c in wire.chunks(step) {
                f.feed(c, &mut items).unwrap();
            }
            let mut data = Vec::new();
            let mut kinds = Vec::new();
            for it in items {
                match it {
                    Item::Data(d) => data.extend(d),
                    Item::Begin { rel, size } => kinds.push(format!("B {rel} {size}")),
                    Item::End { md5 } => kinds.push(format!("E {md5:?}")),
                    Item::Refused { rel, reason } => kinds.push(format!("R {rel} {reason}")),
                    Item::Vanished => kinds.push("V".into()),
                }
            }
            assert!(f.ended);
            assert_eq!(data, b"helloxyz");
            assert_eq!(kinds, vec!["B 18/1/1.png 5", "E Some(\"abc\")", "R 18/1/2.png html", "V", "B x.tif 3", "E None"]);
        }
        wire.truncate(9);
        let mut f = Frames::default();
        f.feed(&wire, &mut Vec::new()).unwrap();
        assert!(!f.ended);
    }

    #[test]
    fn unsafe_paths_are_refused() {
        let mut t = TarWriterFs::new(std::env::temp_dir().join("never_written"));
        let mut s = tar_header("../evil.png", 1).to_vec();
        s.extend_from_slice(&[1u8; 512]);
        assert!(t.feed(&s).is_err());
    }

    #[test]
    fn headers_read_back_by_system_tar() {
        let dir = std::env::temp_dir().join(format!("tarhdr_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut t = tar_header("18/5/6.png", 3).to_vec();
        t.extend_from_slice(b"abc");
        t.resize(t.len() + pad(3) + 1024, 0);
        std::fs::write(dir.join("x.tar"), &t).unwrap();
        let ok = std::process::Command::new("tar").arg("-C").arg(&dir).arg("-xf").arg(dir.join("x.tar")).status();
        if let Ok(s) = ok {
            assert!(s.success());
            assert_eq!(std::fs::read(dir.join("18/5/6.png")).unwrap(), b"abc");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
