//! Running a generated script as root on this computer (the kit preparation, the flash) and
//! following it: the script prints `== step N/M: label`, `== done` or `== failed ...`, and the
//! flash step adds `l4t_initrd_flash.sh`'s own lines, which say how far the flash itself is.
//!
//! Root comes from `pkexec` (the desktop's own password dialog; the Station never sees the
//! password). Tests use `Runner::Direct`, which runs the script as the current user.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;

use crate::flash;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Runner {
    /// `pkexec /bin/bash <script>`: root after the desktop's password dialog.
    Pkexec,
    /// `bash <script>` as this user (tests; or a Station already running as root).
    Direct,
}

/// `pkexec` is installed (Ubuntu has it with the desktop).
pub fn pkexec_available() -> bool {
    cfg!(unix) && ["/usr/bin/pkexec", "/bin/pkexec"].iter().any(|p| Path::new(p).is_file())
}

/// Lines kept for the UI's log view.
pub const TAIL: usize = 60;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct JobProgress {
    pub id: String,
    /// `kit` or `flash`.
    pub kind: String,
    /// running | done | failed
    pub state: String,
    pub step: u32,
    pub total: u32,
    pub label: String,
    /// How far the flash itself is (0..1), from `l4t_initrd_flash.sh`'s lines, during the flash step.
    pub sub: Option<f64>,
    /// A code for the flash phase (`images`, `boot`, `qspi`, `gpt`, `app`, `verify`).
    pub phase: Option<String>,
    /// The last lines of output.
    pub lines: Vec<String>,
    pub script: String,
    pub error: Option<String>,
    pub exit_code: Option<i32>,
    pub started_unix: f64,
    pub ended_unix: Option<f64>,
    /// The flash reported success in its own words (`Flash is successful`).
    pub flash_ok: bool,
}

impl JobProgress {
    /// Overall fraction 0..1: whole steps, plus the flash's own progress within its step.
    /// Overall fraction 0..1. The flash itself (the flash job's last step) is most of the time and
    /// gets 85 % of the bar; the UI computes the same.
    pub fn fraction(&self) -> f64 {
        if self.state == "done" {
            return 1.0;
        }
        if self.total == 0 || self.step == 0 {
            return 0.0;
        }
        if self.kind == "flash" && self.total > 1 {
            let prep = 0.15;
            return if self.step < self.total {
                prep * f64::from(self.step - 1) / f64::from(self.total - 1)
            } else {
                prep + (1.0 - prep) * self.sub.unwrap_or(0.0)
            };
        }
        let base = f64::from(self.step.saturating_sub(1)) / f64::from(self.total);
        base + self.sub.unwrap_or(0.0) / f64::from(self.total)
    }
}

/// `l4t_initrd_flash.sh` lines and how far the flash is when they appear.
const FLASH_MARKS: &[(&str, &str, f64)] = &[
    ("Create folder to store images to flash", "images", 0.03),
    ("Generate image for internal storage devices", "images", 0.08),
    ("Generate image for external storage devices", "images", 0.22),
    ("Generate images to be flashed", "images", 0.30),
    ("Create flash environment", "boot", 0.38),
    ("Waiting for target to boot-up", "boot", 0.42),
    ("Device has booted into initrd", "boot", 0.48),
    ("Successfully flash the qspi", "qspi", 0.58),
    ("Successfully create gpt for external device", "gpt", 0.62),
    ("Writing APP partition", "app", 0.66),
    ("Writing APP", "app", 0.66),
    ("Successfully flash the external device", "verify", 0.95),
    ("Flash is successful", "verify", 1.0),
];

/// What `l4t_initrd_flash.sh` prints when the flash went wrong.
const FLASH_FAILURES: &[&str] = &[
    "Flash complete (WITH FAILURES)",
    "Device failed to boot to the initrd flash kernel",
    "Command failed: ping6",
    "Flash failure",
    "flash failed",
];

/// The flash's own progress from one of its lines: (phase, fraction).
pub fn flash_mark(line: &str) -> Option<(&'static str, f64)> {
    FLASH_MARKS.iter().find(|(m, _, _)| line.contains(m)).map(|(_, p, f)| (*p, *f))
}

/// A line that says the flash failed.
pub fn flash_failure(line: &str) -> bool {
    FLASH_FAILURES.iter().any(|m| line.contains(m))
}

/// Feed one output line into the progress. Returns true when something the UI shows changed.
pub fn apply_line(p: &mut JobProgress, line: &str) -> bool {
    let line = line.trim_end();
    if line.is_empty() {
        return false;
    }
    p.lines.push(line.chars().take(400).collect());
    if p.lines.len() > TAIL {
        let cut = p.lines.len() - TAIL;
        p.lines.drain(..cut);
    }
    if let Some((n, m, label)) = flash::parse_progress(line) {
        p.step = n;
        p.total = m;
        p.label = label;
        p.sub = None;
        p.phase = None;
    } else if flash::is_done_line(line) {
        p.state = "done".into();
        p.sub = None;
    } else if flash::is_failed_line(line) {
        p.state = "failed".into();
        p.error = Some(line.trim().trim_start_matches("== ").to_string());
    } else if p.kind == "flash" {
        if let Some((phase, f)) = flash_mark(line) {
            if p.sub.is_none_or(|s| f >= s) {
                p.sub = Some(f);
                p.phase = Some(phase.into());
            }
            if f >= 1.0 {
                p.flash_ok = true;
            }
        } else if flash_failure(line) && p.error.is_none() {
            p.error = Some(line.trim().to_string());
        }
    } else if line.trim_start().starts_with("ERROR:") && p.error.is_none() {
        p.error = Some(line.trim().trim_start_matches("ERROR:").trim().to_string());
    }
    true
}

/// Run `script` and report every change. Returns the final progress. The script's own exit status
/// decides done or failed when it printed neither line (pkexec's 126 is a dismissed dialog).
pub async fn run(id: &str, kind: &str, script: &Path, runner: Runner, report: Arc<dyn Fn(&JobProgress) + Send + Sync>) -> JobProgress {
    let mut p = JobProgress {
        id: id.into(),
        kind: kind.into(),
        state: "running".into(),
        script: script.display().to_string(),
        started_unix: crate::probe::now_unix(),
        ..Default::default()
    };
    report(&p);
    let mut cmd = match runner {
        Runner::Pkexec => {
            let mut c = tokio::process::Command::new("pkexec");
            c.arg("/bin/bash").arg(script);
            c
        }
        Runner::Direct => {
            let mut c = tokio::process::Command::new("bash");
            c.arg(script);
            c
        }
    };
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(false);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            p.state = "failed".into();
            p.error = Some(format!("cannot start {}: {e}", if runner == Runner::Pkexec { "pkexec" } else { "bash" }));
            p.ended_unix = Some(crate::probe::now_unix());
            report(&p);
            return p;
        }
    };
    let mut out = child.stdout.take().expect("piped");
    let mut err = child.stderr.take().expect("piped");
    let err_task = tokio::spawn(async move {
        let mut b = Vec::new();
        let _ = err.read_to_end(&mut b).await;
        String::from_utf8_lossy(&b).to_string()
    });
    let mut buf = vec![0u8; 16384];
    let mut pending: Vec<u8> = Vec::new();
    loop {
        let n = match out.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        pending.extend_from_slice(&buf[..n]);
        let mut changed = false;
        // flash tools redraw progress bars with \r: a carriage return ends a line too
        while let Some(pos) = pending.iter().position(|b| *b == b'\n' || *b == b'\r') {
            let line: Vec<u8> = pending.drain(..=pos).collect();
            changed |= apply_line(&mut p, &String::from_utf8_lossy(&line));
        }
        if pending.len() > 8192 {
            let line: Vec<u8> = std::mem::take(&mut pending);
            changed |= apply_line(&mut p, &String::from_utf8_lossy(&line));
        }
        if changed {
            report(&p);
        }
    }
    if !pending.is_empty() {
        apply_line(&mut p, &String::from_utf8_lossy(&pending));
    }
    let status = child.wait().await.ok();
    let stderr = err_task.await.unwrap_or_default();
    for l in stderr.lines() {
        apply_line(&mut p, l);
    }
    p.exit_code = status.and_then(|s| s.code());
    let ok_exit = status.map(|s| s.success()).unwrap_or(false);
    if p.state == "running" {
        p.state = if ok_exit { "done" } else { "failed" }.into();
    }
    if p.state == "done" && !ok_exit {
        // a `== done` from a script that then failed is not success
        p.state = "failed".into();
    }
    if p.state == "failed" && p.error.is_none() {
        p.error = Some(match (runner, p.exit_code) {
            (Runner::Pkexec, Some(126)) => "auth.dismissed".into(),
            (Runner::Pkexec, Some(127)) => "auth.denied".into(),
            (_, c) => format!("exit {}", c.map(|c| c.to_string()).unwrap_or_else(|| "?".into())),
        });
    }
    p.ended_unix = Some(crate::probe::now_unix());
    report(&p);
    p
}

/// Where the Station writes its root scripts: `<data>/flash`.
pub fn script_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("flash")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn lines_move_the_progress() {
        let mut p = JobProgress { kind: "flash".into(), state: "running".into(), ..Default::default() };
        assert!(apply_line(&mut p, "== step 10/10: Flash the board"));
        assert_eq!((p.step, p.total), (10, 10));
        assert!((p.fraction() - 0.15).abs() < 1e-9, "the flash step starts at 15 %");
        apply_line(&mut p, "Generate image for external storage devices");
        assert_eq!(p.phase.as_deref(), Some("images"));
        apply_line(&mut p, "[ 512.3 ] Successfully flash the qspi");
        assert_eq!(p.phase.as_deref(), Some("qspi"));
        assert!((p.fraction() - (0.15 + 0.85 * 0.58)).abs() < 1e-9);
        // an earlier marker repeated later never moves the bar back
        apply_line(&mut p, "Generate image for internal storage devices");
        assert_eq!(p.phase.as_deref(), Some("qspi"));
        assert!(!p.flash_ok);
        apply_line(&mut p, "Flash is successful");
        assert!(p.flash_ok);
        apply_line(&mut p, "== done");
        assert_eq!(p.state, "done");
        assert_eq!(p.fraction(), 1.0);
        let mut q = JobProgress { kind: "flash".into(), state: "running".into(), ..Default::default() };
        apply_line(&mut q, "Flash complete (WITH FAILURES)");
        assert_eq!(q.error.as_deref(), Some("Flash complete (WITH FAILURES)"));
        apply_line(&mut q, "== failed at step 10/10: Flash the board (exit 1), log: /x.log");
        assert_eq!(q.state, "failed");
        for i in 0..(TAIL + 5) {
            apply_line(&mut q, &format!("line {i}"));
        }
        assert_eq!(q.lines.len(), TAIL);
        assert!(!apply_line(&mut q, "   "));
    }

    #[test]
    fn kit_errors_are_caught() {
        let mut p = JobProgress { kind: "kit".into(), state: "running".into(), ..Default::default() };
        apply_line(&mut p, "  ERROR: md5 of x is not y: download it again");
        assert_eq!(p.error.as_deref(), Some("md5 of x is not y: download it again"));
        // flash markers mean nothing in a kit job
        apply_line(&mut p, "Flash is successful");
        assert!(!p.flash_ok);
    }

    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, body).unwrap();
        p
    }

    // root jobs run a bash script through pkexec, on Linux only
    #[cfg(unix)]
    #[tokio::test]
    async fn a_script_is_followed_to_the_end() {
        let dir = std::env::temp_dir().join(format!("station-rootjob-{}", std::process::id()));
        let ok = script(&dir, "ok.sh", "echo '== step 1/2: one'\nprintf 'progress 10%%\\rprogress 90%%\\r\\n'\necho '== step 2/2: two'\necho '== done'\n");
        let seen = Arc::new(Mutex::new(Vec::<(u32, String)>::new()));
        let s2 = seen.clone();
        let p = run("j1", "kit", &ok, Runner::Direct, Arc::new(move |p: &JobProgress| s2.lock().unwrap().push((p.step, p.state.clone())))).await;
        assert_eq!(p.state, "done", "{p:?}");
        assert_eq!((p.step, p.total), (2, 2));
        assert!(p.lines.iter().any(|l| l == "progress 90%"), "{:?}", p.lines);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.first().unwrap().1, "running");
        assert!(seen.iter().any(|(s, _)| *s == 2));
        assert_eq!(seen.last().unwrap().1, "done");
        // exit status decides when the script says nothing, and a `== done` followed by a failure fails
        let bad = script(&dir, "bad.sh", "echo '== step 1/3: one'\necho oops >&2\nexit 3\n");
        let p = run("j2", "kit", &bad, Runner::Direct, Arc::new(|_: &JobProgress| {})).await;
        assert_eq!(p.state, "failed");
        assert_eq!(p.exit_code, Some(3));
        assert_eq!(p.error.as_deref(), Some("exit 3"));
        assert!(p.lines.iter().any(|l| l == "oops"));
        let liar = script(&dir, "liar.sh", "echo '== done'\nexit 1\n");
        assert_eq!(run("j3", "kit", &liar, Runner::Direct, Arc::new(|_: &JobProgress| {})).await.state, "failed");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
