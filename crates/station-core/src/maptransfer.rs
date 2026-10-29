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

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use serde::Serialize;
use tokio::io::AsyncWriteExt;
use tokio::sync::{mpsc, watch};

use crate::error::{Error, Result};
use crate::maps;
use crate::ssh::{shell_quote, Session};

/// The board-side map script (the old station's map_index.py).
pub const MAPS_SCRIPT: &str = include_str!("../../../probe/basir_maps.py");

const BATCH: usize = 2000;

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
        ..Default::default()
    };
    report(&p);
    let started = Instant::now();
    let mut last_report = Instant::now();
    for batch in spec.files.chunks(BATCH) {
        if *cancel.borrow() {
            p.state = "cancelled".into();
            break;
        }
        let r = copy_batch(&spec.src, &spec.dst, batch, &mut cancel, &mut |n| {
            p.bytes += n;
            if last_report.elapsed().as_millis() > 400 {
                last_report = Instant::now();
                let secs = started.elapsed().as_secs_f64().max(0.001);
                p.rate_bps = p.bytes as f64 / secs;
                p.eta_s = (p.rate_bps > 0.0).then(|| p.bytes_total.saturating_sub(p.bytes) as f64 / p.rate_bps);
                report(&p);
            }
        })
        .await;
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
    if spec.fix_meta && p.files_done > 0 {
        match fix_meta(&spec.dst).await {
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
    match side {
        Side::Board { session, root } => {
            let out = session.exec(&format!("python3 - --fix-meta {}", shell_quote(root)), Some(MAPS_SCRIPT.as_bytes()), std::time::Duration::from_secs(300)).await?;
            if out.ok() {
                Ok(out.stdout_text().trim().to_string())
            } else {
                Err(Error::Other(format!("fix-meta: {}", out.stderr_text().trim())))
            }
        }
        Side::Local(root) => {
            let root = root.clone();
            tokio::task::spawn_blocking(move || {
                let idx = maps::scan_local(&root, &|_, _| {});
                let meta = maps::derive_meta(&idx).ok_or_else(|| Error::Other("no tiles".into()))?;
                let path = root.join("metadata.json");
                if path.exists() {
                    let _ = std::fs::rename(&path, root.join("metadata.json.bak"));
                }
                let tmp = root.join("metadata.json.tmp");
                std::fs::write(&tmp, serde_json::to_vec(&meta).unwrap_or_default()).map_err(|e| Error::Other(e.to_string()))?;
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
        let spec = Spec { id: "t".into(), src: Side::Local(a.clone()), dst: Side::Local(b.clone()), files: files.clone(), est_bytes: 1213, fix_meta: true };
        let p = run(spec, rx, &|_| {}).await;
        assert_eq!(p.state, "done", "{:?}", p.error);
        for f in &files[..4] {
            assert_eq!(std::fs::read(a.join(f)).unwrap(), std::fs::read(b.join(f)).unwrap(), "{f}");
        }
        let meta: serde_json::Value = serde_json::from_slice(&std::fs::read(b.join("metadata.json")).unwrap()).unwrap();
        assert_eq!(meta["maxzoom"], 18);
        let _ = std::fs::remove_dir_all(&base);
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
