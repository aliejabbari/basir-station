//! Facts the probe cannot state by itself: which build the service really runs, which
//! config that build loads, CPU use between two probes, the board's clock error.

use serde::Serialize;

use crate::model::{Build, CpuJiffies, Disk, Health, ProbeReport};

pub const SERVICE: &str = "basir-hil.service";

/// Map a path through the `Basir_HIL -> Basir_HIL_<sha>` style symlinks the probe found.
pub fn resolve_alias(path: &str, builds: &[Build]) -> String {
    for b in builds {
        if !b.is_link {
            continue;
        }
        let Some(real) = &b.real else { continue };
        if path == b.path {
            return real.clone();
        }
        if let Some(rest) = path.strip_prefix(&format!("{}/", b.path)) {
            return format!("{real}/{rest}");
        }
    }
    path.to_string()
}

/// The (non-alias) build directory a path lies in, by longest real-path prefix.
pub fn build_of_path<'a>(path: &str, builds: &'a [Build]) -> Option<&'a Build> {
    let p = resolve_alias(path.trim_end_matches(" (deleted)"), builds);
    builds
        .iter()
        .filter(|b| b.alias_of.is_none())
        .filter(|b| {
            let root = b.real.as_deref().unwrap_or(&b.path);
            p == root || p.starts_with(&format!("{root}/"))
        })
        .max_by_key(|b| b.real.as_deref().unwrap_or(&b.path).len())
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ActiveBuild {
    /// The service's WorkingDirectory as written in the unit.
    pub unit_dir: Option<String>,
    /// The build that directory resolves to.
    pub unit_build: Option<String>,
    /// Set when the unit points at a symlink (e.g. `Basir_HIL`), so a symlink flip switches builds.
    pub via_symlink: Option<String>,
    /// The build of the binary that is running now (the service's main PID).
    pub running_build: Option<String>,
    pub running_pid: Option<i64>,
    pub running_exe: Option<String>,
    pub running_exe_deleted: bool,
    /// The config path on the running process's command line.
    pub running_config: Option<String>,
    /// CONFIG of the run script of the unit's build, as written and resolved.
    pub config_path: Option<String>,
    pub config_real: Option<String>,
    pub config_name: Option<String>,
    pub config_label: Option<String>,
}

impl ActiveBuild {
    /// The service runs another build than the unit names (switched without a restart).
    pub fn build_mismatch(&self) -> bool {
        matches!((&self.unit_build, &self.running_build), (Some(a), Some(b)) if a != b)
    }
}

/// What the board is set up to do: `hil` (BASIR), `logger` (camera logger only) or `none`. The two
/// cannot run together: both read MOHAJER's UART, and Argus gives the camera to one program.
pub fn board_mode(r: &ProbeReport) -> &'static str {
    let on = |n: &str| r.unit(n).filter(|u| u.installed()).map(|u| (u.is_active(), u.is_enabled()));
    match (on(SERVICE), on("camera_logger.service")) {
        (_, Some((true, _))) => "logger",
        (Some((true, _)), _) => "hil",
        (Some((false, false)) | None, Some((false, true))) => "logger",
        (Some((_, true)), _) => "hil",
        _ => "none",
    }
}

pub fn active_build(r: &ProbeReport) -> Option<ActiveBuild> {
    let unit = r.unit(SERVICE)?;
    if !unit.installed() {
        return None;
    }
    let builds = r.builds();
    let mut a = ActiveBuild::default();
    a.unit_dir = unit.workdir.clone().or_else(|| {
        unit.exec.first().and_then(|e| e.rsplit_once('/').map(|(d, _)| d.to_string()))
    });
    if let Some(dir) = &a.unit_dir {
        if let Some(entry) = builds.iter().find(|b| b.path == *dir) {
            if entry.is_link {
                a.via_symlink = Some(entry.name.clone());
            }
        }
        a.unit_build = build_of_path(dir, builds).map(|b| b.name.clone());
    }
    if unit.main_pid > 0 {
        if let Some(p) = r.processes.as_ref().and_then(|ps| ps.watched.iter().find(|p| p.pid == unit.main_pid)) {
            a.running_pid = Some(p.pid);
            a.running_exe = p.exe.clone();
            a.running_exe_deleted = p.exe_deleted;
            if let Some(exe) = &p.exe {
                a.running_build = build_of_path(exe, builds).map(|b| b.name.clone());
            }
            a.running_config = p.cmdline.split_whitespace().find(|t| t.ends_with(".cfg")).map(|s| s.to_string());
        }
    }
    if let Some(build) = a.unit_build.as_deref().and_then(|n| r.build(n)) {
        if let Some(cfg) = build.run_script.as_ref().and_then(|rs| rs.vars.get("CONFIG")) {
            a.config_path = Some(cfg.clone());
            let real = resolve_alias(cfg, builds);
            a.config_name = real.rsplit('/').next().map(|s| s.to_string());
            if let Some(cs) = builds.iter().flat_map(|b| b.configs.iter()).find(|c| c.path == real) {
                a.config_label = cs.label.clone();
            }
            a.config_real = Some(real);
        }
    }
    Some(a)
}

// ─────────────────────────────── health ───────────────────────────────

#[derive(Debug, Clone, Default, Serialize)]
pub struct DiskView {
    pub mount: String,
    pub kind: String,
    pub total: u64,
    pub avail: u64,
    pub used_pct: f64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct HealthView {
    pub cpu_pct: Option<f64>,
    pub cpu_cores_pct: Vec<f64>,
    pub iowait_pct: Option<f64>,
    pub mem_used_pct: Option<f64>,
    pub mem_avail_mb: Option<f64>,
    pub swap_used_pct: Option<f64>,
    pub max_temp_c: Option<f64>,
    pub hottest_zone: Option<String>,
    pub power_w: Option<f64>,
    pub gpu_load_pct: Option<f64>,
    pub gpu_freq_mhz: Option<f64>,
    pub root_disk: Option<DiskView>,
}

fn busy_pct(prev: &CpuJiffies, cur: &CpuJiffies) -> Option<f64> {
    let dt = cur.total.checked_sub(prev.total)?;
    let di = cur.idle.checked_sub(prev.idle)?;
    if dt == 0 {
        return None;
    }
    Some((100.0 * (1.0 - di as f64 / dt as f64)).clamp(0.0, 100.0))
}

fn disk_view(d: &Disk) -> DiskView {
    let used_pct = if d.total > 0 { 100.0 * (1.0 - d.avail as f64 / d.total as f64) } else { 0.0 };
    DiskView { mount: d.mount.clone(), kind: d.kind.clone(), total: d.total, avail: d.avail, used_pct }
}

/// Health numbers for the dashboard. CPU use needs the previous sample of the same boot.
pub fn health_view(cur: &Health, prev: Option<&Health>) -> HealthView {
    let mut v = HealthView::default();
    if let Some(prev) = prev {
        let find = |h: &Health, n: &str| h.cpu_jiffies.iter().find(|c| c.name == n).cloned();
        if let (Some(p), Some(c)) = (find(prev, "cpu"), find(cur, "cpu")) {
            v.cpu_pct = busy_pct(&p, &c);
            let dt = c.total.saturating_sub(p.total);
            if dt > 0 {
                v.iowait_pct = Some(100.0 * c.iowait.saturating_sub(p.iowait) as f64 / dt as f64);
            }
        }
        for c in cur.cpu_jiffies.iter().filter(|c| c.name != "cpu") {
            if let Some(p) = find(prev, &c.name) {
                if let Some(b) = busy_pct(&p, c) {
                    v.cpu_cores_pct.push(b);
                }
            }
        }
    }
    let m = &cur.mem_kb;
    if let (Some(&t), Some(&a)) = (m.get("MemTotal"), m.get("MemAvailable")) {
        if t > 0 {
            v.mem_used_pct = Some(100.0 * (1.0 - a as f64 / t as f64));
            v.mem_avail_mb = Some(a as f64 / 1024.0);
        }
    }
    if let (Some(&t), Some(&f)) = (m.get("SwapTotal"), m.get("SwapFree")) {
        if t > 0 {
            v.swap_used_pct = Some(100.0 * (1.0 - f as f64 / t as f64));
        }
    }
    if let Some(z) = cur.thermal.iter().max_by(|a, b| a.temp_c.total_cmp(&b.temp_c)) {
        v.max_temp_c = Some(z.temp_c);
        v.hottest_zone = z.zone.clone();
    }
    v.power_w = cur.rails.iter().find(|r| r.label == "VDD_IN").and_then(|r| r.mw).map(|mw| mw / 1000.0);
    v.gpu_load_pct = cur.gpu.load_pct;
    v.gpu_freq_mhz = cur.gpu.freq_hz.map(|f| f as f64 / 1e6);
    v.root_disk = cur.disks.iter().find(|d| d.mount == "/").map(disk_view);
    v
}

/// Board clock minus station clock, in seconds; `station_unix` is the probe's midpoint.
pub fn clock_skew_s(r: &ProbeReport, station_unix: f64) -> Option<f64> {
    r.identity.as_ref()?.time_unix.map(|t| t - station_unix)
}

/// 2024-01-01T00:00:00Z: a board clock before this is a reset RTC, not a time zone.
pub const SANE_CLOCK_UNIX: f64 = 1_704_067_200.0;

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> ProbeReport {
        let p = format!("{}/../../fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        ProbeReport::parse(&std::fs::read(p).unwrap()).unwrap()
    }

    #[test]
    fn active_build_through_symlink() {
        let r = fixture("probe_vns_full.json");
        let a = active_build(&r).unwrap();
        assert_eq!(a.unit_dir.as_deref(), Some("/home/vns/Desktop/moj/Basir_HIL"));
        assert_eq!(a.via_symlink.as_deref(), Some("Basir_HIL"));
        assert_eq!(a.unit_build.as_deref(), Some("Basir_HIL_06314e5"));
        assert_eq!(a.running_build.as_deref(), Some("Basir_HIL_06314e5"));
        assert_eq!(a.running_pid, Some(1234));
        assert!(!a.build_mismatch());
        assert_eq!(
            a.config_real.as_deref(),
            Some("/home/vns/Desktop/moj/Basir_HIL_06314e5/config/serial_hil_imx_flight.cfg")
        );
        assert_eq!(a.config_name.as_deref(), Some("serial_hil_imx_flight.cfg"));
        assert_eq!(
            a.running_config.as_deref(),
            Some("/home/vns/Desktop/moj/Basir_HIL/config/serial_hil_imx_flight.cfg")
        );
    }

    #[test]
    fn troubled_service_not_running() {
        let r = fixture("probe_troubled_full.json");
        let a = active_build(&r).unwrap();
        assert_eq!(a.unit_build.as_deref(), Some("Basir_HIL_06314e5"));
        assert!(a.running_build.is_none());
    }

    #[test]
    fn health_numbers() {
        let r = fixture("probe_vns_full.json");
        let h = r.health.as_ref().unwrap();
        let v = health_view(h, None);
        assert!((v.max_temp_c.unwrap() - 52.4).abs() < 1e-9);
        assert_eq!(v.hottest_zone.as_deref(), Some("tj-thermal"));
        assert!((v.power_w.unwrap() - 10.8712).abs() < 1e-3);
        let d = v.root_disk.unwrap();
        assert!(d.used_pct > 55.0 && d.used_pct < 65.0, "{}", d.used_pct);
        let mut later = h.clone();
        for c in later.cpu_jiffies.iter_mut() {
            c.total += 1000;
            c.idle += 750;
        }
        let v2 = health_view(&later, Some(h));
        assert!((v2.cpu_pct.unwrap() - 25.0).abs() < 1e-9);
        assert_eq!(v2.cpu_cores_pct.len(), 6);
    }
}
