//! BASIR onto a new board from a full software copy kept on this computer
//! (`basir_full_<commit>_<date>.tar.zst`: a tar made from `/` on a working board, zstd-compressed;
//! see `~/basir_board_artifacts/*/README.md`).
//!
//! The copy goes the way its README restores it, with every step checked:
//! 1. the archive's md5 on this computer, against its `.md5` file or README when they name one;
//! 2. upload into `~/basir_incoming/` on the board as `.part`, resumed from where an earlier upload
//!    stopped, then the board's own md5 of what arrived is compared with this computer's;
//! 3. the board lists the archive (`probe/basir_restore.py list`): its user must be the board's;
//! 4. what it would replace is kept (`Basir_HIL_*`, `runtime_libs`, ... moved to `.prev_<time>`,
//!    unit files copied to `.basir-<time>`), then `sudo tar -I zstd -xpf` from `/` — without the
//!    old root agent and without unit links that would start things at boot;
//! 5. every file of the archive is checked on disk at its size (`verify`);
//! 6. `Basir_HIL` points at the build; its config folder keeps the flight config and the serial-HIL config
//!    made from it, the rest set aside (`configs::after_install`);
//! 7. the units are enabled and started.
//!
//! Progress is the map copy's (`maptransfer::Progress`) with these phases: `md5`, `upload`,
//! `board_md5`, `list`, `extract`, `verify`, `configs`, `enable`.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::AsyncWriteExt;
use tokio::sync::watch;

use crate::error::{Error, Result};
use crate::maptransfer::Progress;
use crate::ssh::{shell_quote, Session};

pub const SCRIPT: &str = include_str!("../../../probe/basir_restore.py");

/// What `tar --exclude` leaves out (the same list as the board script's `EXCLUDES`).
pub const EXCLUDES: &[&str] = &["etc/systemd/system/basir-agent.service", "opt/basir-agent", "etc/systemd/system/*.wants/*"];

/// A software copy on this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalArchive {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
    pub mtime_unix: u64,
    /// From `<archive>.md5`, or the README next to it that names this file with its md5.
    pub expected_md5: Option<String>,
    /// The commit in the name (`basir_full_06314e5_...` -> `06314e5`).
    pub commit: Option<String>,
}

fn is_md5(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The md5 a copy should have: `<archive>.md5` (md5sum format) or a README line naming the file and
/// an md5 (`... is 5.6 GB, md5 `be0d...``).
pub fn expected_md5_for(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_string_lossy().to_string();
    let side = PathBuf::from(format!("{}.md5", path.display()));
    if let Ok(t) = std::fs::read_to_string(&side) {
        if let Some(tok) = t.split_whitespace().next().filter(|t| is_md5(t)) {
            return Some(tok.to_ascii_lowercase());
        }
    }
    let readme = path.parent()?.join("README.md");
    let t = std::fs::read_to_string(readme).ok()?;
    for para in t.split("\n\n") {
        if !para.contains(&name) {
            continue;
        }
        let low = para.to_ascii_lowercase();
        let mut rest = low.as_str();
        while let Some(pos) = rest.find("md5") {
            let after = &rest[pos + 3..];
            let tok: String = after.chars().skip_while(|c| !c.is_ascii_hexdigit()).take_while(|c| c.is_ascii_hexdigit()).collect();
            if is_md5(&tok) {
                return Some(tok);
            }
            rest = after;
        }
    }
    None
}

fn commit_of(name: &str) -> Option<String> {
    let rest = name.strip_prefix("basir_full_")?;
    let c: String = rest.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    (c.len() >= 7).then_some(c)
}

/// One archive file, described.
pub fn describe(path: &Path) -> Option<LocalArchive> {
    let md = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    let name = path.file_name()?.to_string_lossy().to_string();
    Some(LocalArchive {
        path: path.to_path_buf(),
        commit: commit_of(&name),
        name,
        size: md.len(),
        mtime_unix: md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0),
        expected_md5: expected_md5_for(path),
    })
}

/// The full software copies on this computer: `basir_full_*.tar.zst` in `~/basir_board_artifacts/*/`
/// and in `extra` folders (or `extra` files). Newest first.
pub fn find_local(extra: &[PathBuf]) -> Vec<LocalArchive> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let base = PathBuf::from(home).join("basir_board_artifacts");
        if let Ok(rd) = std::fs::read_dir(&base) {
            dirs.extend(rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
        }
    }
    let mut out: Vec<LocalArchive> = Vec::new();
    for e in extra {
        if e.is_file() {
            out.extend(describe(e));
        } else {
            dirs.push(e.clone());
        }
    }
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for f in rd.flatten() {
            let n = f.file_name().to_string_lossy().to_string();
            if n.starts_with("basir_full_") && n.ends_with(".tar.zst") {
                out.extend(describe(&f.path()));
            }
        }
    }
    out.sort_by(|a, b| b.mtime_unix.cmp(&a.mtime_unix).then(a.path.cmp(&b.path)));
    out.dedup_by(|a, b| a.path == b.path);
    out
}

/// What a restore would do on one board, for the operator to read before it starts.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchivePlan {
    /// Board key.
    pub to: String,
    pub archive: LocalArchive,
    pub user: String,
    pub home: String,
    /// `<home>/basir_incoming/<name>`.
    pub remote_path: String,
    /// Free bytes on the board's `/`.
    pub free: Option<u64>,
    /// About what the copy needs on the board: the archive plus about three times it unpacked.
    pub need: u64,
    pub same_l4t_hint: Option<String>,
    /// The commands, as they will run (the archive name abbreviated).
    pub commands: Vec<String>,
}

/// Plan text: the commands the restore runs.
pub fn commands(remote: &str, units_hint: &str) -> Vec<String> {
    let excl: String = EXCLUDES.iter().map(|e| format!(" --exclude={}", shell_quote(e))).collect();
    vec![
        format!("md5sum {remote}  (= this computer's md5)"),
        format!("python3 basir_restore.py list {remote}"),
        format!("python3 basir_restore.py aside {remote} / <time>"),
        format!("sudo tar -I zstd -xpf {remote} -C /{excl}"),
        format!("python3 basir_restore.py verify {remote} /"),
        "ln -sfn <build> ~/Desktop/moj/Basir_HIL".to_string(),
        "<build>/config: the flight config + serial_hil_dataset.cfg made from it; the rest -> ~/Desktop/moj/.config_archive/<build>_<time>/".to_string(),
        format!("sudo systemctl daemon-reload && sudo systemctl enable {units_hint} && sudo sh -c '{}'", crate::actions::restart_bridge_and_basir()),
    ]
}

/// How the restore gets root on the board.
#[derive(Debug, Clone)]
pub enum Root {
    /// `sudo -S` with this password.
    Sudo(String),
    /// Tests: run the "root" commands as the login user, under `Spec::root`.
    AsUser,
}

#[derive(Debug, Clone)]
pub struct Spec {
    pub id: String,
    pub archive: LocalArchive,
    /// Where the archive goes on the board (a file path).
    pub remote_path: String,
    /// The extraction root: `/` on a board; a test folder in tests.
    pub root: String,
    /// The board's login user: the archive's `home/<user>` must be this one.
    pub user: String,
    pub root_access: Root,
    pub enable_units: bool,
    /// Delete the uploaded archive after a verified restore.
    pub delete_archive: bool,
    pub stamp: String,
}

/// Only plain absolute paths go into a command line.
pub fn plain_path(p: &str) -> Result<&str> {
    if p.starts_with('/') && !p.contains("..") && p.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+@".contains(c)) {
        Ok(p)
    } else {
        Err(Error::Other(format!("refusing an unusual path: {p}")))
    }
}

fn set_phase(p: &mut Progress, phase: &str, total: u64) {
    p.phase = phase.into();
    p.bytes = 0;
    p.bytes_total = total;
    p.rate_bps = 0.0;
    p.eta_s = None;
}

fn fail(p: &mut Progress, e: impl Into<String>) {
    p.state = "failed".into();
    p.error = Some(e.into());
}

async fn script(session: &Session, args: &str, timeout: Duration) -> Result<Value> {
    let out = session.exec(&format!("python3 -I -B - {args}"), Some(SCRIPT.as_bytes()), timeout).await?;
    serde_json::from_slice::<Value>(&out.stdout).map_err(|_| Error::Other(format!("basir_restore.py {}: {}", args.split_whitespace().next().unwrap_or(""), out.stderr_text().trim())))
}

/// The folders above the archive's entries in the user's home are the user's: tar, run as root, makes missing
/// ones root's (a fresh board has no ~/Desktop/moj; a folder just moved aside, e.g. ~/Desktop/moj/libs, is
/// missing again), and the user could then not move or write in them.
async fn own_parents(session: &Session, spec: &Spec, rq: &str, root_q: &str, root: &str) -> Result<()> {
    if !spec.user.is_empty() && spec.user.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) {
        let par = script(session, &format!("parents {rq} {root_q} {}", shell_quote(&spec.user)), Duration::from_secs(1800)).await?;
        if par["ok"].as_bool() != Some(true) {
            return Err(Error::Other(format!("parents: {}", par["error"].as_str().unwrap_or("failed"))));
        }
        let dirs: Vec<String> = par["dirs"].as_array().map(|v| v.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        if !dirs.is_empty() {
            let mut cmd = String::from("set -e; ");
            for d in &dirs {
                let f = shell_quote(&format!("{root}/{d}"));
                cmd.push_str(&format!("mkdir -p {f}; "));
                if matches!(spec.root_access, Root::Sudo(_)) {
                    cmd.push_str(&format!("chown {}: {f}; ", spec.user));
                }
            }
            as_root(session, &spec.root_access, &cmd, Duration::from_secs(120)).await?;
        }
    }
    Ok(())
}

/// The user's folders the archive filled: chown -R where anything inside is someone else's.
async fn hand_back(session: &Session, spec: &Spec, root: &str, moj: &str, build: &str) -> Result<()> {
    let user = &spec.user;
    if !matches!(spec.root_access, Root::Sudo(_)) || user.is_empty() || !user.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) {
        return Ok(());
    }
    let home = format!("/home/{user}");
    let mut dirs: Vec<String> = crate::provision::home_folders(&home).into_iter().map(|d| format!("{root}{d}")).collect();
    if !moj.is_empty() && !build.is_empty() {
        dirs.push(format!("{root}{moj}/{build}"));
    }
    let mut cmd = String::from("set -e; ");
    for d in &dirs {
        let q = shell_quote(d);
        cmd.push_str(&format!("if [ -d {q} ] && [ ! -L {q} ] && [ -n \"$(find {q} ! -user {user} -print -quit 2>/dev/null)\" ]; then chown -R {user}: {q}; echo {q}; fi; "));
    }
    let out = as_root(session, &spec.root_access, &cmd, Duration::from_secs(1800)).await?;
    for l in out.lines().filter(|l| !l.trim().is_empty()) {
        tracing::info!(folder = %l.trim(), "handed back to {user} after the restore");
    }
    Ok(())
}

async fn as_root(session: &Session, access: &Root, command: &str, timeout: Duration) -> Result<String> {
    let out = match access {
        Root::Sudo(pw) => {
            let wrapped = format!("sudo -S -p '' -- sh -c {}", shell_quote(command));
            session.exec(&wrapped, Some(format!("{pw}\n").as_bytes()), timeout).await?
        }
        Root::AsUser => session.exec(&format!("sh -c {}", shell_quote(command)), None, timeout).await?,
    };
    if out.ok() {
        return Ok(out.stdout_text());
    }
    let err = out.stderr_text();
    if err.contains("incorrect password") || err.contains("Sorry, try again") || err.contains("a password is required") {
        return Err(Error::SudoRejected);
    }
    Err(Error::Other(format!("{}: {}", command.split_whitespace().next().unwrap_or(""), err.trim())))
}

/// The md5 of `path`, reading it once and reporting progress (cached for the next time).
fn local_md5(path: &Path, cancel: &watch::Receiver<bool>, tick: &mut dyn FnMut(u64)) -> Result<String> {
    let mut f = std::fs::File::open(path).map_err(|e| Error::Other(format!("{}: {e}", path.display())))?;
    let mut ctx = md5::Context::new();
    let mut buf = vec![0u8; 4 << 20];
    let mut done = 0u64;
    loop {
        if *cancel.borrow() {
            return Err(Error::Other("cancelled".into()));
        }
        let n = f.read(&mut buf).map_err(|e| Error::Other(e.to_string()))?;
        if n == 0 {
            break;
        }
        ctx.consume(&buf[..n]);
        done += n as u64;
        tick(done);
    }
    Ok(format!("{:x}", ctx.compute()))
}

/// Run a restore. The returned progress is the last one reported.
pub async fn run(session: &Session, spec: Spec, cancel: watch::Receiver<bool>, report: &(dyn Fn(&Progress) + Send + Sync)) -> Progress {
    let mut p = Progress { id: spec.id.clone(), state: "running".into(), source: spec.archive.path.display().to_string(), target: format!("{}:{}", session.target.host, spec.remote_path), ..Default::default() };
    match restore(session, &spec, &cancel, &mut p, report).await {
        Ok(()) => {
            p.state = "done".into();
            p.bytes = p.bytes_total;
            p.eta_s = Some(0.0);
        }
        Err(e) if *cancel.borrow() => {
            p.state = "cancelled".into();
            p.error = Some(e.to_string());
        }
        Err(Error::SudoRejected) => fail(&mut p, "sudo.rejected"),
        Err(e) => fail(&mut p, e.to_string()),
    }
    report(&p);
    p
}

async fn restore(session: &Session, spec: &Spec, cancel: &watch::Receiver<bool>, p: &mut Progress, report: &(dyn Fn(&Progress) + Send + Sync)) -> Result<()> {
    let a = &spec.archive;
    let remote = plain_path(&spec.remote_path)?;
    let root = spec.root.trim_end_matches('/').to_string();
    let root_q = shell_quote(if root.is_empty() { "/" } else { &root });
    let rq = shell_quote(remote);
    let part = format!("{remote}.part");
    let pq = shell_quote(&part);

    // 1. md5 here
    set_phase(p, "md5", a.size);
    report(p);
    let path = a.path.clone();
    let c2 = cancel.clone();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<u64>();
    let md5_task = tokio::task::spawn_blocking(move || {
        let mut last = Instant::now();
        local_md5(&path, &c2, &mut |d| {
            if last.elapsed() > Duration::from_millis(250) {
                last = Instant::now();
                let _ = tx.send(d);
            }
        })
    });
    let started = Instant::now();
    let mut md5_task = md5_task;
    let md5 = loop {
        tokio::select! {
            d = rx.recv() => {
                if let Some(d) = d {
                    p.bytes = d;
                    let el = started.elapsed().as_secs_f64().max(0.001);
                    p.rate_bps = d as f64 / el;
                    p.eta_s = Some((a.size.saturating_sub(d)) as f64 / p.rate_bps.max(1.0));
                    report(p);
                }
            }
            r = &mut md5_task => break r.map_err(|e| Error::Other(e.to_string()))??,
        }
    };
    if let Some(want) = &a.expected_md5 {
        if *want != md5 {
            return Err(Error::Other(format!("archive_md5:{md5}:{want}")));
        }
    }
    p.meta = Some(format!("md5 {md5}"));

    // 2. upload (resumed), unless the board already has it whole
    let have = session
        .exec(&format!("mkdir -p \"$(dirname {rq})\" && {{ stat -c %s {rq} 2>/dev/null || echo -; }} && {{ stat -c %s {pq} 2>/dev/null || echo -; }}"), None, Duration::from_secs(20))
        .await?;
    let text = have.stdout_text();
    let mut sizes = text.lines().map(|l| l.trim().parse::<u64>().ok());
    let (final_size, part_size) = (sizes.next().flatten(), sizes.next().flatten());
    let mut uploaded = false;
    if final_size == Some(a.size) {
        set_phase(p, "board_md5", a.size);
        report(p);
        let m = session.exec(&format!("md5sum {rq}"), None, Duration::from_secs(1800)).await?;
        if m.stdout_text().split_whitespace().next() == Some(md5.as_str()) {
            uploaded = true;
            p.kept = 1;
        }
    }
    if !uploaded {
        let offset = match part_size {
            Some(s) if s <= a.size && final_size.is_none() => s,
            _ => 0,
        };
        set_phase(p, "upload", a.size);
        p.bytes = offset;
        report(p);
        let redirect = if offset == 0 { ">" } else { ">>" };
        let mut proc = session.spawn(&format!("cat {redirect} {pq}")).await?;
        let mut w = proc.stdin();
        let mut f = std::fs::File::open(&a.path).map_err(|e| Error::Other(e.to_string()))?;
        f.seek(SeekFrom::Start(offset)).map_err(|e| Error::Other(e.to_string()))?;
        let mut buf = vec![0u8; 1 << 20];
        let t0 = Instant::now();
        let mut last = Instant::now();
        let mut sent = offset;
        loop {
            if *cancel.borrow() {
                drop(w);
                proc.kill().await;
                return Err(Error::Other("cancelled".into()));
            }
            let n = f.read(&mut buf).map_err(|e| Error::Other(e.to_string()))?;
            if n == 0 {
                break;
            }
            w.write_all(&buf[..n]).await.map_err(|e| Error::Ssh(e.to_string()))?;
            sent += n as u64;
            if last.elapsed() > Duration::from_millis(250) {
                last = Instant::now();
                p.bytes = sent;
                p.rate_bps = (sent - offset) as f64 / t0.elapsed().as_secs_f64().max(0.001);
                p.eta_s = Some((a.size - sent) as f64 / p.rate_bps.max(1.0));
                report(p);
            }
        }
        w.flush().await.map_err(|e| Error::Ssh(e.to_string()))?;
        drop(w);
        proc.close_stdin().await?;
        let code = proc.finish().await;
        if code != Some(0) {
            return Err(Error::Other(format!("upload: {}", proc.stderr_text().trim())));
        }
        p.bytes = sent;
        p.sent = 1;
        report(p);
        set_phase(p, "board_md5", a.size);
        report(p);
        let m = session.exec(&format!("md5sum {pq}"), None, Duration::from_secs(1800)).await?;
        let got = m.stdout_text().split_whitespace().next().unwrap_or("").to_string();
        if got != md5 {
            // a damaged upload is not resumed from: the next try starts over
            let _ = session.exec(&format!("rm -f {pq}"), None, Duration::from_secs(20)).await;
            return Err(Error::Other(format!("upload_md5:{got}:{md5}")));
        }
        let mv = session.exec(&format!("mv -f {pq} {rq}"), None, Duration::from_secs(20)).await?;
        if !mv.ok() {
            return Err(Error::Other(mv.stderr_text()));
        }
    }
    p.verified = 1;

    // 3. what it holds; the user must be the board's
    set_phase(p, "list", 0);
    report(p);
    let list = script(session, &format!("list {rq}"), Duration::from_secs(1800)).await?;
    if list["ok"].as_bool() != Some(true) {
        return Err(Error::Other(list["error"].as_str().unwrap_or("list failed").to_string()));
    }
    let users: Vec<String> = list["users"].as_array().map(|v| v.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    if !users.is_empty() && !users.iter().any(|u| u == &spec.user) {
        return Err(Error::Other(format!("archive_user:{}:{}", users.join(","), spec.user)));
    }
    let build = list["builds"].as_array().and_then(|b| b.first()).cloned().unwrap_or(Value::Null);
    let build_name = build["name"].as_str().unwrap_or("").to_string();
    let moj = build["moj"].as_str().unwrap_or("").to_string();
    let units: Vec<String> = list["units"].as_array().map(|v| v.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    let total = list["bytes"].as_u64().unwrap_or(0);
    p.files_total = list["files"].as_u64().unwrap_or(0);
    let mut configs_note: Option<crate::configs::Outcome> = None;

    // 4. keep what it replaces, then extract
    set_phase(p, "extract", total);
    report(p);
    let stamp = &spec.stamp;
    // the user's folders before the moves (an earlier copy may have left ~/Desktop/moj root's) and after them
    own_parents(session, spec, &rq, &root_q, &root).await?;
    let aside = script(session, &format!("aside {rq} {root_q} {}", shell_quote(stamp)), Duration::from_secs(1800)).await?;
    if aside["ok"].as_bool() != Some(true) {
        return Err(Error::Other(format!("aside: {}", aside["error"].as_str().unwrap_or("failed"))));
    }
    own_parents(session, spec, &rq, &root_q, &root).await?;
    let mut cmd = String::from("set -e; ");
    for u in units.iter().filter(|u| u.bytes().all(|b| b.is_ascii_alphanumeric() || b"@._-".contains(&b))) {
        let f = shell_quote(&format!("{}/etc/systemd/system/{u}", root));
        cmd.push_str(&format!("if [ -e {f} ]; then cp -a {f} {f}.basir-{stamp}; fi; "));
    }
    let excl: String = EXCLUDES.iter().map(|e| format!(" --exclude={}", shell_quote(e))).collect();
    let owner = if matches!(spec.root_access, Root::AsUser) { " --no-same-owner" } else { "" };
    cmd.push_str(&format!("tar -I zstd -xpf {rq} -C {root_q}{owner}{excl}"));
    as_root(session, &spec.root_access, &cmd, Duration::from_secs(3600)).await?;
    p.bytes = total;
    report(p);
    // an archive made with sudo carries root's folders in the user's home (~/hil_bench, ~/Desktop/moj/libs
    // were root's on the first A603): they are handed back, the whole folder when anything in it is not the user's
    hand_back(session, spec, &root, &moj, &build_name).await?;

    // 5. every file at its size
    set_phase(p, "verify", p.files_total);
    report(p);
    let v = script(session, &format!("verify {rq} {root_q}"), Duration::from_secs(1800)).await?;
    p.files_done = v["checked"].as_u64().unwrap_or(0);
    if v["ok"].as_bool() != Some(true) {
        return Err(Error::Other(format!(
            "verify:{}:{}:{}",
            v["missing"].as_u64().unwrap_or(0),
            v["mismatched"].as_u64().unwrap_or(0),
            v["first_missing"].as_array().and_then(|x| x.first()).and_then(|x| x.as_str()).unwrap_or("")
        )));
    }

    // 6. the service runs the build, at boot too; its config folder keeps its two configs
    set_phase(p, "configs", 0);
    report(p);
    if !build_name.is_empty() && !moj.is_empty() {
        // the files the units append to, made as the user first: systemd would make missing ones as root,
        // and the run script's own `>>` into them would then be refused
        let d = shell_quote(&format!("{root}{moj}/{build_name}/run_outputs/service_logs"));
        let logs = format!("d={d}; mkdir -p \"$d\" && for f in basir_service.log masih_bridge.log; do [ -e \"$d/$f\" ] || {{ : > \"$d/.$f.station-new\" && mv \"$d/.$f.station-new\" \"$d/$f\"; }}; done");
        let r = session.exec(&logs, None, Duration::from_secs(30)).await?;
        if !r.ok() {
            tracing::warn!("service logs: {}", r.stderr_text().trim());
        }
        let dir = shell_quote(&format!("{root}{moj}"));
        let b = shell_quote(&build_name);
        let link = format!("cd {dir} && ln -sfn {b} Basir_HIL && echo \"$(date '+%F %T') -> {build_name} (restored from {} by BASIR Station)\" >> basir_symlink_history.txt", a.name.replace(['"', '$', '`', '\\'], ""));
        let r = session.exec(&link, None, Duration::from_secs(30)).await?;
        if !r.ok() {
            return Err(Error::Other(format!("link: {}", r.stderr_text().trim())));
        }
        // the archive brings every config of its build (BASIR's git holds dozens): the flight config, the
        // serial-HIL config made from it, and nothing else stays in config/ (the rest is set aside, not deleted)
        let fake = (!root.is_empty() && root != "/").then(|| root.clone());
        match crate::configs::after_install(session, fake, &build_name, "station").await {
            Ok(o) => configs_note = Some(o),
            Err(e) => tracing::warn!("configs after the restore: {e}"),
        }
    }
    set_phase(p, "enable", 0);
    report(p);
    if spec.enable_units {
        let mine: Vec<&str> = ["basir-bridge.service", "basir-hil.service"].into_iter().filter(|u| units.iter().any(|x| x == u)).collect();
        if !mine.is_empty() {
            let cmd = format!("systemctl daemon-reload && systemctl enable {} && {{ {}; }}", mine.join(" "), crate::actions::restart_bridge_and_basir());
            as_root(session, &spec.root_access, &cmd, Duration::from_secs(120)).await?;
        }
    }
    if spec.delete_archive {
        let _ = session.exec(&format!("rm -f {rq}"), None, Duration::from_secs(30)).await;
    }
    let configs = configs_note
        .map(|o| format!(" · configs: {} + {}, {} set aside", o.flight.unwrap_or_else(|| "-".into()), o.hil.map(|h| format!("{} ({h})", crate::configs::HIL_NAME)).unwrap_or_else(|| format!("no serial HIL ({})", o.hil_why.unwrap_or_default())), o.archived))
        .unwrap_or_default();
    p.meta = Some(format!("Basir_HIL -> {build_name} · md5 {md5}{configs}"));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expected_md5_from_readme_or_sidecar() {
        let d = std::env::temp_dir().join(format!("station-restore-md5-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let a = d.join("basir_full_06314e5_20261017.tar.zst");
        std::fs::write(&a, b"x").unwrap();
        assert_eq!(expected_md5_for(&a), None);
        std::fs::write(
            d.join("README.md"),
            "# BASIR\n\n`basir_full_06314e5_20261017.tar.zst` is 5.6 GB, md5 `be0d317260272c6229ee5e2944188833`. It is a tar.\n\nOther `fast_deploy.tar.zst` md5 `00000000000000000000000000000000`.\n",
        )
        .unwrap();
        assert_eq!(expected_md5_for(&a).as_deref(), Some("be0d317260272c6229ee5e2944188833"));
        std::fs::write(d.join("basir_full_06314e5_20261017.tar.zst.md5"), "ABCDEFabcdef0123456789abcdef0123  basir_full_06314e5_20261017.tar.zst\n").unwrap();
        assert_eq!(expected_md5_for(&a).as_deref(), Some("abcdefabcdef0123456789abcdef0123"));
        let l = describe(&a).unwrap();
        assert_eq!(l.commit.as_deref(), Some("06314e5"));
        assert_eq!(l.size, 1);
        assert_eq!(find_local(&[d.clone()]).iter().filter(|x| x.path == a).count(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_commands_leave_out_the_root_agent() {
        let c = commands("/home/vns/basir_incoming/x.tar.zst", "basir-bridge.service basir-hil.service");
        let tar = c.iter().find(|l| l.starts_with("sudo tar")).unwrap();
        assert!(tar.contains("--exclude=etc/systemd/system/basir-agent.service"));
        assert!(tar.contains("--exclude='etc/systemd/system/*.wants/*'"));
        assert!(tar.contains("-C /"));
        // the restart never waits basir-bridge's 90 s stop timeout
        let restart = c.last().unwrap();
        assert!(restart.contains("timeout 5 systemctl stop basir-bridge.service || systemctl kill --signal=SIGKILL basir-bridge.service"), "{restart}");
        assert!(!restart.contains("systemctl restart basir-bridge"), "{restart}");
    }
}
