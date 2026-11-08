//! Running the embedded probe on a board and reading its answer.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::model::ProbeReport;
use crate::ssh::{Session, shell_quote};

/// The probe itself, compiled into the station: nothing is installed on the board.
pub const SCRIPT: &str = include_str!("../../../probe/basir_probe.py");

/// `PROBE_VERSION` of the embedded script.
pub fn script_version() -> &'static str {
    SCRIPT
        .lines()
        .find_map(|l| l.strip_prefix("PROBE_VERSION = \""))
        .and_then(|l| l.strip_suffix('"'))
        .unwrap_or("?")
}

pub const QUICK: &[&str] = &["identity", "health", "services", "processes", "runtime"];
pub const FULL: &[&str] = &["identity", "health", "services", "processes", "runtime", "devices", "builds", "data", "runs"];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Request {
    pub sections: Vec<String>,
    pub deep: bool,
    pub configs: Vec<String>,
    pub analyze_runs: Vec<String>,
    /// Recordings whose map coverage to check, with the tile folder and DEM to check against.
    pub coverage: Vec<String>,
    pub tiles_root: String,
    pub dem_path: String,
    pub logs: Vec<String>,
    pub files: Vec<String>,
    /// Folders whose size (bytes, files, images) and last write to measure (recordings to delete).
    pub sizes: Vec<String>,
    /// Paths to look at: on the board, a file or a folder (a recording and map before a config names them).
    pub stats: Vec<String>,
    /// Section `hil_datasets` looks at these frame tables only (none: every dataset on the board).
    pub hil_datasets: Vec<String>,
    pub log_lines: u32,
    pub budget_s: f64,
    /// Read the filesystem under this folder (tests: a fake board).
    pub root: Option<String>,
}

impl Default for Request {
    fn default() -> Self {
        Request::quick()
    }
}

impl Request {
    /// Health refresh: a few hundred milliseconds on a Jetson, cheap enough every few seconds.
    pub fn quick() -> Self {
        Request {
            sections: QUICK.iter().map(|s| s.to_string()).collect(),
            deep: false,
            configs: vec![],
            analyze_runs: vec![],
            coverage: vec![],
            tiles_root: String::new(),
            dem_path: String::new(),
            logs: vec![],
            files: vec![],
            sizes: vec![],
            stats: vec![],
            hil_datasets: vec![],
            log_lines: 200,
            budget_s: 10.0,
            root: None,
        }
    }

    /// Everything, binaries scanned and hashed: once per connect and on demand.
    pub fn full() -> Self {
        Request { sections: FULL.iter().map(|s| s.to_string()).collect(), deep: true, budget_s: 40.0, ..Request::quick() }
    }

    /// Only the extras (configs, run analyses, log tails), with no section.
    pub fn extras() -> Self {
        Request { sections: vec![], ..Request::quick() }
    }

    pub fn args(&self) -> Vec<String> {
        let mut a = vec!["--sections".to_string(), self.sections.join(",")];
        if self.sections.is_empty() {
            a[1] = "none".into();
        }
        if self.deep {
            a.push("--deep".into());
        }
        for c in &self.configs {
            a.push("--config".into());
            a.push(c.clone());
        }
        for r in &self.analyze_runs {
            a.push("--analyze-run".into());
            a.push(r.clone());
        }
        for c in &self.coverage {
            a.push("--coverage".into());
            a.push(c.clone());
        }
        if !self.coverage.is_empty() {
            a.push("--tiles-root".into());
            a.push(self.tiles_root.clone());
            a.push("--dem-path".into());
            a.push(self.dem_path.clone());
        }
        for l in &self.logs {
            a.push("--log".into());
            a.push(l.clone());
        }
        for f in &self.files {
            a.push("--file".into());
            a.push(f.clone());
        }
        for d in &self.sizes {
            a.push("--size".into());
            a.push(d.clone());
        }
        for d in &self.stats {
            a.push("--stat".into());
            a.push(d.clone());
        }
        for d in &self.hil_datasets {
            a.push("--hil-dataset".into());
            a.push(d.clone());
        }
        if let Some(r) = &self.root {
            a.push("--root".into());
            a.push(r.clone());
        }
        if !self.logs.is_empty() {
            a.push("--log-lines".into());
            a.push(self.log_lines.to_string());
        }
        a.push("--budget-s".into());
        a.push(format!("{:.0}", self.budget_s.max(1.0)));
        a
    }

    /// The remote shell command: low CPU and I/O priority, so a probe never slows BASIR down.
    pub fn command(&self) -> String {
        let args: Vec<String> = self.args().iter().map(|a| shell_quote(a)).collect();
        let py = format!("python3 -I -B - {}", args.join(" "));
        format!(
            "cd / 2>/dev/null; if command -v ionice >/dev/null 2>&1; then exec nice -n 10 ionice -c 3 {py}; \
             else exec nice -n 10 {py}; fi"
        )
    }

    pub fn timeout(&self) -> Duration {
        Duration::from_secs_f64(self.budget_s.max(1.0) + 20.0)
    }
}

pub fn now_unix() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

#[derive(Debug, Clone, Serialize)]
pub struct Outcome {
    pub report: ProbeReport,
    /// Station clock halfway through the call, to measure the board's clock against.
    pub station_mid_unix: f64,
    pub round_trip_ms: u64,
    pub bytes: usize,
}

pub fn parse_output(stdout: &[u8], stderr: &[u8], exit: Option<u32>) -> Result<ProbeReport> {
    if exit == Some(127) {
        return Err(Error::PythonMissing);
    }
    if exit != Some(0) {
        let err = String::from_utf8_lossy(stderr);
        let tail: String = err.lines().rev().take(6).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
        return Err(Error::ProbeFailed { code: exit, stderr: tail });
    }
    ProbeReport::parse(stdout).map_err(|e| Error::ProbeParse(e.to_string()))
}

pub async fn run(session: &Session, req: &Request) -> Result<Outcome> {
    let t0 = now_unix();
    let out = session.exec(&req.command(), Some(SCRIPT.as_bytes()), req.timeout()).await?;
    let t1 = now_unix();
    let report = parse_output(&out.stdout, &out.stderr, out.exit_status)?;
    Ok(Outcome { report, station_mid_unix: (t0 + t1) / 2.0, round_trip_ms: out.elapsed_ms, bytes: out.stdout.len() })
}

/// The latest view of a board: the last full probe with the fresh quick sections laid over it.
pub fn merge(full: &ProbeReport, quick: &ProbeReport) -> ProbeReport {
    let mut m = full.clone();
    if quick.identity.is_some() {
        m.identity = quick.identity.clone();
    }
    if quick.health.is_some() {
        m.health = quick.health.clone();
    }
    if quick.services.is_some() {
        m.services = quick.services.clone();
    }
    if quick.processes.is_some() {
        m.processes = quick.processes.clone();
    }
    if quick.logger.is_some() {
        m.logger = quick.logger.clone();
    }
    if quick.runtime.is_some() {
        m.runtime = quick.runtime.clone();
    }
    for s in QUICK {
        m.errors.remove(*s);
        if let Some(e) = quick.errors.get(*s) {
            m.errors.insert(s.to_string(), e.clone());
        }
    }
    m
}

/// A quick probe says the board rebooted since the full one: builds and configs may have moved.
pub fn rebooted(full: &ProbeReport, quick: &ProbeReport) -> bool {
    let a = full.identity.as_ref().and_then(|i| i.boot_id.as_deref());
    let b = quick.identity.as_ref().and_then(|i| i.boot_id.as_deref());
    matches!((a, b), (Some(a), Some(b)) if a != b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_is_quoted_and_niced() {
        let mut r = Request::full();
        r.configs.push("/media/x/New Volume/a.cfg".into());
        let c = r.command();
        assert!(c.contains("nice -n 10 ionice -c 3 python3 -I -B - --sections"), "{c}");
        assert!(c.contains("--deep"));
        assert!(c.contains("--config '/media/x/New Volume/a.cfg'"), "{c}");
    }

    #[test]
    fn exit_codes() {
        assert!(matches!(parse_output(b"", b"sh: python3: not found", Some(127)), Err(Error::PythonMissing)));
        assert!(matches!(parse_output(b"", b"Traceback\nboom", Some(1)), Err(Error::ProbeFailed { .. })));
        assert!(matches!(parse_output(b"{not json", b"", Some(0)), Err(Error::ProbeParse(_))));
        let ok = parse_output(br#"{"schema":1,"elapsed_ms":3}"#, b"", Some(0)).unwrap();
        assert_eq!(ok.schema, 1);
    }

    #[test]
    fn script_is_embedded() {
        assert!(SCRIPT.contains("PROBE_VERSION"));
        assert_eq!(script_version(), "1.2.0");
        assert!(SCRIPT.starts_with("#!/usr/bin/env python3"));
    }
}
