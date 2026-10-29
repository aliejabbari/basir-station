//! Copying recordings and logs from a board to this computer, fast and checked.
//!
//! A copy walks the remote folders, then copies several files at once (a logger session is tens of
//! thousands of JPEGs; one at a time the round trips alone take longer than the transfer). A file
//! already here with the same size is skipped, a shorter one is resumed from where it stopped, so
//! a cable pulled halfway costs nothing but the restart. The speed can be capped, because the
//! board may be flying: on the microSD boards reads compete with BASIR's own disk I/O. At the end
//! the copy is verified: every file has the size the board reported, and every log and table
//! (images excluded) has the md5 the board computes for it.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::sync::watch;

use crate::error::{Error, Result};

#[derive(Debug, Clone)]
pub struct RemoteEntry {
    pub path: String,
    pub size: u64,
    pub is_dir: bool,
}

type Fut<'a, T> = Pin<Box<dyn std::future::Future<Output = Result<T>> + Send + 'a>>;

/// The board's side of a copy: SFTP in the app, the local disk in tests.
pub trait RemoteFs: Send + Sync {
    fn list<'a>(&'a self, dir: &'a str) -> Fut<'a, Vec<RemoteEntry>>;
    fn stat<'a>(&'a self, path: &'a str) -> Fut<'a, RemoteEntry>;
    fn open<'a>(&'a self, path: &'a str, offset: u64) -> Fut<'a, Pin<Box<dyn AsyncRead + Send>>>;
    /// md5 of each file, computed on the board. Not every side can: then the copy is checked by size only.
    fn md5s<'a>(&'a self, _paths: &'a [String]) -> Fut<'a, BTreeMap<String, String>> {
        Box::pin(async { Err(Error::Other("this source cannot compute checksums".into())) })
    }
}

/// What to leave out or keep. The presets are the three things an operator asks for.
#[derive(Debug, Clone)]
pub struct Options {
    /// Leave out subfolders with these names (e.g. `frames`, `ir`).
    pub skip_dirs: Vec<String>,
    /// Leave out files with these extensions (lower case, no dot).
    pub skip_exts: Vec<String>,
    /// If not empty, copy only files with these names (`*.bin` matches by suffix).
    pub only_names: Vec<String>,
    /// Bytes per second; 0 = no cap.
    pub max_rate: u64,
    /// Files copied at once.
    pub parallel: usize,
    /// Check sizes and checksums at the end.
    pub verify: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { skip_dirs: vec![], skip_exts: vec![], only_names: vec![], max_rate: 0, parallel: 4, verify: true }
    }
}

pub const IMAGE_EXTS: &[&str] = &["jpg", "jpeg", "png"];

/// Files a verified copy hashes: logs and tables, not the images (their sizes are checked).
const HASH_MAX_BYTES: u64 = 512 << 20;

impl Options {
    /// `all`, `no_images` (everything except the camera images) or `mohajer` (only what MOHAJER's
    /// packets and the frame tables are in).
    pub fn preset(name: &str) -> Options {
        let mut o = Options::default();
        match name {
            "no_images" => {
                o.skip_dirs = vec!["frames".into(), "ir".into()];
                o.skip_exts = IMAGE_EXTS.iter().map(|s| s.to_string()).collect();
            }
            "mohajer" => {
                o.only_names = ["serial_full.txt", "serial_full.bin", "serial_log.bin", "timestamps.txt", "frames_log.tsv", "basir_tx_sent.tsv", "config.txt", "config_used.cfg"]
                    .iter()
                    .map(|s| s.to_string())
                    .collect();
                o.skip_dirs = vec!["frames".into(), "ir".into()];
            }
            _ => {}
        }
        o
    }

    fn wants_file(&self, name: &str) -> bool {
        let lower = name.to_ascii_lowercase();
        if let Some(ext) = lower.rsplit_once('.').map(|x| x.1) {
            if self.skip_exts.iter().any(|e| e == ext) {
                return false;
            }
        }
        self.only_names.is_empty()
            || self.only_names.iter().any(|p| match p.strip_prefix('*') {
                Some(suffix) => lower.ends_with(&suffix.to_ascii_lowercase()),
                None => lower == p.to_ascii_lowercase(),
            })
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Progress {
    pub id: String,
    /// `listing`, `copying`, `verifying`, `done`, `cancelled` or `failed`
    pub state: &'static str,
    pub files_total: u64,
    pub files_done: u64,
    pub files_skipped: u64,
    pub bytes_total: u64,
    pub bytes_done: u64,
    pub current: Option<String>,
    pub rate_bps: f64,
    pub eta_s: Option<f64>,
    pub dest: String,
    pub error: Option<String>,
    /// Verification: files hashed, files to hash, and the verdict once known.
    pub verify_done: u64,
    pub verify_total: u64,
    pub verified: Option<bool>,
    pub mismatches: Vec<String>,
}

fn rel_path(root_parent: &str, path: &str) -> PathBuf {
    let r = path.strip_prefix(root_parent).unwrap_or(path).trim_start_matches('/');
    r.split('/').filter(|c| !c.is_empty() && *c != ".." && *c != ".").collect()
}

struct Job {
    remote: String,
    size: u64,
    local: PathBuf,
}

struct Shared {
    progress: Mutex<Progress>,
    queue: Mutex<VecDeque<Job>>,
    copied_now: AtomicU64,
    started: Instant,
    last_report: Mutex<Instant>,
    failed: Mutex<Option<String>>,
}

pub type Reporter = Arc<dyn Fn(&Progress) + Send + Sync>;

/// Copy `sources` (files or folders on the board) into `dest`, each under its own name.
pub async fn run(fs: Arc<dyn RemoteFs>, id: &str, sources: &[String], dest: &Path, opts: &Options, stop: watch::Receiver<bool>, report: Reporter) -> Progress {
    let mut p = Progress { id: id.to_string(), state: "listing", dest: dest.display().to_string(), ..Default::default() };
    report(&p);
    // 1. what to copy
    let mut jobs: Vec<Job> = Vec::new();
    for src in sources {
        let src = src.trim_end_matches('/');
        let parent = src.rsplit_once('/').map(|(a, _)| a).unwrap_or("");
        let top = match fs.stat(src).await {
            Ok(e) => e,
            Err(e) => return fail(p, format!("{src}: {e}"), &report),
        };
        let mut stack = vec![top];
        while let Some(e) = stack.pop() {
            if *stop.borrow() {
                p.state = "cancelled";
                report(&p);
                return p;
            }
            let name = e.path.rsplit('/').next().unwrap_or("");
            if e.is_dir {
                if e.path != src && opts.skip_dirs.iter().any(|d| d == name) {
                    continue;
                }
                match fs.list(&e.path).await {
                    Ok(children) => stack.extend(children),
                    Err(err) => return fail(p, format!("{}: {err}", e.path), &report),
                }
            } else if e.path == src || opts.wants_file(name) {
                jobs.push(Job { remote: e.path.clone(), size: e.size, local: dest.join(rel_path(parent, &e.path)) });
            }
        }
    }
    jobs.sort_by(|a, b| a.remote.cmp(&b.remote));
    p.files_total = jobs.len() as u64;
    p.bytes_total = jobs.iter().map(|j| j.size).sum();
    p.state = "copying";
    report(&p);
    let hash_list: Vec<(String, PathBuf)> = jobs
        .iter()
        .filter(|j| j.size <= HASH_MAX_BYTES && !is_image(&j.remote))
        .map(|j| (j.remote.clone(), j.local.clone()))
        .collect();
    let sizes: Vec<(PathBuf, u64)> = jobs.iter().map(|j| (j.local.clone(), j.size)).collect();

    // 2. copy, several files at once, resuming and skipping by size
    let shared = Arc::new(Shared {
        progress: Mutex::new(p.clone()),
        queue: Mutex::new(jobs.into()),
        copied_now: AtomicU64::new(0),
        started: Instant::now(),
        last_report: Mutex::new(Instant::now()),
        failed: Mutex::new(None),
    });
    let mut workers = Vec::new();
    for _ in 0..opts.parallel.clamp(1, 16) {
        let (fs, shared, report, stop, opts) = (fs.clone(), shared.clone(), report.clone(), stop.clone(), opts.clone());
        workers.push(tokio::spawn(async move { worker(fs, shared, report, stop, opts).await }));
    }
    for w in workers {
        let _ = w.await;
    }
    let mut p = shared.progress.lock().map(|g| g.clone()).unwrap_or(p);
    if let Some(e) = shared.failed.lock().ok().and_then(|g| g.clone()) {
        return fail(p, e, &report);
    }
    if *stop.borrow() {
        p.state = "cancelled";
        report(&p);
        return p;
    }

    // 3. verify: sizes of everything, checksums of logs and tables
    if opts.verify {
        p.state = "verifying";
        p.current = None;
        p.verify_total = hash_list.len() as u64;
        report(&p);
        let mut bad: Vec<String> = Vec::new();
        for (local, size) in &sizes {
            if tokio::fs::metadata(local).await.map(|m| m.len()).unwrap_or(u64::MAX) != *size {
                bad.push(local.display().to_string());
            }
        }
        if bad.is_empty() && !hash_list.is_empty() {
            for chunk in hash_list.chunks(40) {
                if *stop.borrow() {
                    p.state = "cancelled";
                    report(&p);
                    return p;
                }
                let paths: Vec<String> = chunk.iter().map(|c| c.0.clone()).collect();
                match fs.md5s(&paths).await {
                    Ok(remote) => {
                        for (rp, local) in chunk {
                            let l = md5_file(local).await;
                            match (remote.get(rp), l) {
                                (Some(r), Ok(l)) if *r == l => {}
                                _ => bad.push(local.display().to_string()),
                            }
                            p.verify_done += 1;
                        }
                    }
                    // a source that cannot hash: the sizes already agreed
                    Err(_) => {
                        p.verify_total = 0;
                        break;
                    }
                }
                report(&p);
            }
        }
        p.verified = Some(bad.is_empty());
        if !bad.is_empty() {
            p.mismatches = bad.iter().take(20).cloned().collect();
            let n = bad.len();
            return fail(p, format!("{n} files differ from the board's"), &report);
        }
    }
    p.state = "done";
    p.current = None;
    p.eta_s = Some(0.0);
    report(&p);
    p
}

fn is_image(path: &str) -> bool {
    path.rsplit_once('.').map(|x| IMAGE_EXTS.contains(&x.1.to_ascii_lowercase().as_str())).unwrap_or(false)
}

async fn md5_file(path: &Path) -> std::io::Result<String> {
    let mut f = tokio::fs::File::open(path).await?;
    let mut ctx = md5::Context::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        ctx.consume(&buf[..n]);
    }
    Ok(format!("{:x}", ctx.compute()))
}

fn note_failure(shared: &Shared, msg: String) {
    if let Ok(mut f) = shared.failed.lock() {
        f.get_or_insert(msg);
    }
}

async fn worker(fs: Arc<dyn RemoteFs>, shared: Arc<Shared>, report: Reporter, stop: watch::Receiver<bool>, opts: Options) {
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        if *stop.borrow() || shared.failed.lock().map(|f| f.is_some()).unwrap_or(true) {
            return;
        }
        let Some(job) = shared.queue.lock().ok().and_then(|mut q| q.pop_front()) else { return };
        if let Err(e) = copy_one(&*fs, &job, &shared, &report, &stop, &opts, &mut buf).await {
            note_failure(&shared, e);
            return;
        }
    }
}

fn update<F: FnOnce(&mut Progress)>(shared: &Shared, report: &Reporter, force: bool, f: F) {
    let snapshot = {
        let Ok(mut p) = shared.progress.lock() else { return };
        f(&mut p);
        let elapsed = shared.started.elapsed().as_secs_f64().max(1e-3);
        p.rate_bps = shared.copied_now.load(Ordering::Relaxed) as f64 / elapsed;
        p.eta_s = (p.rate_bps > 1.0).then(|| p.bytes_total.saturating_sub(p.bytes_done) as f64 / p.rate_bps);
        p.clone()
    };
    let due = shared.last_report.lock().map(|mut l| {
        let due = force || l.elapsed() >= Duration::from_millis(250);
        if due {
            *l = Instant::now();
        }
        due
    });
    if due.unwrap_or(false) {
        report(&snapshot);
    }
}

async fn copy_one(fs: &dyn RemoteFs, job: &Job, shared: &Shared, report: &Reporter, stop: &watch::Receiver<bool>, opts: &Options, buf: &mut [u8]) -> std::result::Result<(), String> {
    let have = tokio::fs::metadata(&job.local).await.map(|m| m.len()).unwrap_or(0);
    if have == job.size {
        update(shared, report, false, |p| {
            p.files_done += 1;
            p.files_skipped += 1;
            p.bytes_done += job.size;
        });
        return Ok(());
    }
    if let Some(dir) = job.local.parent() {
        tokio::fs::create_dir_all(dir).await.map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let offset = if have < job.size { have } else { 0 };
    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(offset == 0)
        .open(&job.local)
        .await
        .map_err(|e| format!("{}: {e}", job.local.display()))?;
    if offset > 0 {
        file.seek(std::io::SeekFrom::Start(offset)).await.map_err(|e| e.to_string())?;
    }
    let mut reader = fs.open(&job.remote, offset).await.map_err(|e| format!("{}: {e}", job.remote))?;
    update(shared, report, false, |p| {
        p.current = Some(job.remote.clone());
        p.bytes_done += offset;
    });
    let mut got = offset;
    let mut stop = stop.clone();
    loop {
        if *stop.borrow() {
            let _ = file.flush().await;
            return Ok(());
        }
        let n = tokio::select! {
            r = reader.read(buf) => r.map_err(|e| format!("{}: {e}", job.remote))?,
            _ = stop.changed() => continue,
        };
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).await.map_err(|e| format!("{}: {e}", job.local.display()))?;
        got += n as u64;
        shared.copied_now.fetch_add(n as u64, Ordering::Relaxed);
        update(shared, report, false, |p| p.bytes_done += n as u64);
        if opts.max_rate > 0 {
            let sent = shared.copied_now.load(Ordering::Relaxed) as f64;
            let ahead = sent / opts.max_rate as f64 - shared.started.elapsed().as_secs_f64();
            if ahead > 0.0 {
                tokio::time::sleep(Duration::from_secs_f64(ahead.min(1.0))).await;
            }
        }
    }
    file.flush().await.map_err(|e| e.to_string())?;
    if got != job.size {
        return Err(format!("{}: {got} of {} bytes arrived", job.remote, job.size));
    }
    update(shared, report, false, |p| p.files_done += 1);
    Ok(())
}

fn fail(mut p: Progress, msg: String, report: &Reporter) -> Progress {
    p.state = "failed";
    p.error = Some(msg);
    report(&p);
    p
}

// ─────────────────────────────── SFTP ───────────────────────────────

pub struct SftpFs {
    pub sftp: Arc<russh_sftp::client::SftpSession>,
    /// The SSH session, to ask the board for checksums.
    pub session: Option<Arc<crate::ssh::Session>>,
}

fn sftp_err(e: impl std::fmt::Display) -> Error {
    Error::Ssh(format!("sftp: {e}"))
}

impl RemoteFs for SftpFs {
    fn list<'a>(&'a self, dir: &'a str) -> Fut<'a, Vec<RemoteEntry>> {
        Box::pin(async move {
            let rd = self.sftp.read_dir(dir).await.map_err(sftp_err)?;
            Ok(rd
                .filter(|e| e.file_name() != "." && e.file_name() != "..")
                .map(|e| {
                    let m = e.metadata();
                    RemoteEntry { path: format!("{dir}/{}", e.file_name()), size: m.size.unwrap_or(0), is_dir: m.is_dir() }
                })
                .collect())
        })
    }
    fn stat<'a>(&'a self, path: &'a str) -> Fut<'a, RemoteEntry> {
        Box::pin(async move {
            let m = self.sftp.metadata(path).await.map_err(sftp_err)?;
            Ok(RemoteEntry { path: path.to_string(), size: m.size.unwrap_or(0), is_dir: m.is_dir() })
        })
    }
    fn open<'a>(&'a self, path: &'a str, offset: u64) -> Fut<'a, Pin<Box<dyn AsyncRead + Send>>> {
        Box::pin(async move {
            let mut f = self.sftp.open(path).await.map_err(sftp_err)?;
            if offset > 0 {
                f.seek(std::io::SeekFrom::Start(offset)).await.map_err(sftp_err)?;
            }
            Ok(Box::pin(f) as Pin<Box<dyn AsyncRead + Send>>)
        })
    }
    fn md5s<'a>(&'a self, paths: &'a [String]) -> Fut<'a, BTreeMap<String, String>> {
        Box::pin(async move {
            let session = self.session.as_ref().ok_or_else(|| Error::Other("no shell to hash with".into()))?;
            let args: Vec<String> = paths.iter().map(|p| crate::ssh::shell_quote(p)).collect();
            let cmd = format!(
                "if command -v ionice >/dev/null 2>&1; then exec nice -n 10 ionice -c 3 md5sum -- {a}; else exec nice -n 10 md5sum -- {a}; fi",
                a = args.join(" ")
            );
            let out = session.exec(&cmd, None, Duration::from_secs(900)).await?;
            let mut m = BTreeMap::new();
            for line in out.stdout_text().lines() {
                if let Some((h, p)) = line.split_once("  ") {
                    m.insert(p.to_string(), h.to_string());
                }
            }
            Ok(m)
        })
    }
}

// ─────────────────────────────── local (tests, mounted cards) ───────────────────────────────

/// The local disk as a "board", for tests and for copying from a mounted card.
pub struct LocalFs;

impl RemoteFs for LocalFs {
    fn list<'a>(&'a self, dir: &'a str) -> Fut<'a, Vec<RemoteEntry>> {
        Box::pin(async move {
            let mut out = Vec::new();
            let mut rd = tokio::fs::read_dir(dir).await?;
            while let Some(e) = rd.next_entry().await? {
                let m = e.metadata().await?;
                out.push(RemoteEntry { path: format!("{dir}/{}", e.file_name().to_string_lossy()), size: m.len(), is_dir: m.is_dir() });
            }
            Ok(out)
        })
    }
    fn stat<'a>(&'a self, path: &'a str) -> Fut<'a, RemoteEntry> {
        Box::pin(async move {
            let m = tokio::fs::metadata(path).await?;
            Ok(RemoteEntry { path: path.to_string(), size: m.len(), is_dir: m.is_dir() })
        })
    }
    fn open<'a>(&'a self, path: &'a str, offset: u64) -> Fut<'a, Pin<Box<dyn AsyncRead + Send>>> {
        Box::pin(async move {
            let mut f = tokio::fs::File::open(path).await?;
            f.seek(std::io::SeekFrom::Start(offset)).await?;
            Ok(Box::pin(f) as Pin<Box<dyn AsyncRead + Send>>)
        })
    }
    fn md5s<'a>(&'a self, paths: &'a [String]) -> Fut<'a, BTreeMap<String, String>> {
        Box::pin(async move {
            let mut m = BTreeMap::new();
            for p in paths {
                m.insert(p.clone(), md5_file(Path::new(p)).await?);
            }
            Ok(m)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("station-dl-{tag}-{}-{}", std::process::id(), crate::fleet::new_id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn quiet() -> Reporter {
        Arc::new(|_| {})
    }

    fn fs() -> Arc<dyn RemoteFs> {
        Arc::new(LocalFs)
    }

    /// A logger-session-like folder: tables, raw logs and many images.
    fn session(root: &Path, images: usize) -> PathBuf {
        let d = root.join("15_2023-11-21_20-57-20");
        std::fs::create_dir_all(d.join("ir")).unwrap();
        std::fs::write(d.join("timestamps.txt"), vec![b't'; 5000]).unwrap();
        std::fs::write(d.join("serial_full.txt"), vec![b's'; 70_000]).unwrap();
        std::fs::write(d.join("serial_full.bin"), vec![b'b'; 9000]).unwrap();
        std::fs::write(d.join("serial_log.bin"), vec![b'l'; 900]).unwrap();
        std::fs::write(d.join("config.txt"), "x=1\n").unwrap();
        for i in 0..images {
            std::fs::write(d.join(format!("frame_{i:06}.jpg")), vec![(i % 251) as u8; 300 + i % 17]).unwrap();
        }
        std::fs::write(d.join("ir").join("frame_000001.jpg"), b"ir").unwrap();
        d
    }

    // the local stand-in for the board uses Unix paths, as SFTP does
    #[cfg(unix)]
    #[tokio::test]
    async fn copies_resumes_and_skips() {
        let src = tmp("src");
        let run_dir = src.join("run_20260907_101912_161");
        std::fs::create_dir_all(run_dir.join("frames")).unwrap();
        std::fs::write(run_dir.join("basir.log"), vec![b'a'; 300_000]).unwrap();
        std::fs::write(run_dir.join("basir_tx_sent.tsv"), vec![b'b'; 1000]).unwrap();
        std::fs::write(run_dir.join("frames").join("frame_1.jpg"), vec![b'c'; 50]).unwrap();
        let dest = tmp("dest");
        let (_tx, rx) = watch::channel(false);
        let sources = vec![run_dir.display().to_string()];
        let opts = Options { skip_dirs: vec!["frames".into()], ..Options::default() };
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s2 = seen.clone();
        let rep: Reporter = Arc::new(move |p| s2.lock().unwrap().push(p.state));
        let p = run(fs(), "d1", &sources, &dest, &opts, rx.clone(), rep).await;
        assert_eq!(p.state, "done", "{:?}", p.error);
        assert_eq!(p.files_total, 2, "frames/ is left out");
        let got = dest.join("run_20260907_101912_161");
        assert_eq!(std::fs::read(got.join("basir.log")).unwrap().len(), 300_000);
        assert!(!got.join("frames").exists());
        assert_eq!(seen.lock().unwrap().first(), Some(&"listing"));
        assert_eq!(p.verified, Some(true));
        // a half-copied file resumes; a complete one is skipped
        let f = std::fs::OpenOptions::new().write(true).open(got.join("basir.log")).unwrap();
        f.set_len(120_000).unwrap();
        let p = run(fs(), "d2", &sources, &dest, &opts, rx.clone(), quiet()).await;
        assert_eq!(p.state, "done");
        assert_eq!(p.files_skipped, 1);
        assert_eq!(std::fs::read(got.join("basir.log")).unwrap(), vec![b'a'; 300_000]);
        // with frames
        let p = run(fs(), "d3", &sources, &dest, &Options::default(), rx, quiet()).await;
        assert_eq!(p.files_total, 3);
        assert!(got.join("frames").join("frame_1.jpg").exists());
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dest);
    }

    // the local stand-in for the board uses Unix paths, as SFTP does
    #[cfg(unix)]
    #[tokio::test]
    async fn presets_choose_what_is_copied() {
        let src = tmp("psrc");
        let d = session(&src, 40);
        let (_tx, rx) = watch::channel(false);
        let sources = vec![d.display().to_string()];
        let count = |dest: &Path| walk(dest);
        fn walk(p: &Path) -> Vec<String> {
            let mut v = Vec::new();
            for e in std::fs::read_dir(p).unwrap() {
                let e = e.unwrap();
                if e.path().is_dir() {
                    v.extend(walk(&e.path()));
                } else {
                    v.push(e.file_name().to_string_lossy().into_owned());
                }
            }
            v.sort();
            v
        }
        let all = tmp("pall");
        let p = run(fs(), "a", &sources, &all, &Options::preset("all"), rx.clone(), quiet()).await;
        assert_eq!((p.state, p.files_total), ("done", 5 + 40 + 1));
        let noimg = tmp("pnoimg");
        let p = run(fs(), "b", &sources, &noimg, &Options::preset("no_images"), rx.clone(), quiet()).await;
        assert_eq!((p.state, p.files_total), ("done", 5));
        assert!(count(&noimg).iter().all(|n| !n.ends_with(".jpg")));
        // only what MOHAJER's packets are in: the raw logs and the frame table, nothing else
        let moh = tmp("pmoh");
        let p = run(fs(), "c", &sources, &moh, &Options::preset("mohajer"), rx, quiet()).await;
        assert_eq!(p.state, "done");
        assert_eq!(count(&moh), vec!["config.txt", "serial_full.bin", "serial_full.txt", "serial_log.bin", "timestamps.txt"]);
        for x in [&src, &all, &noimg, &moh] {
            let _ = std::fs::remove_dir_all(x);
        }
    }

    // the local stand-in for the board uses Unix paths, as SFTP does
    #[cfg(unix)]
    #[tokio::test]
    async fn many_small_files_in_parallel_arrive_whole() {
        let src = tmp("par");
        let d = session(&src, 600);
        let dest = tmp("pard");
        let (_tx, rx) = watch::channel(false);
        let opts = Options { parallel: 8, ..Options::default() };
        let p = run(fs(), "p", &[d.display().to_string()], &dest, &opts, rx, quiet()).await;
        assert_eq!(p.state, "done", "{:?}", p.error);
        assert_eq!(p.files_done, p.files_total);
        assert_eq!(p.bytes_done, p.bytes_total);
        for i in [0usize, 1, 299, 599] {
            let name = format!("frame_{i:06}.jpg");
            assert_eq!(std::fs::read(dest.join("15_2023-11-21_20-57-20").join(&name)).unwrap(), std::fs::read(d.join(&name)).unwrap(), "{name}");
        }
        assert_eq!(p.verified, Some(true));
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dest);
    }

    /// A board whose files change between the copy and the check: the verification must say so.
    struct Liar;
    impl RemoteFs for Liar {
        fn list<'a>(&'a self, d: &'a str) -> Fut<'a, Vec<RemoteEntry>> {
            LocalFs.list(d)
        }
        fn stat<'a>(&'a self, p: &'a str) -> Fut<'a, RemoteEntry> {
            LocalFs.stat(p)
        }
        fn open<'a>(&'a self, p: &'a str, o: u64) -> Fut<'a, Pin<Box<dyn AsyncRead + Send>>> {
            LocalFs.open(p, o)
        }
        fn md5s<'a>(&'a self, paths: &'a [String]) -> Fut<'a, BTreeMap<String, String>> {
            Box::pin(async move { Ok(paths.iter().map(|p| (p.clone(), "0".repeat(32))).collect()) })
        }
    }

    #[tokio::test]
    async fn verification_catches_a_differing_file() {
        let src = tmp("vsrc");
        let d = session(&src, 3);
        let dest = tmp("vdest");
        let (_tx, rx) = watch::channel(false);
        let p = run(Arc::new(Liar), "v", &[d.display().to_string()], &dest, &Options::default(), rx, quiet()).await;
        assert_eq!(p.state, "failed");
        assert_eq!(p.verified, Some(false));
        assert!(!p.mismatches.is_empty() && p.error.unwrap().contains("differ"));
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dest);
    }

    #[tokio::test]
    async fn cancel_stops_it() {
        let src = tmp("csrc");
        std::fs::write(src.join("big.bin"), vec![0u8; 4_000_000]).unwrap();
        let dest = tmp("cdest");
        let (tx, rx) = watch::channel(false);
        tx.send(true).unwrap();
        let opts = Options { max_rate: 1_000_000, ..Options::default() };
        let p = run(fs(), "c", &[src.join("big.bin").display().to_string()], &dest, &opts, rx, quiet()).await;
        assert_eq!(p.state, "cancelled");
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dest);
    }
}
