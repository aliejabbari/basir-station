//! Setting up a freshly flashed board, the work over SSH: the camera's GStreamer plugins from the
//! Station's board tools, a portable CMake in ~/tools, the chosen BASIR commit built on the board next to
//! the running build, the switch to it with the service logs made first, a real camera capture, the
//! folders a restore left as root's and the copies it set aside.
//!
//! Each piece is a plan the operator reads (`plan_*`) and a job that carries it out (`run_*`), reporting
//! `rootjob::JobProgress` the way the flash does (`== step N/M: code` lines, the last lines of output).
//! Root work goes through `Sudo` (a password on stdin, never kept); `Sudo::AsUser` runs it as the login
//! user, for the tests. The build itself runs on the board in the background (`basir_provision.py build`),
//! so a dropped link or a closed laptop does not stop it; the job follows its log and picks it up again.

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;

use crate::actions::{line_diff, DiffLine};
use crate::board_tools::{self, Store, ToolFile};
use crate::error::{Error, Result};
use crate::gitsrc::{self, CommitInfo};
use crate::provision::{self, note, CameraFacts, CacheValue, DebCheck, KeyDiff, Leftover, Note, NotOwned};
use crate::rootjob::{self, JobProgress};
use crate::ssh::{shell_quote, Session};

/// Where the Station keeps its scripts and job logs on a board (under the login user's home).
pub const REMOTE_DIR: &str = ".basir_station";

/// A fresh session to the board for each call (a long job outlives a reconnect).
pub type Sessions = Arc<dyn Fn() -> BoxFuture<'static, Result<Arc<Session>>> + Send + Sync>;
pub type Report = Arc<dyn Fn(&JobProgress) + Send + Sync>;

pub fn fixed_session(s: Arc<Session>) -> Sessions {
    Arc::new(move || {
        let s = s.clone();
        Box::pin(async move { Ok(s) })
    })
}

/// How root commands run.
#[derive(Clone)]
pub enum Sudo {
    /// `sudo -S` with this password on stdin.
    Password(String),
    /// Tests: as the login user.
    AsUser,
}

impl Sudo {
    pub fn as_user(&self) -> bool {
        matches!(self, Sudo::AsUser)
    }

    /// Run `cmd` as root (a shell command line). Its stdout.
    pub async fn run(&self, s: &Session, cmd: &str, timeout: Duration) -> Result<String> {
        let out = match self {
            Sudo::Password(pw) => s.exec(&format!("sudo -S -p '' -- sh -c {}", shell_quote(cmd)), Some(format!("{pw}\n").as_bytes()), timeout).await?,
            Sudo::AsUser => s.exec(&format!("sh -c {}", shell_quote(cmd)), None, timeout).await?,
        };
        if out.ok() {
            return Ok(out.stdout_text());
        }
        let err = out.stderr_text();
        if err.contains("incorrect password") || err.contains("Sorry, try again") || err.contains("a password is required") || err.contains("no password was provided") {
            return Err(Error::SudoRejected);
        }
        Err(Error::Other(format!("{}: {}", short_cmd(cmd), err.trim().chars().rev().take(600).collect::<String>().chars().rev().collect::<String>())))
    }

    /// sudo accepts the password (before anything is changed).
    pub async fn check(&self, s: &Session) -> Result<()> {
        if let Sudo::Password(pw) = self {
            let t = s.exec("sudo -S -p '' true", Some(format!("{pw}\n").as_bytes()), Duration::from_secs(20)).await?;
            if !t.ok() {
                return Err(Error::SudoRejected);
            }
        }
        Ok(())
    }
}

fn short_cmd(c: &str) -> String {
    c.split_whitespace().take(3).collect::<Vec<_>>().join(" ")
}

/// Only plain absolute paths go into a command line.
pub fn plain(p: &str) -> Result<&str> {
    crate::restore::plain_path(p)
}

async fn home_of(s: &Session) -> Result<String> {
    let h = s.exec("printf %s \"$HOME\"", None, Duration::from_secs(10)).await?.stdout_text();
    if !h.starts_with('/') {
        return Err(Error::Other("the board's $HOME is unknown".into()));
    }
    Ok(h.trim_end_matches('/').to_string())
}

/// The board script, installed once in `~/.basir_station/` (rewritten when it changed). Its path.
pub async fn ensure_script(s: &Session) -> Result<String> {
    let home = home_of(s).await?;
    let path = format!("{home}/{REMOTE_DIR}/basir_provision.py");
    let md5 = format!("{:x}", md5::compute(provision::SCRIPT));
    let q = shell_quote(&path);
    let cmd = format!("p={q}; if [ \"$(md5sum < \"$p\" 2>/dev/null | cut -d' ' -f1)\" != {md5} ]; then mkdir -p \"$(dirname \"$p\")\" && cat > \"$p.tmp\" && mv -f \"$p.tmp\" \"$p\"; else cat > /dev/null; fi");
    let o = s.exec(&cmd, Some(provision::SCRIPT.as_bytes()), Duration::from_secs(30)).await?;
    if !o.ok() {
        return Err(Error::Other(format!("basir_provision.py: {}", o.stderr_text().trim())));
    }
    Ok(path)
}

/// One call of the board script; its JSON answer.
pub async fn script(s: &Session, path: &str, args: &str, stdin: Option<&[u8]>, timeout: Duration) -> Result<Value> {
    let o = s.exec(&format!("python3 -I -B {} {args}", shell_quote(path)), stdin, timeout).await?;
    serde_json::from_slice::<Value>(&o.stdout).map_err(|_| Error::Other(format!("basir_provision.py {}: {}", args.split_whitespace().next().unwrap_or(""), o.stderr_text().trim())))
}

fn sha256_cmd(remote: &str) -> String {
    format!("sha256sum {} 2>/dev/null | cut -d' ' -f1", shell_quote(remote))
}

/// Send a file from this computer to the board (`.part` first, its SHA-256 checked there, then renamed).
/// Nothing is sent when the board has it already. `tick(sent, total)` follows the upload.
pub async fn upload(s: &Session, local: &Path, remote: &str, sha256: &str, tick: &mut (dyn FnMut(u64, u64) + Send)) -> Result<bool> {
    plain(remote)?;
    let rq = shell_quote(remote);
    let have = s.exec(&sha256_cmd(remote), None, Duration::from_secs(600)).await?.stdout_text();
    if have.trim() == sha256 {
        return Ok(false);
    }
    let part = format!("{remote}.part");
    let pq = shell_quote(&part);
    let mk = s.exec(&format!("mkdir -p \"$(dirname {rq})\""), None, Duration::from_secs(20)).await?;
    if !mk.ok() {
        return Err(Error::Other(mk.stderr_text()));
    }
    let total = std::fs::metadata(local).map_err(|e| Error::Other(format!("{}: {e}", local.display())))?.len();
    let mut proc = s.spawn(&format!("cat > {pq}")).await?;
    let mut w = proc.stdin();
    let mut f = std::fs::File::open(local).map_err(|e| Error::Other(e.to_string()))?;
    f.seek(SeekFrom::Start(0)).map_err(|e| Error::Other(e.to_string()))?;
    let mut buf = vec![0u8; 1 << 20];
    let mut sent = 0u64;
    let mut last = Instant::now();
    loop {
        let n = f.read(&mut buf).map_err(|e| Error::Other(e.to_string()))?;
        if n == 0 {
            break;
        }
        w.write_all(&buf[..n]).await.map_err(|e| Error::Ssh(e.to_string()))?;
        sent += n as u64;
        if last.elapsed() > Duration::from_millis(500) {
            last = Instant::now();
            tick(sent, total);
        }
    }
    w.flush().await.map_err(|e| Error::Ssh(e.to_string()))?;
    drop(w);
    proc.close_stdin().await?;
    if proc.finish().await != Some(0) {
        return Err(Error::Other(format!("upload: {}", proc.stderr_text())));
    }
    tick(sent, total);
    let got = s.exec(&sha256_cmd(&part), None, Duration::from_secs(600)).await?.stdout_text();
    if got.trim() != sha256 {
        let _ = s.exec(&format!("rm -f {pq}"), None, Duration::from_secs(20)).await;
        return Err(Error::Coded("tools.upload_damaged", format!("{}:{}:{sha256}", local.display(), got.trim())));
    }
    let mv = s.exec(&format!("mv -f {pq} {rq}"), None, Duration::from_secs(20)).await?;
    if !mv.ok() {
        return Err(Error::Other(mv.stderr_text()));
    }
    Ok(true)
}

/// One line in the board's record of what the Station did (beside the builds, else in the home folder).
pub async fn audit(s: &Session, home: &str, what: &str, ok: bool, detail: &str) {
    let who = format!("station@{}", std::env::var("HOSTNAME").or_else(|_| std::env::var("COMPUTERNAME")).unwrap_or_else(|_| "pc".into()));
    let line = format!("{who} {what} {} {}", if ok { "ok" } else { "FAILED" }, detail.replace('\n', " "));
    let moj = format!("{home}/Desktop/moj");
    let cmd = format!(
        "f={}/basir_station_audit.log; [ -d {} ] || f={}/basir_station_audit.log; printf '%s %s\\n' \"$(date '+%Y%m%d-%H%M%S')\" {} >> \"$f\"",
        shell_quote(&moj),
        shell_quote(&moj),
        shell_quote(home),
        shell_quote(&line)
    );
    let _ = s.exec(&cmd, None, Duration::from_secs(20)).await;
}

/// A job's progress, reported on every change.
pub struct Job {
    pub p: JobProgress,
    steps: Vec<String>,
    report: Report,
    compiling: bool,
}

impl Job {
    pub fn new(id: &str, kind: &str, steps: &[&str], report: Report) -> Job {
        let p = JobProgress { id: id.into(), kind: kind.into(), state: "running".into(), total: steps.len() as u32, started_unix: crate::probe::now_unix(), ..Default::default() };
        let j = Job { p, steps: steps.iter().map(|s| s.to_string()).collect(), report, compiling: false };
        (j.report)(&j.p);
        j
    }

    pub fn line(&mut self, l: &str) {
        if rootjob::apply_line(&mut self.p, l) {
            if let Some((_, _, label)) = crate::flash::parse_progress(l) {
                self.compiling = label == "compile";
            } else if self.compiling {
                if let Some(pct) = make_percent(l) {
                    self.p.sub = Some(f64::from(pct) / 100.0);
                }
            }
            (self.report)(&self.p);
        }
    }

    pub fn step(&mut self, code: &str) {
        let n = self.steps.iter().position(|s| s == code).map(|i| i + 1).unwrap_or(self.p.step as usize + 1);
        self.line(&format!("== step {n}/{}: {code}", self.steps.len()));
    }

    pub fn sub(&mut self, f: f64) {
        self.p.sub = Some(f.clamp(0.0, 1.0));
        (self.report)(&self.p);
    }

    pub fn finish(mut self, r: Result<()>) -> JobProgress {
        match r {
            Ok(()) => {
                self.p.sub = None;
                self.line("== done");
                self.p.state = "done".into();
            }
            Err(e) => {
                let msg = match &e {
                    Error::SudoRejected => "sudo.rejected".to_string(),
                    Error::Coded(c, m) => format!("{c}:{m}"),
                    e => e.to_string(),
                };
                if self.p.state != "failed" {
                    self.line(&format!("ERROR: {msg}"));
                    self.line(&format!("== failed at step {}/{}: {msg}", self.p.step, self.p.total));
                }
                self.p.state = "failed".into();
                self.p.error = Some(msg);
            }
        }
        self.p.ended_unix = Some(crate::probe::now_unix());
        (self.report)(&self.p);
        self.p
    }
}

/// make's `[ 45%] Building ...`.
pub fn make_percent(l: &str) -> Option<u32> {
    let t = l.trim_start();
    let rest = t.strip_prefix('[')?;
    let (n, _) = rest.split_once("%]")?;
    n.trim().parse().ok().filter(|v| *v <= 100)
}

// ─────────────────────────── the camera's software ───────────────────────────

/// What the board's camera software is, and the package this Station has for it.
#[derive(Debug, Clone, Serialize)]
pub struct CameraSoftware {
    pub facts: CameraFacts,
    pub ok: bool,
    pub deb: Option<ToolFile>,
    pub no_deb: Option<board_tools::NoMatch>,
}

pub async fn camera_software(s: &Session, store: &Store) -> Result<CameraSoftware> {
    let sp = ensure_script(s).await?;
    let v = script(s, &sp, "camera", None, Duration::from_secs(180)).await?;
    let facts: CameraFacts = serde_json::from_value(v).map_err(|e| Error::Other(format!("camera facts: {e}")))?;
    let (deb, no_deb) = match facts.l4t.as_deref() {
        Some(l4t) => {
            let st = store.clone();
            let l = l4t.to_string();
            match tokio::task::spawn_blocking(move || st.gstreamer_for(&l)).await.map_err(|e| Error::Other(e.to_string()))? {
                Ok(d) => (Some(d), None),
                Err(m) => (None, Some(m)),
            }
        }
        None => (None, Some(board_tools::NoMatch { kind: board_tools::Kind::Gstreamer, want: None, have: vec![] })),
    };
    Ok(CameraSoftware { ok: facts.plugins_ok(), facts, deb, no_deb })
}

#[derive(Debug, Clone, Serialize)]
pub struct CameraPlan {
    pub id: String,
    pub key: String,
    pub facts: CameraFacts,
    pub deb: ToolFile,
    /// Where the package was put on the board (checked there by its SHA-256).
    pub remote: String,
    pub check: DebCheck,
    /// The package is installed already at this version: only the checks and the restarts run.
    pub installed: bool,
    /// BASIR's service is restarted afterwards (it reads the GStreamer registry only when it starts).
    pub restart_hil: bool,
    pub steps: Vec<String>,
    pub commands: Vec<String>,
    pub notes: Vec<Note>,
    /// Anything here stops the plan from running.
    pub problems: Vec<Note>,
}

pub const CAMERA_STEPS: &[&str] = &["install", "elements", "nvargus", "restart_basir", "verify"];

/// The plan for the camera's plugins: the package matched to the board's L4T, sent to the board, its
/// Depends checked against what the board has.
pub async fn plan_camera(s: &Session, store: &Store, key: &str, restart_hil: bool) -> Result<CameraPlan> {
    let cs = camera_software(s, store).await?;
    let l4t = cs.facts.l4t.clone().unwrap_or_default();
    let deb = cs.deb.clone().ok_or_else(|| {
        let have = cs.no_deb.as_ref().map(|m| m.have.join(", ")).unwrap_or_default();
        Error::Coded("tools.no_deb_for_l4t", format!("{}:{}", if l4t.is_empty() { "?" } else { &l4t }, if have.is_empty() { "-" } else { &have }))
    })?;
    let home = home_of(s).await?;
    let remote = format!("{home}/{REMOTE_DIR}/tools/{}", deb.name);
    let sha = deb.sha256.clone();
    upload(s, &deb.path, &remote, &sha, &mut |_, _| {}).await?;
    let sp = ensure_script(s).await?;
    let v = script(s, &sp, &format!("debcheck {}", shell_quote(&remote)), None, Duration::from_secs(300)).await?;
    let check: DebCheck = serde_json::from_value(v).map_err(|e| Error::Other(format!("debcheck: {e}")))?;
    let mut problems = Vec::new();
    let mut notes = Vec::new();
    if let Some(e) = &check.error {
        problems.push(note("camsw.deb_unreadable", json!({"error": e})));
    }
    if !check.missing.is_empty() {
        problems.push(note("camsw.depends_missing", json!({"missing": check.missing})));
    }
    if !check.arch_ok {
        problems.push(note("camsw.arch", json!({"deb": check.arch, "board": check.board_arch})));
    }
    if !deb.verified {
        notes.push(note("camsw.unverified", json!({"name": deb.name, "sha256": deb.sha256})));
    }
    let installed = check.installed.is_some() && check.installed == check.version;
    if installed {
        notes.push(note("camsw.already", json!({"version": check.version})));
    }
    notes.push(note("camsw.match", json!({"l4t": l4t, "version": check.version, "deps": check.depends.len()})));
    let mut commands = vec![];
    if !installed {
        commands.push(format!("sudo dpkg -i {remote}"));
    }
    commands.push("gst-inspect-1.0 nvarguscamerasrc && gst-inspect-1.0 nvvidconv".into());
    commands.push("sudo systemctl restart nvargus-daemon".into());
    if restart_hil {
        commands.push("sudo systemctl restart basir-hil".into());
    }
    Ok(CameraPlan {
        id: crate::fleet::new_id(),
        key: key.into(),
        facts: cs.facts,
        deb,
        remote,
        check,
        installed,
        restart_hil,
        steps: CAMERA_STEPS.iter().map(|s| s.to_string()).collect(),
        commands,
        notes,
        problems,
    })
}

/// Install the plugins as planned, check the elements, restart Argus and BASIR, check again.
pub async fn run_camera(sessions: Sessions, plan: CameraPlan, sudo: Sudo, report: Report) -> JobProgress {
    let mut job = Job::new(&plan.id, "camera_software", CAMERA_STEPS, report);
    let r = camera_job(&sessions, &plan, &sudo, &mut job).await;
    if let Ok(s) = sessions().await {
        if let Ok(home) = home_of(&s).await {
            audit(&s, &home, &format!("{{\"kind\":\"install_camera_plugins\",\"package\":\"{}\"}}", plan.deb.name), r.is_ok(), r.as_ref().err().map(|e| e.to_string()).as_deref().unwrap_or("")).await;
        }
    }
    job.finish(r)
}

async fn camera_job(sessions: &Sessions, plan: &CameraPlan, sudo: &Sudo, job: &mut Job) -> Result<()> {
    if !plan.problems.is_empty() {
        return Err(Error::Coded("plan.blocked", plan.problems.iter().map(|p| p.code.clone()).collect::<Vec<_>>().join(",")));
    }
    let s = sessions().await?;
    sudo.check(&s).await?;
    job.step("install");
    if plan.installed {
        job.line(&format!("  {} {} is installed already", plan.check.package.clone().unwrap_or_default(), plan.check.version.clone().unwrap_or_default()));
    } else {
        let rq = shell_quote(plain(&plan.remote)?);
        let have = s.exec(&sha256_cmd(&plan.remote), None, Duration::from_secs(120)).await?.stdout_text();
        if have.trim() != plan.deb.sha256 {
            return Err(Error::Coded("tools.upload_damaged", format!("{}:{}:{}", plan.deb.name, have.trim(), plan.deb.sha256)));
        }
        let out = sudo.run(&s, &format!("dpkg -i {rq} 2>&1"), Duration::from_secs(600)).await?;
        for l in out.lines().rev().take(8).collect::<Vec<_>>().into_iter().rev() {
            job.line(&format!("  {l}"));
        }
    }
    job.step("elements");
    let sp = ensure_script(&s).await?;
    let facts: CameraFacts = serde_json::from_value(script(&s, &sp, "camera", None, Duration::from_secs(180)).await?).unwrap_or_default();
    for (el, ok) in &facts.elements {
        job.line(&format!("  gst-inspect-1.0 {el}: {}", if *ok { "found" } else { "NOT FOUND" }));
    }
    if !facts.plugins_ok() {
        return Err(Error::Coded("camsw.elements_missing", facts.elements.iter().filter(|(_, v)| !**v).map(|(k, _)| k.clone()).collect::<Vec<_>>().join(",")));
    }
    job.step("nvargus");
    sudo.run(&s, "systemctl restart nvargus-daemon.service", Duration::from_secs(90)).await?;
    job.line("  nvargus-daemon restarted");
    job.step("restart_basir");
    if plan.restart_hil {
        // BASIR loads the GStreamer registry when it starts: a running one never sees the new plugins
        sudo.run(&s, "systemctl restart --no-block basir-hil.service", Duration::from_secs(60)).await?;
        job.line("  basir-hil restarted (it reads the GStreamer plugins only when it starts)");
    } else {
        job.line("  basir-hil is not running here; nothing to restart");
    }
    job.step("verify");
    let mut active = String::new();
    for _ in 0..15 {
        let o = s.exec("systemctl is-active nvargus-daemon.service", None, Duration::from_secs(20)).await?;
        active = o.stdout_text().trim().to_string();
        if active == "active" {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    job.line(&format!("  nvargus-daemon: {active}"));
    if active != "active" && !sudo.as_user() {
        return Err(Error::Coded("camsw.nvargus_down", active));
    }
    Ok(())
}

// ─────────────────────────── a real capture ───────────────────────────

#[derive(Debug, Clone, Serialize, Default)]
pub struct Capture {
    pub ok: bool,
    pub error: Option<String>,
    pub bytes: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// The frame, for the wizard to show.
    pub jpeg_b64: Option<String>,
    /// The units that held the camera and were stopped for the capture (started again after it).
    pub stopped: Vec<String>,
}

/// The size in a JPEG's SOF header.
pub fn jpeg_size(b: &[u8]) -> Option<(u32, u32)> {
    if !b.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    let mut i = 2;
    while i + 9 < b.len() {
        if b[i] != 0xff {
            i += 1;
            continue;
        }
        let m = b[i + 1];
        let len = usize::from(b[i + 2]) << 8 | usize::from(b[i + 3]);
        if (0xc0..=0xcf).contains(&m) && m != 0xc4 && m != 0xc8 && m != 0xcc {
            let h = u32::from(b[i + 5]) << 8 | u32::from(b[i + 6]);
            let w = u32::from(b[i + 7]) << 8 | u32::from(b[i + 8]);
            return Some((w, h));
        }
        i += 2 + len;
    }
    None
}

fn b64(s: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(s.len().div_ceil(3) * 4);
    for c in s.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18 & 63) as usize] as char);
        out.push(T[(n >> 12 & 63) as usize] as char);
        out.push(if c.len() > 1 { T[(n >> 6 & 63) as usize] as char } else { '=' });
        out.push(if c.len() > 2 { T[(n & 63) as usize] as char } else { '=' });
    }
    out
}

/// One frame from the camera through BASIR's own pipeline (nvarguscamerasrc, nvvidconv): what holds the
/// camera (basir-hil, camera_logger) is stopped for it and started again however the capture ends.
pub async fn capture(s: &Session, user: &str, holders: &[String], sudo: &Sudo) -> Result<Capture> {
    if !user.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) {
        return Err(Error::Other(format!("odd user {user}")));
    }
    let units: Vec<&String> = holders.iter().filter(|u| u.bytes().all(|b| b.is_ascii_alphanumeric() || b"@._-".contains(&b))).collect();
    let sp = ensure_script(s).await?;
    let home = home_of(s).await?;
    let out = format!("{home}/{REMOTE_DIR}/capture.jpg");
    let list = units.iter().map(|u| u.as_str()).collect::<Vec<_>>().join(" ");
    let py = format!("python3 -I -B {} capture {}", shell_quote(&sp), shell_quote(&out));
    let as_user = if sudo.as_user() { py.clone() } else { format!("runuser -u {user} -- {py}") };
    let cmd = if list.is_empty() {
        as_user
    } else {
        format!("trap 'systemctl start --no-block {list}' EXIT HUP INT TERM; systemctl stop {list}; sleep 1; {as_user}")
    };
    let o = match sudo {
        Sudo::Password(pw) => s.exec(&format!("sudo -S -p '' -- sh -c {}", shell_quote(&cmd)), Some(format!("{pw}\n").as_bytes()), Duration::from_secs(120)).await?,
        Sudo::AsUser => s.exec(&format!("sh -c {}", shell_quote(&cmd)), None, Duration::from_secs(120)).await?,
    };
    let err = o.stderr_text();
    if err.contains("incorrect password") || err.contains("Sorry, try again") {
        return Err(Error::SudoRejected);
    }
    let text = o.stdout_text();
    let start = text.find('{').unwrap_or(0);
    let v: Value = serde_json::from_str(text[start..].trim()).unwrap_or_else(|_| json!({"ok": false, "error": format!("{} {}", text.trim(), err.trim()).trim().to_string()}));
    let mut c = Capture { stopped: units.iter().map(|u| u.to_string()).collect(), ..Default::default() };
    if v["ok"].as_bool() != Some(true) {
        c.error = Some(v["error"].as_str().unwrap_or("capture failed").to_string());
        return Ok(c);
    }
    let img = s.exec(&format!("cat {}", shell_quote(&out)), None, Duration::from_secs(30)).await?;
    let b = img.stdout;
    c.bytes = b.len() as u64;
    match jpeg_size(&b) {
        Some((w, h)) if b.ends_with(&[0xff, 0xd9]) || b.len() > 1000 => {
            c.ok = true;
            c.width = Some(w);
            c.height = Some(h);
            c.jpeg_b64 = Some(b64(&b));
        }
        _ => c.error = Some("not_a_jpeg".into()),
    }
    Ok(c)
}

// ─────────────────────────── BASIR built on the board ───────────────────────────

/// The build the service runs now, which the new one is made from.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OldBuild {
    pub name: String,
    /// Its real folder.
    pub dir: String,
    pub commit: Option<String>,
    /// LD_LIBRARY_PATH of its run script (the self-tests need the same libraries).
    pub ld_paths: Vec<String>,
}

/// What a plan needs from the board's probe report.
#[derive(Debug, Clone, Default)]
pub struct BuildInputs {
    pub key: String,
    pub repo: PathBuf,
    pub commit: CommitInfo,
    pub old: Option<OldBuild>,
    /// The folder holding the builds and the `Basir_HIL` link.
    pub moj: String,
    pub user: String,
    /// The new build exists already: is it the one the service runs, which commit, a binary.
    pub existing: Option<(bool, Option<String>, bool)>,
    /// The units to restart after the switch (those installed).
    pub units: Vec<String>,
    /// The log files the units append to, relative to the build.
    pub logs: Vec<String>,
    pub switch_after: bool,
    pub jobs: u32,
    /// Where this computer keeps source archives.
    pub cache_dir: PathBuf,
    pub store: Option<Store>,
    /// The running build's configs (`configs::build_inputs`): the new build's config folder ends with its
    /// flight config, the serial-HIL config made from it and nothing else. None: the folder as git and the
    /// board leave it.
    pub configs: Option<crate::configs::BuildIn>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CarryItem {
    pub rel: String,
    /// The run script's CONFIG= named a config in the old build: it names the new build's copy.
    pub rewrite: bool,
    #[serde(skip)]
    pub md5: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MergeItem {
    pub rel: String,
    pub appended: Vec<String>,
    pub differing: Vec<KeyDiff>,
    pub diff: Vec<DiffLine>,
    #[serde(skip)]
    pub board_md5: String,
    #[serde(skip)]
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct KeepItem {
    pub rel: String,
    /// What git changed in it between the two commits (kept from the board; for the operator to review).
    pub git_diff: Vec<DiffLine>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SwitchPreview {
    pub moj: String,
    pub link: String,
    pub from: Option<String>,
    pub to: String,
    pub units: Vec<String>,
    pub logs: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BuildPlan {
    pub id: String,
    pub key: String,
    pub repo: String,
    pub commit: CommitInfo,
    pub build: String,
    pub new_dir: String,
    pub moj: String,
    pub old: Option<OldBuild>,
    /// The running build's commit is in the repository (so its own changes can be told from git's).
    pub old_known: bool,
    /// The chosen commit comes after the running one.
    pub newer: Option<bool>,
    /// `build` (make it), `built` (made already: only the switch), `current` (the service runs it already).
    pub state: String,
    /// An unfinished folder of the same name is kept aside first.
    pub replaces_partial: bool,
    pub carry: Vec<CarryItem>,
    pub merges: Vec<MergeItem>,
    pub keep_board: Vec<KeepItem>,
    pub regenerated: Vec<String>,
    pub git_changed: usize,
    pub git_changed_examples: Vec<String>,
    pub cache: Vec<CacheValue>,
    pub cmake_args: Vec<String>,
    pub cuda_bin: Option<String>,
    /// CMake on the board (`~/tools/cmake-*/bin/cmake`), or the one this Station sends first.
    pub cmake: Option<String>,
    pub cmake_upload: Option<ToolFile>,
    pub clock_skew_s: Option<f64>,
    pub free: Option<u64>,
    pub need: u64,
    pub jobs: u32,
    pub selftests: Vec<String>,
    pub switch: Option<SwitchPreview>,
    pub steps: Vec<String>,
    pub commands: Vec<String>,
    pub notes: Vec<Note>,
    pub problems: Vec<Note>,
    /// What the new build's config folder ends with.
    pub configs: Option<crate::configs::BuildConfigs>,
    #[serde(skip)]
    pub home: String,
    #[serde(skip)]
    pub user: String,
    #[serde(skip)]
    pub cache_dir: PathBuf,
    #[serde(skip)]
    pub archive_gz: bool,
}

pub const BOARD_STEPS: &[&str] = &["prepare", "source", "carry", "configure", "check", "compile", "selftest", "binary"];
pub const SWITCH_STEPS: &[&str] = &["link", "restart", "verify"];
/// A source tree and a build on the board take about this much.
pub const BUILD_NEED: u64 = 4 << 30;
pub const SELFTESTS: &[(&str, &str)] = &[("basir_poori_tool", "--selftest")];

fn rel_logs(units: &[crate::model::Unit], link_dir: &str) -> Vec<String> {
    let prefix = format!("{}/", link_dir.trim_end_matches('/'));
    let mut v: Vec<String> = units.iter().flat_map(|u| [u.stdout.clone(), u.stderr.clone()]).flatten().filter_map(|p| p.strip_prefix(&prefix).map(String::from)).collect();
    v.sort();
    v.dedup();
    v
}

/// The log files a build needs before the units start: those the units name, else BASIR's usual two.
pub fn service_logs(units: &[crate::model::Unit], link_dir: &str) -> Vec<String> {
    let v = rel_logs(units, link_dir);
    if v.is_empty() {
        vec!["run_outputs/service_logs/basir_service.log".into(), "run_outputs/service_logs/masih_bridge.log".into()]
    } else {
        v
    }
}

/// The plan for building `inp.commit` on the board next to the running build.
pub async fn plan_build(s: &Session, inp: BuildInputs) -> Result<BuildPlan> {
    let home = home_of(s).await?;
    let short = inp.commit.short.clone();
    let build = format!("Basir_HIL_{short}");
    let moj = inp.moj.trim_end_matches('/').to_string();
    plain(&moj)?;
    let new_dir = format!("{moj}/{build}");
    let mut notes = Vec::new();
    let mut problems = Vec::new();
    let old = inp.old.clone();
    let mut state = "build".to_string();
    let mut replaces_partial = false;
    if let Some((active, deployed, binary)) = &inp.existing {
        let same = deployed.as_deref().is_some_and(|d| d.trim() == inp.commit.commit || d.trim().starts_with(&short));
        if *active && same {
            state = "current".into();
        } else if *active {
            problems.push(note("build.active_other_commit", json!({"build": build, "deployed": deployed})));
        } else if same && *binary {
            state = "built".into();
        } else {
            replaces_partial = true;
        }
    }
    if let Some(o) = &old {
        if o.commit.as_deref().is_some_and(|c| c.starts_with(&short) || inp.commit.commit.starts_with(c.trim())) && state == "build" {
            if o.name == build {
                state = "current".into();
            } else {
                notes.push(note("build.same_commit_other_name", json!({"build": o.name})));
            }
        }
    } else {
        problems.push(note("build.no_running_build", json!({})));
    }
    // only a build reads the board's files and CMake values (a built or running commit is switched to as it is)
    let building = state == "build";
    let repo = inp.repo.clone();
    let old_commit = old.as_ref().and_then(|o| o.commit.clone());
    // the trees: the new commit's, the running build's own commit's
    let (new_tree, old_tree, newer) = {
        let (r, c, oc) = (repo.clone(), inp.commit.commit.clone(), old_commit.clone());
        tokio::task::spawn_blocking(move || {
            let n = gitsrc::tree(&r, &c, gitsrc::SUBDIR);
            let o = oc.as_deref().and_then(|oc| gitsrc::resolve(&r, oc).ok()).and_then(|oc| gitsrc::tree(&r, &oc.commit, gitsrc::SUBDIR).ok().map(|t| (oc.commit, t)));
            let newer = o.as_ref().map(|(oc, _)| gitsrc::is_ancestor(&r, oc, &c) && *oc != c);
            (n, o, newer)
        })
        .await
        .map_err(|e| Error::Other(e.to_string()))?
    };
    let new_tree = new_tree?;
    if !new_tree.contains_key("CMakeLists.txt") {
        return Err(Error::Coded("build.not_basir", format!("{}:{}", repo.display(), gitsrc::SUBDIR)));
    }
    if !new_tree.contains_key("deploy/CMakeLists.jetson.txt") {
        problems.push(note("build.no_jetson_cmake", json!({"commit": short})));
    }
    // the bridge the new build brings: an older one hangs on every stop (BASIR b6ff39d fixed it)
    if let Ok(b) = gitsrc::show(&repo, &inp.commit.commit, gitsrc::SUBDIR, provision::BRIDGE_REL) {
        if provision::bridge_stops_fast(&String::from_utf8_lossy(&b)) == Some(false) && state != "current" {
            notes.push(note("build.bridge_slow_stop", json!({"build": build})));
        }
    }
    if newer == Some(false) && building {
        notes.push(note("build.not_newer", json!({"old": old_commit, "new": short})));
    }
    if old.is_some() && old_tree.is_none() {
        notes.push(note("build.old_commit_unknown", json!({"commit": old_commit})));
    }
    let sp = ensure_script(s).await?;
    let tools: Value = script(s, &sp, &format!("tools {}", shell_quote(&home)), None, Duration::from_secs(120)).await?;
    let old_for_build = old.as_ref().filter(|_| building);
    // the board's files: their blob ids, and the texts of the ones to merge
    let mut carry = provision::Carry::default();
    let mut carry_items = Vec::new();
    let mut merges = Vec::new();
    let mut keep_board = Vec::new();
    let mut configs_out: Option<crate::configs::BuildConfigs> = None;
    if let Some(o) = old_for_build {
        let mut rels: Vec<String> = new_tree.keys().cloned().collect();
        if let Some((_, ot)) = &old_tree {
            rels.extend(ot.keys().filter(|k| !new_tree.contains_key(*k)).cloned());
        }
        let v = script(s, &sp, &format!("blobs {}", shell_quote(&o.dir)), Some(serde_json::to_string(&rels).unwrap_or_default().as_bytes()), Duration::from_secs(300)).await?;
        let board: BTreeMap<String, Option<String>> = serde_json::from_value(v["blobs"].clone()).unwrap_or_default();
        carry = provision::classify(&new_tree, old_tree.as_ref().map(|(_, t)| t), &board);
        let mut want: Vec<String> = carry.merge.clone();
        want.extend(carry.carry.iter().cloned());
        want.extend(carry.keep_board.iter().cloned());
        // the running flight config's text, wherever it comes from (a file git does not have is copied as it is)
        if let Some(f) = inp.configs.as_ref().and_then(|c| c.flight.clone()) {
            let rel = format!("config/{f}");
            if !want.contains(&rel) {
                want.push(rel);
            }
        }
        let tv = script(s, &sp, &format!("texts {}", shell_quote(&o.dir)), Some(serde_json::to_string(&want).unwrap_or_default().as_bytes()), Duration::from_secs(120)).await?;
        let texts = tv["files"].as_object().cloned().unwrap_or_default();
        let text_of = |rel: &str| -> Option<(String, String)> {
            let f = texts.get(rel)?;
            let b = base64_decode(f["b64"].as_str()?)?;
            Some((String::from_utf8_lossy(&b).to_string(), f["md5"].as_str()?.to_string()))
        };
        let show = |rel: &str, c: &str| -> Option<String> { gitsrc::show(&repo, c, gitsrc::SUBDIR, rel).ok().map(|b| String::from_utf8_lossy(&b).to_string()) };
        for rel in carry.carry.iter().chain(carry.keep_board.iter()) {
            let t = text_of(rel);
            let rewrite = rel == "run_basir_hil.sh" && t.as_ref().is_some_and(|(t, _)| provision::config_in_old_build(t, &o.dir));
            carry_items.push(CarryItem { rel: rel.clone(), rewrite, md5: t.map(|(_, m)| m) });
        }
        for rel in &carry.keep_board {
            let before = old_tree.as_ref().and_then(|(oc, _)| show(rel, oc)).unwrap_or_default();
            let after = show(rel, &inp.commit.commit).unwrap_or_default();
            keep_board.push(KeepItem { rel: rel.clone(), git_diff: line_diff(&before, &after, 2) });
        }
        for rel in &carry.merge {
            let Some((board_text, md5)) = text_of(rel) else {
                problems.push(note("build.merge_unreadable", json!({"file": rel})));
                continue;
            };
            let git_text = show(rel, &inp.commit.commit).unwrap_or_default();
            let m = provision::merge_cfg(&board_text, &git_text, &short);
            // a matcher the flight config did not have comes in switched off (merge_cfg); say which
            let off: Vec<&String> = m.appended.iter().filter(|s| s.starts_with("matcher.")).collect();
            if !off.is_empty() {
                notes.push(note("build.merge_matcher", json!({"file": rel, "sections": off})));
            }
            debug_assert!(provision::sections_turned_on(&m.text, &m.appended).is_empty());
            merges.push(MergeItem { rel: rel.clone(), appended: m.appended, differing: m.differing, diff: m.diff, board_md5: md5, text: m.text });
        }
        for c in &carry_items {
            if c.rewrite {
                notes.push(note("build.config_moved", json!({"file": c.rel, "from": o.name, "to": build})));
            }
        }
        // the new build's two configs: its flight config as it will be, the serial-HIL config made from it
        if let Some(ci) = inp.configs.as_ref() {
            let flight_text = ci.flight.as_ref().and_then(|f| {
                let rel = format!("config/{f}");
                if let Some(m) = merges.iter().find(|m| m.rel == rel) {
                    Some(m.text.clone())
                } else if carry.carry.contains(&rel) || carry.keep_board.contains(&rel) || !new_tree.contains_key(&rel) {
                    text_of(&rel).map(|(t, _)| t)
                } else {
                    show(&rel, &inp.commit.commit)
                }
            });
            let git_configs: Vec<String> = new_tree.keys().filter_map(|k| k.strip_prefix("config/")).filter(|n| !n.contains('/') && n.ends_with(".cfg")).map(String::from).collect();
            let stamp = crate::actions::chrono_stamp(crate::probe::now_unix());
            let bc = crate::configs::build_configs(ci, flight_text.as_deref(), &git_configs, &moj, &build, &stamp);
            if let Some(why) = &bc.hil_why {
                notes.push(note("build.hil_not_made", json!({"why": why, "flight": bc.flight})));
            }
            configs_out = Some(bc);
        }
    }
    // CMake: the running build's cache values, the paths checked on the board
    let mut cache = Vec::new();
    if let Some(o) = old_for_build {
        let cv = script(s, &sp, &format!("cmakecache {}", shell_quote(&format!("{}/build/CMakeCache.txt", o.dir))), None, Duration::from_secs(60)).await?;
        if cv["ok"].as_bool() != Some(true) {
            problems.push(note("build.no_cache", json!({"build": o.name})));
        }
        let kv: BTreeMap<String, String> = serde_json::from_value(cv["kv"].clone()).unwrap_or_default();
        let types: BTreeMap<String, String> = serde_json::from_value(cv["types"].clone()).unwrap_or_default();
        let paths: Vec<&String> = provision::CACHE_KEYS.iter().filter(|k| provision::is_path_key(k)).filter_map(|k| kv.get(*k)).collect();
        let st = script(s, &sp, "stat", Some(serde_json::to_string(&paths).unwrap_or_default().as_bytes()), Duration::from_secs(60)).await?;
        let exists: BTreeMap<String, Option<String>> = serde_json::from_value(st["paths"].clone()).unwrap_or_default();
        let nvcc: Vec<String> = serde_json::from_value(tools["nvcc"].clone()).unwrap_or_default();
        cache = provision::cache_values(&kv, &types, &exists, &nvcc);
        for c in &cache {
            if c.from_old && c.exists == Some(false) {
                problems.push(note("build.cache_path_missing", json!({"key": c.key, "path": c.value})));
            }
            if let Some(r) = &c.replaced {
                notes.push(note("build.cache_replaced", json!({"key": c.key, "old": r, "new": c.value})));
            }
            if !c.from_old && c.value.is_none() && provision::CACHE_KEYS.contains(&c.key.as_str()) && !c.key.starts_with("BASIR_ENABLE_") {
                notes.push(note("build.cache_not_set", json!({"key": c.key})));
            }
        }
        if cache.iter().find(|c| c.key == "CMAKE_CUDA_COMPILER").and_then(|c| c.value.as_ref()).is_none() {
            problems.push(note("build.no_nvcc", json!({})));
        }
    }
    let cmake_args = provision::cmake_args(&cache);
    let cuda_bin = provision::cuda_bin(&cache);
    // CMake on the board, or the one this Station sends
    let cmake_have: Option<String> = tools["cmake"].as_array().and_then(|a| a.iter().rev().find(|c| c["ok"].as_bool() == Some(true))).and_then(|c| c["path"].as_str().map(String::from));
    let mut cmake_upload = None;
    let cmake = match cmake_have {
        Some(c) => Some(c),
        None => match inp.store.as_ref().map(|st| st.cmake()) {
            Some(Ok(t)) => {
                let dir = board_tools::cmake_dir(&t.name).unwrap_or_default();
                cmake_upload = Some(t);
                Some(format!("{home}/tools/{dir}/bin/cmake"))
            }
            _ => {
                if building {
                    problems.push(note("build.no_cmake", json!({})));
                }
                None
            }
        },
    };
    let have = |t: &str| tools["have"][t].as_bool().unwrap_or(false);
    for t in ["gcc", "g++", "make", "tar"] {
        if building && !have(t) {
            problems.push(note("build.tool_missing", json!({"tool": t})));
        }
    }
    let archive_gz = !have("zstd");
    let free = tools["free"].as_u64();
    if free.is_some_and(|f| f < BUILD_NEED) && state == "build" {
        problems.push(note("build.no_space", json!({"free": free, "need": BUILD_NEED})));
    }
    let clock_skew_s = tools["time_unix"].as_f64().map(|t| (t - crate::probe::now_unix()).round());
    if clock_skew_s.is_some_and(|k| k.abs() > 30.0) {
        notes.push(note("build.clock", json!({"skew_s": clock_skew_s})));
    }
    let switch = (inp.switch_after || state == "built").then(|| SwitchPreview {
        moj: moj.clone(),
        link: "Basir_HIL".into(),
        from: old.as_ref().map(|o| o.name.clone()),
        to: build.clone(),
        units: inp.units.clone(),
        logs: inp.logs.clone(),
    });
    let mut steps: Vec<String> = Vec::new();
    if state == "build" {
        steps.extend(["clock", "cmake", "upload"].iter().map(|s| s.to_string()));
        steps.extend(BOARD_STEPS.iter().map(|s| s.to_string()));
    }
    if switch.is_some() && state != "current" {
        steps.extend(SWITCH_STEPS.iter().map(|s| s.to_string()));
    }
    let jobs = if inp.jobs == 0 { 5 } else { inp.jobs };
    let mut commands = Vec::new();
    if state == "build" {
        commands.push(format!("git -C {} archive --prefix={build}/ {}:{} | zstd > {build}.tar.zst  (this computer)", repo.display(), short, gitsrc::SUBDIR));
        if let Some(t) = &cmake_upload {
            commands.push(format!("tar -xzf {} -C ~/tools", t.name));
        }
        if let Some(o) = &old {
            commands.push(format!("rsync -a --exclude=/build --exclude=/build_try --exclude=/run_outputs {}/ {new_dir}/", o.dir));
        }
        commands.push(format!("tar -xf ~/basir_incoming/{build}.tar.zst -C {moj}"));
        for c in &carry_items {
            commands.push(format!("cp -p {}/{} {new_dir}/{}", old.as_ref().map(|o| o.dir.as_str()).unwrap_or(""), c.rel, c.rel));
        }
        for m in &merges {
            commands.push(format!("{}: the board's file + [{}] from git", m.rel, m.appended.join("], [")));
        }
        if let Some(c) = &configs_out {
            commands.push(format!("config/: keep {}; the other {} -> {}", c.keep.join(", "), c.archived.len(), c.archive));
            if let Some(h) = &c.hil {
                commands.push(format!("config/{h}: config/{} with data.file, data.images_dir, map.tiles_root, map.dem_path of the recording, hil_camera_serial.enabled = false", c.flight.clone().unwrap_or_default()));
            }
        }
        commands.push(format!("cp deploy/CMakeLists.jetson.txt CMakeLists.txt; echo {} > DEPLOYED_COMMIT", inp.commit.commit));
        commands.push(format!("PATH={}:$PATH {} -S {new_dir} -B {new_dir}/build {}", cuda_bin.clone().unwrap_or_default(), cmake.clone().unwrap_or_else(|| "cmake".into()), cmake_args.join(" ")));
        commands.push("grep -- -DBASIR_HAS_GDAL=1 build/CMakeFiles/basir_lib.dir/flags.make".into());
        commands.push(format!("nohup make -C build -j{jobs} > ~/.basir_station/jobs/<job>.log &"));
        commands.push("build/basir_poori_tool --selftest".into());
    }
    if let Some(sw) = &switch {
        if state != "current" {
            commands.push(format!("touch {build}/{}  (as {})", sw.logs.join(" "), inp.user));
            commands.push(format!("ln -s {build} Basir_HIL.station-new && mv -T Basir_HIL.station-new Basir_HIL  (in {moj})"));
            commands.push(format!("sudo systemctl restart {}", sw.units.join(" ")));
            commands.push("readlink /proc/$(systemctl show -p MainPID --value basir-hil)/exe".into());
        }
    }
    Ok(BuildPlan {
        id: crate::fleet::new_id(),
        key: inp.key.clone(),
        repo: repo.display().to_string(),
        commit: inp.commit.clone(),
        build,
        new_dir,
        moj,
        old_known: old_tree.is_some(),
        old,
        newer,
        state,
        replaces_partial,
        carry: carry_items,
        merges,
        keep_board,
        regenerated: carry.regenerated.clone(),
        git_changed: carry.git_changed.len(),
        git_changed_examples: carry.git_changed.iter().take(12).cloned().collect(),
        cache,
        cmake_args,
        cuda_bin,
        cmake,
        cmake_upload,
        clock_skew_s,
        free,
        need: BUILD_NEED,
        jobs,
        selftests: SELFTESTS.iter().map(|(b, a)| format!("{b} {a}")).collect(),
        switch,
        steps,
        commands,
        notes,
        problems,
        configs: configs_out,
        home,
        user: inp.user.clone(),
        cache_dir: inp.cache_dir.clone(),
        archive_gz,
    })
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let mut buf = 0u32;
    let mut bits = 0;
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b'\n' | b'\r' => continue,
            _ => return None,
        };
        buf = buf << 6 | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits & 0xff) as u8);
        }
    }
    Some(out)
}

/// Build as planned (and switch to it when the plan says so).
pub async fn run_build(sessions: Sessions, plan: BuildPlan, sudo: Sudo, report: Report) -> JobProgress {
    let steps: Vec<&str> = plan.steps.iter().map(|s| s.as_str()).collect();
    let mut job = Job::new(&plan.id, "board_build", &steps, report);
    let r = build_job(&sessions, &plan, &sudo, &mut job).await;
    if let Ok(s) = sessions().await {
        audit(&s, &plan.home, &format!("{{\"kind\":\"build_on_board\",\"commit\":\"{}\",\"build\":\"{}\",\"switch\":{}}}", plan.commit.commit, plan.build, plan.switch.is_some()), r.is_ok(), r.as_ref().err().map(|e| e.to_string()).as_deref().unwrap_or("")).await;
    }
    job.finish(r)
}

async fn retry<T, F>(sessions: &Sessions, what: &str, mut f: F) -> Result<T>
where
    F: FnMut(Arc<Session>) -> BoxFuture<'static, Result<T>>,
{
    let started = Instant::now();
    loop {
        let r = match sessions().await {
            Ok(s) => f(s).await,
            Err(e) => Err(e),
        };
        match r {
            Ok(v) => return Ok(v),
            Err(e @ (Error::Ssh(_) | Error::Timeout { .. } | Error::NotConnected(_) | Error::Network { .. } | Error::Refused { .. } | Error::Unreachable { .. })) if started.elapsed() < Duration::from_secs(900) => {
                tracing::warn!("{what}: {e}; trying again");
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
            Err(e) => return Err(e),
        }
    }
}

async fn build_job(sessions: &Sessions, plan: &BuildPlan, sudo: &Sudo, job: &mut Job) -> Result<()> {
    if !plan.problems.is_empty() {
        return Err(Error::Coded("plan.blocked", plan.problems.iter().map(|p| p.code.clone()).collect::<Vec<_>>().join(",")));
    }
    if plan.state == "current" {
        return Ok(());
    }
    let s = sessions().await?;
    sudo.check(&s).await?;
    if plan.state == "build" {
        // 1. the clock: make sees future-dated sources on a board that woke up in another year
        job.step("clock");
        let t: f64 = s.exec("date +%s", None, Duration::from_secs(10)).await?.stdout_text().trim().parse().unwrap_or(0.0);
        let skew = t - crate::probe::now_unix();
        if skew.abs() > 30.0 {
            sudo.run(&s, &format!("date -u -s @{}", crate::probe::now_unix().round() as i64), Duration::from_secs(20)).await?;
            job.line(&format!("  the board's clock was {skew:.0} s off; set from this computer"));
        } else {
            job.line(&format!("  the board's clock is right ({skew:+.0} s)"));
        }
        // 2. CMake in ~/tools
        job.step("cmake");
        if let Some(t) = &plan.cmake_upload {
            let remote = format!("{}/{REMOTE_DIR}/tools/{}", plan.home, t.name);
            upload(&s, &t.path, &remote, &t.sha256, &mut |a, b| job.sub(a as f64 / b.max(1) as f64)).await?;
            let tools = format!("{}/tools", plan.home);
            let cmd = format!("mkdir -p {d} && tar -xzf {r} -C {d} && {c} --version | head -1", d = shell_quote(&tools), r = shell_quote(&remote), c = shell_quote(plan.cmake.as_deref().unwrap_or("cmake")));
            let o = s.exec(&cmd, None, Duration::from_secs(300)).await?;
            if !o.ok() {
                return Err(Error::Coded("build.cmake_unpack", o.stderr_text()));
            }
            job.line(&format!("  {} in ~/tools ({})", t.name, o.stdout_text().trim()));
        } else {
            job.line(&format!("  {} is on the board", plan.cmake.as_deref().unwrap_or("cmake")));
        }
        // 3. the commit's tree, as a compressed tar from this computer
        job.step("upload");
        let (repo, commit, build, dir, gz) = (PathBuf::from(&plan.repo), plan.commit.commit.clone(), plan.build.clone(), plan.cache_dir.clone(), plan.archive_gz);
        let arc = tokio::task::spawn_blocking(move || if gz { archive_gz(&repo, &commit, &build, &dir) } else { gitsrc::archive(&repo, &commit, gitsrc::SUBDIR, &build, &dir) })
            .await
            .map_err(|e| Error::Other(e.to_string()))??;
        let sha = {
            let a = arc.clone();
            tokio::task::spawn_blocking(move || board_tools::sha256_file(&a)).await.map_err(|e| Error::Other(e.to_string()))?.map_err(|e| Error::Other(e.to_string()))?
        };
        let name = arc.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let remote = format!("{}/basir_incoming/{name}", plan.home);
        let size = std::fs::metadata(&arc).map(|m| m.len()).unwrap_or(0);
        job.line(&format!("  {name} ({:.1} MB) from {}", size as f64 / 1e6, plan.repo));
        let sent = upload(&s, &arc, &remote, &sha, &mut |a, b| job.sub(a as f64 / b.max(1) as f64)).await?;
        job.line(if sent { "  sent and checked (SHA-256)" } else { "  the board has it already (SHA-256 checked)" });
        // 4. the build itself, in the background on the board
        let sp = ensure_script(&s).await?;
        let jobs_dir = format!("{}/{REMOTE_DIR}/jobs", plan.home);
        let spec_path = format!("{jobs_dir}/{}.json", plan.id);
        let log = format!("{jobs_dir}/{}.log", plan.id);
        let status = format!("{jobs_dir}/{}.status", plan.id);
        let first = plan.steps.iter().position(|x| x == "prepare").map(|i| i + 1).unwrap_or(1);
        let old_dir = plan.old.as_ref().map(|o| o.dir.clone());
        let ld = plan.old.as_ref().map(|o| o.ld_paths.join(":")).filter(|s| !s.is_empty());
        let spec = json!({
            "new_dir": plan.new_dir, "old_dir": old_dir, "source": remote, "stamp": format!("{}", crate::probe::now_unix() as u64),
            "link": "Basir_HIL",
            "commit": {"commit": plan.commit.commit, "short": plan.commit.short, "date": plan.commit.date_unix, "subject": plan.commit.subject},
            "carry": plan.carry.iter().map(|c| json!({"rel": c.rel, "md5": c.md5, "rewrite": if c.rewrite { json!([format!("{}/", old_dir.clone().unwrap_or_default()), format!("{}/", plan.new_dir)]) } else { Value::Null }})).collect::<Vec<_>>(),
            "merge": plan.merges.iter().map(|m| json!({"rel": m.rel, "board_md5": m.board_md5, "content_b64": b64(m.text.as_bytes()), "sections": m.appended})).collect::<Vec<_>>(),
            "configs": plan.configs.as_ref().map(|c| json!({
                "keep": c.keep,
                "archive": c.archive,
                "write": c.hil.iter().zip(c.hil_text.iter()).map(|(h, t)| json!({"rel": format!("config/{h}"), "content_b64": b64(t.as_bytes())})).collect::<Vec<_>>(),
            })),
            "cmake": plan.cmake, "cmake_args": plan.cmake_args, "cuda_bin": plan.cuda_bin,
            "expect_cache": provision::expect_cache(&plan.cache),
            "jobs": plan.jobs,
            "selftests": SELFTESTS.iter().map(|(b, a)| json!({"binary": b, "args": [a]})).collect::<Vec<_>>(),
            "ld_library_path": ld,
            "status": status, "first_step": first, "total": plan.steps.len(),
        });
        let w = s.exec(&format!("mkdir -p {d} && cat > {f}", d = shell_quote(&jobs_dir), f = shell_quote(&spec_path)), Some(spec.to_string().as_bytes()), Duration::from_secs(20)).await?;
        if !w.ok() {
            return Err(Error::Other(w.stderr_text()));
        }
        let start = format!(
            "rm -f {st}; cd {h} && nohup python3 -I -B {sp} build {spec} > {log} 2>&1 < /dev/null & echo $!",
            st = shell_quote(&status),
            h = shell_quote(&plan.home),
            sp = shell_quote(&sp),
            spec = shell_quote(&spec_path),
            log = shell_quote(&log)
        );
        let pid: u32 = s.exec(&start, None, Duration::from_secs(20)).await?.stdout_text().trim().parse().map_err(|_| Error::Other("the build did not start".into()))?;
        follow(sessions, job, &log, &status, pid).await?;
    }
    if plan.switch.is_some() {
        let sw = plan.switch.clone().unwrap();
        let sp = SwitchPlan {
            id: plan.id.clone(),
            key: plan.key.clone(),
            moj: sw.moj,
            from: sw.from,
            to: sw.to,
            to_dir: plan.new_dir.clone(),
            units: sw.units,
            logs: sw.logs,
            user: plan.user.clone(),
            home: plan.home.clone(),
            note: format!("built {} by BASIR Station", plan.commit.short),
            commands: vec![],
            notes: vec![],
            problems: vec![],
        };
        switch_steps(sessions, &sp, sudo, job).await?;
    }
    Ok(())
}

/// `git archive --format=tar.gz` for a board without zstd.
fn archive_gz(repo: &Path, commit: &str, prefix: &str, out_dir: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(out_dir)?;
    let out = out_dir.join(format!("{prefix}.tar.gz"));
    let o = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["archive", "--format=tar.gz", &format!("--prefix={prefix}/"), "-o"])
        .arg(&out)
        .arg(format!("{commit}:{}", gitsrc::SUBDIR))
        .output()
        .map_err(|e| Error::Coded("git.missing", e.to_string()))?;
    if !o.status.success() {
        return Err(Error::Coded("git.failed", String::from_utf8_lossy(&o.stderr).trim().to_string()));
    }
    Ok(out)
}

/// Follow the board's build log until its status file appears (or the build is gone).
async fn follow(sessions: &Sessions, job: &mut Job, log: &str, status: &str, pid: u32) -> Result<()> {
    let mut offset: u64 = 0;
    let mut partial = String::new();
    let mut gone_since: Option<Instant> = None;
    loop {
        let (lq, sq) = (shell_quote(log), shell_quote(status));
        let off = offset;
        let cmd = format!("tail -c +{} {lq} 2>/dev/null; printf '\\n\\036'; if [ -f {sq} ]; then cat {sq}; elif kill -0 {pid} 2>/dev/null; then echo running; else echo gone; fi", off + 1);
        let out = retry(sessions, "build log", move |s| {
            let cmd = cmd.clone();
            Box::pin(async move { s.exec(&cmd, None, Duration::from_secs(30)).await })
        })
        .await?;
        let b = out.stdout;
        let sep = b.windows(2).rposition(|w| w == b"\n\x1e").unwrap_or(b.len());
        let chunk = &b[..sep];
        offset += chunk.len() as u64;
        partial.push_str(&String::from_utf8_lossy(chunk));
        while let Some(i) = partial.find('\n') {
            let line: String = partial.drain(..=i).collect();
            job.line(line.trim_end_matches('\n'));
        }
        let tail = String::from_utf8_lossy(b.get(sep + 2..).unwrap_or_default()).trim().to_string();
        if tail.starts_with('{') {
            // the last lines may have been written between the read above and the status file: read them too
            let cmd = format!("tail -c +{} {lq} 2>/dev/null", offset + 1);
            if let Ok(rest) = retry(sessions, "build log", move |s| {
                let cmd = cmd.clone();
                Box::pin(async move { s.exec(&cmd, None, Duration::from_secs(30)).await })
            })
            .await
            {
                partial.push_str(&String::from_utf8_lossy(&rest.stdout));
            }
            for l in std::mem::take(&mut partial).lines() {
                job.line(l);
            }
            let v: Value = serde_json::from_str(&tail).unwrap_or(Value::Null);
            if v["ok"].as_bool() == Some(true) {
                return Ok(());
            }
            return Err(Error::Coded("build.failed", v["error"].as_str().unwrap_or("the build failed").to_string()));
        }
        if tail == "gone" {
            // the log may still have lines the last read missed; give it one more round
            if gone_since.is_some_and(|t| t.elapsed() > Duration::from_secs(4)) {
                return Err(Error::Coded("build.stopped", "the build stopped without a result (did the board restart?)".into()));
            }
            gone_since.get_or_insert_with(Instant::now);
        }
        tokio::time::sleep(Duration::from_millis(1500)).await;
    }
}

/// CMake from the Station's board tools into `~/tools` on the board (unpacked as the user, nothing installed
/// system-wide). The `cmake` it puts there, with its version.
pub async fn install_cmake(s: &Session, store: &Store) -> Result<(String, String)> {
    let t = store.cmake().map_err(|_| Error::Coded("tools.no_cmake", "no cmake in the Station's board tools".into()))?;
    let home = home_of(s).await?;
    let dir = board_tools::cmake_dir(&t.name).ok_or_else(|| Error::Other(t.name.clone()))?;
    let cmake = format!("{home}/tools/{dir}/bin/cmake");
    let have = s.exec(&format!("{} --version 2>/dev/null | head -1", shell_quote(&cmake)), None, Duration::from_secs(30)).await?;
    if have.ok() && !have.stdout_text().trim().is_empty() {
        return Ok((cmake, have.stdout_text().trim().to_string()));
    }
    let remote = format!("{home}/{REMOTE_DIR}/tools/{}", t.name);
    upload(s, &t.path, &remote, &t.sha256, &mut |_, _| {}).await?;
    let tools = format!("{home}/tools");
    let o = s.exec(&format!("mkdir -p {d} && tar -xzf {r} -C {d} && {c} --version | head -1", d = shell_quote(&tools), r = shell_quote(&remote), c = shell_quote(&cmake)), None, Duration::from_secs(300)).await?;
    if !o.ok() {
        return Err(Error::Coded("build.cmake_unpack", o.stderr_text()));
    }
    audit(s, &home, "{\"kind\":\"install_cmake\"}", true, &t.name).await;
    Ok((cmake, o.stdout_text().trim().to_string()))
}

// ─────────────────────────── switching the active build ───────────────────────────

#[derive(Debug, Clone, Serialize)]
pub struct SwitchPlan {
    pub id: String,
    pub key: String,
    pub moj: String,
    pub from: Option<String>,
    pub to: String,
    pub to_dir: String,
    /// The units restarted, those this board has (basir-agent is not on every board).
    pub units: Vec<String>,
    /// The files the units append to, made first in the new build as the user.
    pub logs: Vec<String>,
    #[serde(skip)]
    pub user: String,
    #[serde(skip)]
    pub home: String,
    #[serde(skip)]
    pub note: String,
    pub commands: Vec<String>,
    pub notes: Vec<Note>,
    pub problems: Vec<Note>,
}

/// Whether a build on the board has the bridge that stops at once (None: no bridge there, or not readable).
pub async fn bridge_fast_on_board(s: &Session, build_dir: &str) -> Option<bool> {
    let sp = ensure_script(s).await.ok()?;
    let v = script(s, &sp, &format!("texts {}", shell_quote(build_dir)), Some(serde_json::to_string(&[provision::BRIDGE_REL]).ok()?.as_bytes()), Duration::from_secs(30)).await.ok()?;
    let b = base64_decode(v["files"][provision::BRIDGE_REL]["b64"].as_str()?)?;
    provision::bridge_stops_fast(&String::from_utf8_lossy(&b))
}

/// Switch `Basir_HIL` to the plan's build, restart what runs it, check the running program.
pub async fn run_switch(sessions: Sessions, plan: SwitchPlan, sudo: Sudo, report: Report) -> JobProgress {
    let mut job = Job::new(&plan.id, "board_switch", SWITCH_STEPS, report);
    let r = async {
        if !plan.problems.is_empty() {
            return Err(Error::Coded("plan.blocked", plan.problems.iter().map(|p| p.code.clone()).collect::<Vec<_>>().join(",")));
        }
        let s = sessions().await?;
        sudo.check(&s).await?;
        switch_steps(&sessions, &plan, &sudo, &mut job).await
    }
    .await;
    if let Ok(s) = sessions().await {
        audit(&s, &plan.home, &format!("{{\"kind\":\"switch_build\",\"from\":{},\"to\":\"{}\"}}", serde_json::to_string(&plan.from).unwrap_or_default(), plan.to), r.is_ok(), r.as_ref().err().map(|e| e.to_string()).as_deref().unwrap_or("")).await;
    }
    job.finish(r)
}

/// Restart BASIR's units and wait until they run (shown, not timed out: basir-bridge can take ~90 s to stop).
pub async fn run_restart(sessions: Sessions, id: String, units: Vec<String>, expect_dir: Option<String>, sudo: Sudo, report: Report) -> JobProgress {
    let mut job = Job::new(&id, "services_restart", &["restart", "verify"], report);
    let r = async {
        let s = sessions().await?;
        sudo.check(&s).await?;
        job.step("restart");
        restart_units(&sessions, &units, &sudo, &mut job).await?;
        job.step("verify");
        verify_running(&sessions, expect_dir.as_deref(), &sudo, &mut job).await.map(|_| ())
    }
    .await;
    job.finish(r)
}

fn unit_ok(u: &str) -> bool {
    !u.is_empty() && u.bytes().all(|b| b.is_ascii_alphanumeric() || b"@._-".contains(&b))
}

async fn switch_steps(sessions: &Sessions, plan: &SwitchPlan, sudo: &Sudo, job: &mut Job) -> Result<()> {
    let s = sessions().await?;
    job.step("link");
    let sp = ensure_script(&s).await?;
    let spec = json!({"moj": plan.moj, "link": "Basir_HIL", "target": plan.to, "logs": plan.logs, "note": plan.note});
    let v = script(&s, &sp, "switch", Some(spec.to_string().as_bytes()), Duration::from_secs(60)).await?;
    if v["ok"].as_bool() != Some(true) {
        return Err(Error::Coded("switch.refused", v["error"].as_str().unwrap_or("").to_string()));
    }
    for m in v["made"].as_array().into_iter().flatten() {
        job.line(&format!("  {} made as {}", m.as_str().unwrap_or(""), plan.user));
    }
    let not_owned: Vec<String> = v["not_owned"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
    if !not_owned.is_empty() && !sudo.as_user() && plan.user.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) {
        let files: Vec<String> = not_owned.iter().filter_map(|p| plain(p).ok().map(shell_quote)).collect();
        sudo.run(&s, &format!("chown {}: {}", plan.user, files.join(" ")), Duration::from_secs(30)).await?;
        job.line(&format!("  {} handed back to {}", not_owned.join(", "), plan.user));
    }
    job.line(&format!("  Basir_HIL: {} -> {}", v["from"].as_str().unwrap_or("-"), plan.to));
    job.step("restart");
    restart_units(sessions, &plan.units, sudo, job).await?;
    job.step("verify");
    verify_running(sessions, Some(&plan.to_dir), sudo, job).await.map(|_| ())
}

#[derive(Debug, Clone, Default, Deserialize)]
struct UnitState {
    id: String,
    load: String,
    active: String,
    sub: String,
    pid: i64,
    restarts: i64,
}

fn parse_show(text: &str) -> Vec<UnitState> {
    let mut out = Vec::new();
    for block in text.split("\n\n") {
        let mut u = UnitState::default();
        for l in block.lines() {
            match l.split_once('=') {
                Some(("Id", v)) => u.id = v.into(),
                Some(("LoadState", v)) => u.load = v.into(),
                Some(("ActiveState", v)) => u.active = v.into(),
                Some(("SubState", v)) => u.sub = v.into(),
                Some(("MainPID", v)) => u.pid = v.trim().parse().unwrap_or(0),
                Some(("NRestarts", v)) => u.restarts = v.trim().parse().unwrap_or(0),
                _ => {}
            }
        }
        if !u.id.is_empty() {
            out.push(u);
        }
    }
    out
}

async fn show_units(sessions: &Sessions, units: &[String]) -> Result<Vec<UnitState>> {
    let list = units.iter().map(|u| shell_quote(u)).collect::<Vec<_>>().join(" ");
    let cmd = format!("systemctl show -p Id,LoadState,ActiveState,SubState,MainPID,NRestarts {list}");
    let out = retry(sessions, "systemctl show", move |s| {
        let cmd = cmd.clone();
        Box::pin(async move { s.exec(&cmd, None, Duration::from_secs(20)).await })
    })
    .await?;
    Ok(parse_show(&out.stdout_text()))
}

async fn restart_units(sessions: &Sessions, units: &[String], sudo: &Sudo, job: &mut Job) -> Result<()> {
    let units: Vec<String> = units.iter().filter(|u| unit_ok(u)).cloned().collect();
    if units.is_empty() {
        job.line("  no BASIR unit on this board to restart");
        return Ok(());
    }
    let s = sessions().await?;
    // the processes before: a unit counts as restarted only with another main process (right after a
    // queued restart the old one can still look active)
    let before: BTreeMap<String, i64> = show_units(sessions, &units).await?.into_iter().map(|u| (u.id, u.pid)).collect();
    // the bridge first: 5 s to stop, then SIGKILL (an older bridge deadlocks on SIGTERM and would hold the
    // restart for systemd's 90 s), started again; the others restarted, queued, not waited for
    let mut cmd = Vec::new();
    for u in &units {
        if u == "basir-bridge.service" {
            cmd.push(provision::bridge_restart_cmd(u));
        }
    }
    let others: Vec<&String> = units.iter().filter(|u| *u != "basir-bridge.service").collect();
    if !others.is_empty() {
        cmd.push(format!("systemctl restart --no-block {}", others.iter().map(|u| u.as_str()).collect::<Vec<_>>().join(" ")));
    }
    let t0 = Instant::now();
    sudo.run(&s, &cmd.join("; "), Duration::from_secs(90)).await?;
    if units.iter().any(|u| u == "basir-bridge.service") {
        job.line(&format!("  basir-bridge stopped ({} s; after 5 s it is killed) and started again", t0.elapsed().as_secs()));
    }
    job.line(&format!("  systemctl restart {}", units.join(" ")));
    let started = Instant::now();
    let mut last = String::new();
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let st = show_units(sessions, &units).await?;
        let fresh = |u: &UnitState| before.get(&u.id).is_none_or(|&old| old == 0 || u.pid != old);
        let waiting: Vec<&UnitState> = st.iter().filter(|u| !(u.active == "active" && u.sub == "running" && fresh(u))).collect();
        let text = st.iter().map(|u| format!("{}: {} ({})", u.id.trim_end_matches(".service"), u.active, u.sub)).collect::<Vec<_>>().join(", ");
        let el = started.elapsed().as_secs();
        if waiting.is_empty() {
            job.line(&format!("  {text} after {el} s"));
            return Ok(());
        }
        // a unit that keeps restarting is up to the verification, not a reason to wait longer
        if el >= 20 && waiting.iter().all(|u| u.sub == "auto-restart" || u.active == "activating" && u.restarts > 0 || u.active == "failed") {
            job.line(&format!("  {text} after {el} s"));
            return Ok(());
        }
        if text != last || el % 10 == 0 {
            job.line(&format!("  {text} · {el} s"));
            last = text.clone();
        }
        if el > 300 {
            return Err(Error::Coded("switch.restart_timeout", text));
        }
    }
}

/// basir-hil's main process runs the binary of `expect_dir` (`/proc/<MainPID>/exe`), and whether it stays up.
async fn verify_running(sessions: &Sessions, expect_dir: Option<&str>, sudo: &Sudo, job: &mut Job) -> Result<Option<String>> {
    let hil = vec!["basir-hil.service".to_string()];
    let s = sessions().await?;
    let sp = ensure_script(&s).await?;
    let first = show_units(sessions, &hil).await?;
    if first.is_empty() || first[0].load == "not-found" || first[0].id.is_empty() {
        job.line("  basir-hil is not on this board");
        return Ok(None);
    }
    let mut exe: Option<String> = None;
    let t0 = Instant::now();
    // (pid, restarts, since): the same process for ten seconds, without a restart in between
    let mut stable_since: Option<(i64, i64, Instant)> = None;
    while t0.elapsed() < Duration::from_secs(45) {
        let st = show_units(sessions, &hil).await?;
        let u = st.first().cloned().unwrap_or_default();
        if u.pid > 0 {
            let v = script(&s, &sp, &format!("exe {}", u.pid), None, Duration::from_secs(20)).await?;
            if let Some(e) = v["exe"].as_str() {
                // the run script's shell is the main process for a moment before it execs basir: only basir counts
                if e.rsplit('/').next().is_some_and(|n| n == "basir") {
                    exe = Some(e.to_string());
                }
            } else if v["denied"].as_bool() == Some(true) {
                // a basir that runs as another user: its program is read as root
                match sudo.run(&s, &format!("readlink /proc/{}/exe", u.pid), Duration::from_secs(20)).await {
                    Ok(e) if e.trim().rsplit('/').next() == Some("basir") => exe = Some(e.trim().to_string()),
                    Ok(_) => {}
                    Err(_) if exe.is_none() => exe = Some(String::from("?denied")),
                    Err(_) => {}
                }
            }
            match stable_since {
                Some((pid, r, t)) if pid == u.pid && r == u.restarts => {
                    if t.elapsed() >= Duration::from_secs(10) {
                        break;
                    }
                }
                _ => stable_since = Some((u.pid, u.restarts, Instant::now())),
            }
        } else {
            stable_since = None;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    let looping = stable_since.is_none_or(|(_, _, t)| t.elapsed() < Duration::from_secs(10));
    // /proc/<pid>/exe is the real path: compare with the build folder's real path too
    let real = match expect_dir {
        Some(d) => s.exec(&format!("readlink -f {}", shell_quote(d)), None, Duration::from_secs(10)).await.ok().map(|o| o.stdout_text().trim().to_string()).filter(|r| r.starts_with('/')),
        None => None,
    };
    let under = |e: &str, d: &str| e.starts_with(&format!("{}/", d.trim_end_matches('/')));
    match (&exe, expect_dir) {
        (Some(e), Some(d)) if under(e, d) || real.as_deref().is_some_and(|r| under(e, r)) => job.line(&format!("  basir runs {e}")),
        (Some(e), Some(d)) if e != "?denied" => return Err(Error::Coded("switch.other_binary", format!("{e}:{d}"))),
        (Some(_), _) => job.line("  basir runs (its program could not be read)"),
        (None, _) => job.line("  basir-hil has no running process yet"),
    }
    if looping {
        job.line("  WARNING: basir-hil keeps restarting; see the wizard's map and DEM steps for what it is missing");
    }
    Ok(exe)
}

// ─────────────────────────── what a restore left behind ───────────────────────────

#[derive(Debug, Clone, Serialize)]
pub struct CleanupPlan {
    pub id: String,
    pub key: String,
    pub items: Vec<Leftover>,
    pub total: u64,
    pub commands: Vec<String>,
    #[serde(skip)]
    pub home: String,
}

pub async fn plan_cleanup(s: &Session, key: &str) -> Result<CleanupPlan> {
    let home = home_of(s).await?;
    let sp = ensure_script(s).await?;
    let v = script(s, &sp, &format!("leftovers {}", shell_quote(&home)), None, Duration::from_secs(120)).await?;
    let items: Vec<Leftover> = serde_json::from_value::<Vec<Leftover>>(v["items"].clone()).unwrap_or_default().into_iter().filter(|i| provision::removable(&i.path, &home)).collect();
    let total = items.iter().map(|i| i.bytes).sum();
    let commands = items.iter().map(|i| format!("sudo rm -rf {}", i.path)).collect();
    Ok(CleanupPlan { id: crate::fleet::new_id(), key: key.into(), items, total, commands, home })
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct CleanupOutcome {
    pub removed: Vec<String>,
    pub failed: Vec<(String, String)>,
    pub freed: u64,
}

/// Delete what the plan listed (or the part of it in `only`): set-aside copies only, each one checked again.
pub async fn run_cleanup(s: &Session, plan: &CleanupPlan, only: Option<&[String]>, sudo: &Sudo) -> Result<CleanupOutcome> {
    sudo.check(s).await?;
    let mut out = CleanupOutcome::default();
    for i in &plan.items {
        if only.is_some_and(|o| !o.contains(&i.path)) {
            continue;
        }
        if !provision::removable(&i.path, &plan.home) {
            out.failed.push((i.path.clone(), "not removable".into()));
            continue;
        }
        match sudo.run(s, &format!("rm -rf -- {}", shell_quote(&i.path)), Duration::from_secs(600)).await {
            Ok(_) => {
                out.removed.push(i.path.clone());
                out.freed += i.bytes;
            }
            Err(e) => out.failed.push((i.path.clone(), e.to_string())),
        }
    }
    audit(s, &plan.home, "{\"kind\":\"cleanup_leftovers\"}", out.failed.is_empty(), &format!("removed {} ({} bytes)", out.removed.len(), out.freed)).await;
    Ok(out)
}

/// The user's folders that hold something not the user's (a restore left ~/hil_bench and ~/Desktop/moj/libs root's).
pub async fn not_owned(s: &Session, user: &str) -> Result<Vec<NotOwned>> {
    let home = home_of(s).await?;
    let sp = ensure_script(s).await?;
    let dirs: Vec<String> = provision::home_folders(&home).iter().map(|d| shell_quote(d)).collect();
    let v = script(s, &sp, &format!("owners {} {}", shell_quote(user), dirs.join(" ")), None, Duration::from_secs(180)).await?;
    Ok(serde_json::from_value(v["not_owned"].clone()).unwrap_or_default())
}

/// Hand folders in the user's home back to the user (`chown -R`), then look again.
pub async fn fix_owners(s: &Session, user: &str, paths: &[String], sudo: &Sudo) -> Result<Vec<NotOwned>> {
    let home = home_of(s).await?;
    if !user.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) || user.is_empty() {
        return Err(Error::Other(format!("odd user {user}")));
    }
    let ok: Vec<String> = paths.iter().filter(|p| p.starts_with(&format!("{home}/")) && plain(p).is_ok()).map(|p| shell_quote(p)).collect();
    if !ok.is_empty() {
        sudo.run(s, &format!("chown -R {user}: {}", ok.join(" ")), Duration::from_secs(900)).await?;
        audit(s, &home, "{\"kind\":\"hand_back_folders\"}", true, &paths.join(" ")).await;
    }
    not_owned(s, user).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_parsers() {
        assert_eq!(make_percent("[ 45%] Building CXX object x.o"), Some(45));
        assert_eq!(make_percent("[100%] Linking"), Some(100));
        assert_eq!(make_percent("  [ 3%] x"), Some(3));
        assert_eq!(make_percent("make[2]: x"), None);
        let u = parse_show("Id=basir-bridge.service\nActiveState=deactivating\nSubState=stop-sigterm\nMainPID=812\nNRestarts=0\n\nId=basir-hil.service\nActiveState=active\nSubState=running\nMainPID=900\nNRestarts=3\n");
        assert_eq!(u.len(), 2);
        assert_eq!((u[0].active.as_str(), u[0].sub.as_str(), u[0].pid), ("deactivating", "stop-sigterm", 812));
        assert_eq!(u[1].restarts, 3);
        assert_eq!(base64_decode(&b64(b"hello world!?")).unwrap(), b"hello world!?");
        // a JPEG's size from its SOF0
        let mut j = vec![0xff, 0xd8, 0xff, 0xe0, 0x00, 0x04, 0x00, 0x00, 0xff, 0xc0, 0x00, 0x11, 0x08, 0x04, 0x40, 0x05, 0xb0];
        j.extend_from_slice(&[0u8; 20]);
        j.extend_from_slice(&[0xff, 0xd9]);
        assert_eq!(jpeg_size(&j), Some((1456, 1088)));
        assert_eq!(jpeg_size(b"not a jpeg"), None);
        let units = vec![crate::model::Unit { stdout: Some("/home/vns/Desktop/moj/Basir_HIL/run_outputs/service_logs/basir_service.log".into()), stderr: Some("/home/vns/Desktop/moj/Basir_HIL/run_outputs/service_logs/basir_service.log".into()), ..Default::default() }];
        assert_eq!(service_logs(&units, "/home/vns/Desktop/moj/Basir_HIL"), vec!["run_outputs/service_logs/basir_service.log"]);
        assert_eq!(service_logs(&[], "/x").len(), 2);
    }
}
