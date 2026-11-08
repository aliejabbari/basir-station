//! The warnings engine: one probe (and the one before it) in, a ranked list of findings out.
//!
//! A warning carries a stable `code` and its numbers in `params`; the UI owns the words
//! (Persian and English) and the advice, so a rule never has to be rewritten to be
//! translated. Every rule here encodes a fault that has actually cost the team time:
//! the comment above it says which.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{Value, json};

use crate::cfg;
use crate::derive::{self, ActiveBuild, SANE_CLOCK_UNIX, SERVICE};
use crate::model::{ConfigSummary, ProbeReport};

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Warn,
    Critical,
}

/// How much a warning matters to someone about to run a test. The operator reads three levels,
/// not a catalogue: what stops the test, what to look at first, and the rest (kept for diagnosis).
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    Info,
    Attention,
    Blocker,
}

/// The tier of a warning: its severity by default (critical stops the test, a warning needs a look),
/// with the exceptions that experience set. Rules that never changed what an operator did are
/// information only: they stay in the diagnosis list, not on the page.
pub fn tier_of(code: &str, severity: Severity) -> Tier {
    match code {
        // never changed a decision: diagnosis only
        "swap.used" | "fan.stalled" | "power.overcurrent" | "cpu.overload" | "proc.compiling" | "proc.exe_replaced"
        | "build.release_stale" | "build.release_other_commit" | "config.duplicates" | "build.config_via_symlink"
        | "disk.sdcard" | "net.slow_link" | "runs.idle_folders" | "board.no_serial" | "probe.section_error"
        | "probe.truncated" | "service.logger_unit" => Tier::Info,
        // a stopped service is a board that is not ready, whatever its severity
        "service.stopped" => Tier::Blocker,
        // every MOHAJER timing was measured in MAXN_SUPER, and the station can switch it
        "power.mode" => Tier::Attention,
        _ => match severity {
            Severity::Critical => Tier::Blocker,
            Severity::Warn => Tier::Attention,
            Severity::Info => Tier::Info,
        },
    }
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    Board,
    Clock,
    Health,
    Service,
    Process,
    Build,
    Config,
    Device,
    Network,
    Security,
    Runs,
}

#[derive(Debug, Clone, Serialize)]
pub struct Warning {
    pub code: &'static str,
    pub severity: Severity,
    pub tier: Tier,
    pub category: Category,
    /// What the warning is about (a unit, a file, a device), for grouping and dedup.
    pub subject: Option<String>,
    pub params: BTreeMap<String, Value>,
}

pub struct Ctx<'a> {
    /// Station clock at the probe's midpoint (Unix seconds).
    pub station_unix: f64,
    /// The previous probe of the same board, if any.
    pub prev: Option<&'a ProbeReport>,
}

struct Out(Vec<Warning>);

impl Out {
    fn push(&mut self, code: &'static str, severity: Severity, category: Category, subject: Option<String>, params: Value) {
        let params = match params {
            Value::Object(m) => m.into_iter().collect(),
            _ => BTreeMap::new(),
        };
        self.0.push(Warning { code, severity, tier: tier_of(code, severity), category, subject, params });
    }
}

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

pub fn evaluate(r: &ProbeReport, ctx: &Ctx) -> Vec<Warning> {
    let mut o = Out(Vec::new());
    let active = derive::active_build(r);
    probe_rules(r, &mut o);
    clock_rules(r, ctx, &mut o);
    health_rules(r, &mut o);
    service_rules(r, active.as_ref(), &mut o);
    process_rules(r, active.as_ref(), &mut o);
    build_rules(r, active.as_ref(), &mut o);
    config_rules(r, active.as_ref(), &mut o);
    device_rules(r, active.as_ref(), &mut o);
    runs_rules(r, &mut o);
    let mut v = o.0;
    v.sort_by(|a, b| b.tier.cmp(&a.tier).then(b.severity.cmp(&a.severity)).then(a.code.cmp(b.code)));
    v
}

/// The config the service loads, with its parsed keys (present when the probe was asked for it).
pub fn active_config<'a>(r: &'a ProbeReport, active: Option<&ActiveBuild>) -> Option<&'a ConfigSummary> {
    let real = active?.config_real.as_deref()?;
    r.builds().iter().flat_map(|b| b.configs.iter()).find(|c| c.path == real)
        .or_else(|| r.configs.as_ref()?.iter().find(|c| c.path == real))
}

fn probe_rules(r: &ProbeReport, o: &mut Out) {
    for (section, error) in &r.errors {
        o.push("probe.section_error", Severity::Warn, Category::Board, Some(section.clone()),
               json!({"section": section, "error": error}));
    }
    if r.truncated {
        o.push("probe.truncated", Severity::Info, Category::Board, None, json!({}));
    }
    if let Some(id) = &r.identity {
        if id.serial.as_deref().unwrap_or("").is_empty() {
            // Without a serial the station cannot tell boards apart on the shared 10.0.0.3 slot.
            o.push("board.no_serial", Severity::Info, Category::Board, None, json!({"hostname": id.hostname}));
        }
    }
}

fn clock_rules(r: &ProbeReport, ctx: &Ctx, o: &mut Out) {
    let Some(t) = r.identity.as_ref().and_then(|i| i.time_unix) else { return };
    if t < SANE_CLOCK_UNIX {
        // vns-03 boots into 1970 and vns-02 into 2023-11-21: run folders then sort wrongly
        // and "the newest run" picked by date is an old one.
        o.push("clock.reset", Severity::Warn, Category::Clock, None, json!({"board_unix": t}));
        return;
    }
    let skew = t - ctx.station_unix;
    if skew.abs() > 120.0 {
        let sev = if skew.abs() > 1800.0 { Severity::Warn } else { Severity::Info };
        o.push("clock.skew", sev, Category::Clock, None, json!({"skew_s": skew.round()}));
    }
}

fn health_rules(r: &ProbeReport, o: &mut Out) {
    let Some(h) = &r.health else { return };
    let v = derive::health_view(h, None);
    for d in &h.disks {
        if d.total == 0 {
            continue;
        }
        let avail_pct = 100.0 * d.avail as f64 / d.total as f64;
        let avail_gib = d.avail as f64 / GIB;
        let sev = if avail_pct < 3.0 || avail_gib < 1.0 {
            Some(Severity::Critical)
        } else if avail_pct < 10.0 || avail_gib < 5.0 {
            Some(Severity::Warn)
        } else {
            None
        };
        if let Some(sev) = sev {
            o.push("disk.low", sev, Category::Health, Some(d.mount.clone()),
                   json!({"mount": d.mount, "avail": d.avail, "total": d.total, "avail_pct": (avail_pct * 10.0).round() / 10.0}));
        }
        if d.mount == "/" && d.readonly {
            o.push("disk.readonly", Severity::Critical, Category::Health, Some(d.mount.clone()), json!({"mount": d.mount}));
        }
        if d.mount == "/" && d.kind == "sdcard" {
            // vns-desktop: ext4 journal stalls on the microSD froze writing threads for 2-7 s.
            o.push("disk.sdcard", Severity::Info, Category::Health, Some(d.mount.clone()), json!({"device": d.device}));
        }
    }
    if let (Some(used), Some(avail)) = (v.mem_used_pct, v.mem_avail_mb) {
        let sev = if used > 94.0 { Some(Severity::Critical) } else if used > 88.0 { Some(Severity::Warn) } else { None };
        if let Some(sev) = sev {
            o.push("mem.low", sev, Category::Health, None, json!({"used_pct": used.round(), "avail_mb": avail.round()}));
        }
    }
    if let Some(s) = v.swap_used_pct {
        if s > 30.0 {
            o.push("swap.used", Severity::Info, Category::Health, None, json!({"used_pct": s.round()}));
        }
    }
    if let Some(t) = v.max_temp_c {
        let sev = if t >= 92.0 { Some(Severity::Critical) } else if t >= 80.0 { Some(Severity::Warn) } else { None };
        if let Some(sev) = sev {
            o.push("temp.high", sev, Category::Health, v.hottest_zone.clone(), json!({"temp_c": t, "zone": v.hottest_zone}));
        }
    }
    if let (Some(pwm), Some(rpm)) = (h.fan.pwm, h.fan.rpm) {
        if pwm >= 100 && rpm == 0 {
            o.push("fan.stalled", Severity::Warn, Category::Health, None, json!({"pwm": pwm}));
        }
    }
    let pm = &h.power_mode;
    if let Some(name) = &pm.name {
        let best = pm.modes.iter().map(|m| m.name.clone()).find(|n| n.contains("MAXN"));
        if let Some(best) = best {
            if &best != name {
                // Every BASIR timing in the reports was measured in MAXN_SUPER.
                o.push("power.mode", Severity::Info, Category::Health, None, json!({"mode": name, "best": best}));
            }
        }
    }
    let oc: i64 = h.oc_events.values().flatten().sum();
    if oc > 0 {
        o.push("power.overcurrent", Severity::Warn, Category::Health, None, json!({"count": oc}));
    }
    if let (Some(la), cores) = (h.loadavg.as_ref().and_then(|l| l.first().copied()), h.cpu_count) {
        if cores > 0 && la > 2.0 * cores as f64 {
            o.push("cpu.overload", Severity::Info, Category::Health, None, json!({"load": la, "cores": cores}));
        }
    }
    if let Some(id) = &r.identity {
        for i in &id.interfaces {
            if let Some(sp) = i.speed_mbps {
                if !i.ipv4.is_empty() && sp > 0 && sp < 1000 {
                    // The board ...0459 negotiated 100 Mb/s: 5.6 GB took 8 minutes.
                    o.push("net.slow_link", Severity::Info, Category::Network, Some(i.name.clone()),
                           json!({"iface": i.name, "speed_mbps": sp}));
                }
            }
        }
    }
}

/// How long the unit's current main process has run, from the board's uptime and the unit's
/// monotonic start time.
fn run_age_s(r: &ProbeReport, u: &crate::model::Unit) -> Option<f64> {
    let up = r.identity.as_ref().and_then(|i| i.uptime_s)?;
    if u.exec_main_start_mono_us == 0 {
        return None;
    }
    let age = up - u.exec_main_start_mono_us as f64 / 1e6;
    (age >= 0.0).then_some(age)
}

/// Active, and its current process has run at least `secs`.
fn steady_for(r: &ProbeReport, u: &crate::model::Unit, secs: f64) -> bool {
    u.is_active() && u.sub.as_deref() == Some("running") && run_age_s(r, u).map(|a| a >= secs).unwrap_or(false)
}

fn service_rules(r: &ProbeReport, active: Option<&ActiveBuild>, o: &mut Out) {
    let Some(_) = &r.services else { return };
    let hil = r.unit(SERVICE).filter(|u| u.installed());
    let logger = r.unit("camera_logger.service").filter(|u| u.installed());
    let bridge = r.unit("basir-bridge.service").filter(|u| u.installed());
    match hil {
        None => {
            if logger.map(|l| l.is_active() || l.is_enabled()).unwrap_or(false) {
                o.push("service.logger_unit", Severity::Info, Category::Service, None, json!({}));
            } else {
                o.push("service.missing", Severity::Warn, Category::Service, Some(SERVICE.into()), json!({}));
            }
        }
        Some(u) => {
            let sub = u.sub.as_deref().unwrap_or("");
            if u.active.as_deref() == Some("failed") {
                o.push("service.failed", Severity::Critical, Category::Service, Some(SERVICE.into()),
                       json!({"result": u.result, "exit_status": u.exec_main_status}));
            } else if sub == "auto-restart" || (u.restarts >= 3 && !steady_for(r, u, 60.0)) {
                o.push("service.restart_loop", Severity::Critical, Category::Service, Some(SERVICE.into()),
                       json!({"restarts": u.restarts}));
            } else if u.restarts >= 3 {
                // restarted earlier (a deliberate kill, a restart by hand) but running for a while now:
                // NRestarts counts since boot, so the count alone is not a loop
                let up = run_age_s(r, u).unwrap_or(0.0);
                o.push("service.restarted", Severity::Info, Category::Service, Some(SERVICE.into()),
                       json!({"restarts": u.restarts, "up_min": (up / 60.0).floor() as i64}));
            } else if !u.is_active() && crate::derive::board_mode(r) == "logger" {
                // the board was switched to the camera logger on purpose
                o.push("service.logger_unit", Severity::Info, Category::Service, None, json!({}));
            } else if !u.is_active() && u.active.as_deref() != Some("activating") {
                let sev = if u.is_enabled() { Severity::Warn } else { Severity::Info };
                o.push("service.stopped", sev, Category::Service, Some(SERVICE.into()), json!({"enabled": u.is_enabled()}));
            }
            if u.is_active() {
                if let Some(b) = bridge {
                    if !b.is_active() {
                        o.push("service.bridge_down", Severity::Warn, Category::Service, Some("basir-bridge.service".into()), json!({}));
                    }
                }
                if logger.map(|l| l.is_active()).unwrap_or(false) {
                    // Argus allows one camera client and two readers on one UART split the packets.
                    o.push("service.camera_conflict", Severity::Critical, Category::Service, None, json!({}));
                }
            }
        }
    }
    if r.unit("basir-agent.service").map(|u| u.is_active()).unwrap_or(false) {
        // The old agent listens on 7710 as root with no authentication, and starts basir-hil
        // whenever a station disconnects, even on a logger unit.
        o.push("service.legacy_agent", Severity::Warn, Category::Security, Some("basir-agent.service".into()), json!({"port": 7710}));
    }
    let uses_argus = active_config(r, active)
        .and_then(|c| c.kv.as_ref())
        .map(|kv| cfg::section_enabled(kv, "hil_camera_serial") && kv.get("hil_camera_serial.camera_source").map(|s| s == "imx").unwrap_or(false)
             && kv.contains_key("hil_camera_serial.enabled"))
        .unwrap_or(false);
    if uses_argus {
        if let Some(a) = r.unit("nvargus-daemon.service") {
            if a.installed() && !a.is_active() {
                o.push("service.argus_down", Severity::Warn, Category::Service, Some("nvargus-daemon.service".into()), json!({}));
            }
        }
    }
}

fn process_rules(r: &ProbeReport, active: Option<&ActiveBuild>, o: &mut Out) {
    let Some(ps) = &r.processes else { return };
    let main_pid = r.unit(SERVICE).map(|u| u.main_pid).unwrap_or(0);
    for p in ps.watched.iter().filter(|p| p.comm == "basir" && p.pid != main_pid) {
        o.push("proc.stray_basir", Severity::Warn, Category::Process, Some(format!("pid {}", p.pid)),
               json!({"pid": p.pid, "cwd": p.cwd, "cmdline": p.cmdline, "devices": p.devices}));
    }
    let mut holders: BTreeMap<&str, Vec<i64>> = BTreeMap::new();
    for p in &ps.watched {
        for d in &p.devices {
            if d.starts_with("/dev/tty") || d.starts_with("/dev/video") {
                holders.entry(d.as_str()).or_default().push(p.pid);
            }
        }
    }
    for (dev, pids) in holders {
        if pids.len() > 1 {
            o.push("proc.device_shared", Severity::Critical, Category::Process, Some(dev.to_string()),
                   json!({"device": dev, "pids": pids}));
        }
    }
    if let Some(a) = active {
        if a.running_exe_deleted {
            o.push("proc.exe_replaced", Severity::Warn, Category::Process, a.running_build.clone(), json!({"pid": a.running_pid}));
        }
        if a.build_mismatch() {
            o.push("proc.build_mismatch", Severity::Warn, Category::Process, None,
                   json!({"running": a.running_build, "configured": a.unit_build}));
        }
        if let (Some(run), Some(cfg_real)) = (&a.running_config, &a.config_real) {
            let run_real = derive::resolve_alias(run, r.builds());
            if run_real.starts_with('/') && &run_real != cfg_real {
                o.push("proc.config_changed", Severity::Info, Category::Process, None,
                       json!({"running": run_real, "configured": cfg_real}));
            }
        }
    }
    let compiling: Vec<&str> = ps.watched.iter()
        .filter(|p| matches!(p.comm.as_str(), "cc1plus" | "make" | "ninja" | "trtexec" | "cmake"))
        .map(|p| p.comm.as_str()).collect();
    if !compiling.is_empty() {
        o.push("proc.compiling", Severity::Info, Category::Process, None, json!({"what": compiling}));
    }
}

fn build_rules(r: &ProbeReport, active: Option<&ActiveBuild>, o: &mut Out) {
    let Some(a) = active else { return };
    let Some(build) = a.unit_build.as_deref().and_then(|n| r.build(n)) else {
        if a.unit_dir.is_some() && r.builds.is_some() {
            o.push("build.unit_dir_missing", Severity::Critical, Category::Build, a.unit_dir.clone(), json!({"dir": a.unit_dir}));
        }
        return;
    };
    let bin = build.main_binary();
    match bin {
        None => o.push("build.binary_missing", Severity::Critical, Category::Build, Some(build.name.clone()), json!({"build": build.name})),
        Some(b) if !b.exec => o.push("build.binary_missing", Severity::Critical, Category::Build, Some(build.name.clone()), json!({"build": build.name})),
        _ => {}
    }
    match &build.run_script {
        None => o.push("build.run_script_missing", Severity::Critical, Category::Build, Some(build.name.clone()), json!({"build": build.name})),
        Some(rs) => {
            if rs.no_viz == Some(false) {
                // Without --no-viz a headless BASIR retries cv::namedWindow on every frame.
                o.push("build.no_viz_missing", Severity::Warn, Category::Build, Some(rs.path.clone()), json!({"script": rs.path}));
            }
            if !rs.executable {
                o.push("build.run_script_not_executable", Severity::Critical, Category::Build, Some(rs.path.clone()), json!({"script": rs.path}));
            }
        }
    }
    if let (Some(path), Some(real)) = (&a.config_path, &a.config_real) {
        if path != real {
            // Named configs broke after a build switch: the run script reaches its config
            // through the Basir_HIL symlink, so flipping the symlink swaps the config too.
            o.push("build.config_via_symlink", Severity::Info, Category::Build, None,
                   json!({"config_path": path, "config_real": real}));
        }
    }
    if let Some(b) = bin {
        if let Some(l) = &b.ldd {
            if !l.missing.is_empty() {
                o.push("build.libs_missing", Severity::Critical, Category::Build, Some(build.name.clone()),
                       json!({"build": build.name, "libs": l.missing}));
            }
        }
    }
    if let Some(rel) = r.builds.as_ref().and_then(|b| b.agent_release.as_ref()) {
        let rel_commit = rel.get("commit").and_then(|c| c.as_str()).unwrap_or("");
        let build_commit = build.commit().unwrap_or_default();
        let rel_sha = rel.get("basir_sha256").or_else(|| rel.get("binary_sha256")).and_then(|s| s.as_str()).unwrap_or("");
        let prefix_match = !rel_commit.is_empty() && !build_commit.is_empty()
            && (rel_commit.starts_with(&build_commit) || build_commit.starts_with(rel_commit));
        if !rel_commit.is_empty() && !build_commit.is_empty() && !prefix_match {
            o.push("build.release_other_commit", Severity::Warn, Category::Build, None,
                   json!({"release_commit": rel_commit, "build_commit": build_commit}));
        } else if let Some(sha) = bin.and_then(|b| b.sha256.as_deref()) {
            if !rel_sha.is_empty() && rel_sha != sha {
                // release.json went stale after a switch: it describes a binary that is not there.
                o.push("build.release_stale", Severity::Warn, Category::Build, None,
                       json!({"release_sha256": rel_sha, "binary_sha256": sha}));
            }
        }
    }
}

fn config_rules(r: &ProbeReport, active: Option<&ActiveBuild>, o: &mut Out) {
    let Some(c) = active_config(r, active) else {
        if let Some(a) = active {
            if a.config_real.is_some() && r.builds.is_some() {
                o.push("config.missing", Severity::Critical, Category::Config, a.config_real.clone(), json!({"path": a.config_real}));
            }
        }
        return;
    };
    let subj = Some(c.path.clone());
    // what BASIR needs in this config's mode: with the live camera on, the recording in [data] is not read
    let (n_missing, missing) = c.missing_required();
    if n_missing > 0 {
        o.push("config.missing_inputs", Severity::Critical, Category::Config, subj.clone(), json!({"count": n_missing, "paths": missing}));
    }
    let unused = c.unused_missing();
    if !unused.is_empty() {
        o.push("config.data_unused", Severity::Info, Category::Config, subj.clone(), json!({"paths": unused}));
    }
    if let Some(paths) = &c.paths {
        for p in paths.iter().filter(|p| p.kind == "device" && !p.exists) {
            o.push("config.device_missing", Severity::Critical, Category::Device, Some(p.path.clone()), json!({"key": p.key, "path": p.path}));
        }
        for p in paths.iter().filter(|p| p.kind == "output" && !p.exists && p.parent_exists == Some(false)) {
            o.push("config.output_unwritable", Severity::Warn, Category::Config, Some(p.path.clone()), json!({"key": p.key, "path": p.path}));
        }
        if let Some(kv) = &c.kv {
            let bridge_up = r.unit("basir-bridge.service").map(|u| u.is_active()).unwrap_or(false);
            if cfg::section_enabled(kv, "ui_serial") && kv.contains_key("ui_serial.enabled") && bridge_up {
                if let Some(p) = paths.iter().find(|p| p.key == "ui_serial.port" && !p.exists) {
                    // basir-bridge must create the pty before basir starts, or UI serial is off for the run.
                    o.push("config.ui_pty_missing", Severity::Warn, Category::Config, Some(p.path.clone()), json!({"path": p.path}));
                }
            }
        }
    }
    if !c.duplicates.is_empty() {
        o.push("config.duplicates", Severity::Warn, Category::Config, subj.clone(), json!({"keys": c.duplicates}));
    }
    if let Some(kv) = &c.kv {
        let build = active.and_then(|a| a.unit_build.as_deref()).and_then(|n| r.build(n));
        if let Some(bin) = build.and_then(|b| b.main_binary()).filter(|b| b.scanned()) {
            let compat = cfg::compatibility(kv, bin);
            if !compat.unknown_sections.is_empty() {
                o.push("config.unknown_sections", Severity::Warn, Category::Config, subj.clone(),
                       json!({"sections": compat.unknown_sections}));
            }
            let loose: Vec<&String> = compat.unknown_keys.iter()
                .filter(|k| !compat.unknown_sections.iter().any(|s| k.starts_with(&format!("{s}."))))
                .collect();
            if !loose.is_empty() {
                o.push("config.unknown_keys", Severity::Warn, Category::Config, subj.clone(),
                       json!({"count": loose.len(), "keys": loose}));
            }
        }
        let camera_on = kv.get("hil_camera_serial.enabled").map(|v| cfg::truthy(v)).unwrap_or(false);
        if camera_on && kv.get("map.lens_cx").map(|v| v.trim()) == Some("713.6") && kv.get("map.lens_cy").map(|v| v.trim()) == Some("589.8") {
            // 713.6/589.8 is the Kashan_2 camera plus its mount; every camera needs its own.
            o.push("config.kashan_camera", Severity::Info, Category::Config, subj.clone(), json!({}));
        }
        let classical_on = kv.get("classical.enabled").map(|v| cfg::truthy(v)).unwrap_or(false);
        if c.matcher_types.is_empty() && !classical_on {
            o.push("config.no_matcher", Severity::Critical, Category::Config, subj.clone(), json!({}));
        }
    }
}

fn device_rules(r: &ProbeReport, active: Option<&ActiveBuild>, o: &mut Out) {
    if let Some(id) = &r.identity {
        if !id.groups.is_empty() {
            let missing: Vec<&str> = ["dialout", "video"].into_iter().filter(|g| !id.groups.iter().any(|x| x == g)).collect();
            if !missing.is_empty() {
                o.push("device.groups", Severity::Warn, Category::Device, id.user.clone(), json!({"user": id.user, "groups": missing}));
            }
        }
    }
    let Some(dev) = &r.devices else { return };
    let camera = active_config(r, active).and_then(|c| c.kv.as_ref()).and_then(|kv| {
        let on = kv.get("hil_camera_serial.enabled").map(|v| cfg::truthy(v)).unwrap_or(false);
        on.then(|| kv.get("hil_camera_serial.camera_source").cloned().unwrap_or_default())
    });
    if let Some(src) = camera {
        if dev.video.iter().all(|v| !v.exists) {
            o.push("device.camera_missing", Severity::Critical, Category::Device, None, json!({"source": src}));
        }
    }
}

fn runs_rules(r: &ProbeReport, o: &mut Out) {
    let Some(roots) = &r.runs else { return };
    let idle: usize = roots.iter().filter(|x| x.kind == "basir").flat_map(|x| x.runs.iter()).filter(|run| !run.got_mohajer_data()).count();
    if idle >= 20 {
        o.push("runs.idle_folders", Severity::Info, Category::Runs, None, json!({"count": idle}));
    }
}

/// The highest tier in a list.
pub fn worst_tier(ws: &[Warning]) -> Option<Tier> {
    ws.iter().map(|w| w.tier).max()
}

/// Worst severity in a list (for a board's badge).
pub fn worst(ws: &[Warning]) -> Option<Severity> {
    ws.iter().map(|w| w.severity).max()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> ProbeReport {
        let p = format!("{}/../../fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        ProbeReport::parse(&std::fs::read(p).unwrap()).unwrap()
    }

    #[test]
    fn old_restarts_with_a_steady_service_are_not_a_loop() {
        // NRestarts counts since boot: three deliberate kills an hour ago are not a restart loop
        let mut r = fixture("probe_vns_full.json");
        let up = r.identity.as_ref().and_then(|i| i.uptime_s).unwrap();
        let hil = r.services.as_mut().unwrap().units.iter_mut().find(|u| u.name.as_deref() == Some(SERVICE)).unwrap();
        hil.active = Some("active".into());
        hil.sub = Some("running".into());
        hil.restarts = 3;
        hil.exec_main_start_mono_us = ((up - 600.0).max(0.0) * 1e6) as u64;
        let t = r.identity.as_ref().and_then(|i| i.time_unix).unwrap_or(1_792_600_000.0);
        let ws = evaluate(&r, &Ctx { station_unix: t, prev: None });
        let c = codes(&ws);
        assert!(!c.contains(&"service.restart_loop"), "{c:?}");
        let w = ws.iter().find(|w| w.code == "service.restarted").expect("an info line instead");
        assert_eq!(w.tier, Tier::Info);
        assert_eq!(w.params["restarts"], json!(3));
        // the same count with a process that started 10 s ago is a loop
        let hil = r.services.as_mut().unwrap().units.iter_mut().find(|u| u.name.as_deref() == Some(SERVICE)).unwrap();
        hil.exec_main_start_mono_us = ((up - 10.0).max(0.0) * 1e6) as u64;
        let ws = evaluate(&r, &Ctx { station_unix: t, prev: None });
        assert!(codes(&ws).contains(&"service.restart_loop"));
        // and so is one waiting to restart, whatever its count
        let hil = r.services.as_mut().unwrap().units.iter_mut().find(|u| u.name.as_deref() == Some(SERVICE)).unwrap();
        hil.restarts = 1;
        hil.sub = Some("auto-restart".into());
        hil.active = Some("activating".into());
        let ws = evaluate(&r, &Ctx { station_unix: t, prev: None });
        assert!(codes(&ws).contains(&"service.restart_loop"));
    }

    fn codes(ws: &[Warning]) -> Vec<&'static str> {
        ws.iter().map(|w| w.code).collect()
    }

    #[test]
    fn vns_board_is_mostly_clean() {
        let r = fixture("probe_vns_full.json");
        let t = r.identity.as_ref().unwrap().time_unix.unwrap();
        let ws = evaluate(&r, &Ctx { station_unix: t + 3.0 * 86400.0, prev: None });
        let c = codes(&ws);
        // what is really wrong with vns as deployed
        assert!(c.contains(&"build.no_viz_missing"), "{c:?}");
        assert!(c.contains(&"service.legacy_agent"), "{c:?}");
        assert!(c.contains(&"clock.skew"), "{c:?}");
        assert!(c.contains(&"build.release_stale"), "{c:?}");
        assert!(c.contains(&"build.config_via_symlink"), "{c:?}");
        assert!(c.contains(&"config.kashan_camera"), "{c:?}");
        // and what is not
        for bad in ["service.restart_loop", "disk.low", "temp.high", "proc.stray_basir", "config.missing_inputs",
                    "proc.device_shared", "clock.reset", "config.unknown_sections", "config.ui_pty_missing",
                    "cpu.overload", "mem.low", "fan.stalled"] {
            assert!(!c.contains(&bad), "{bad} in {c:?}");
        }
        assert!(ws.iter().all(|w| w.severity != Severity::Critical), "{c:?}");
    }

    #[test]
    fn tiers_put_the_test_stoppers_first() {
        use Severity::*;
        assert_eq!(tier_of("service.restart_loop", Critical), Tier::Blocker);
        assert_eq!(tier_of("service.stopped", Info), Tier::Blocker);
        assert_eq!(tier_of("config.missing_inputs", Critical), Tier::Blocker);
        assert_eq!(tier_of("disk.low", Warn), Tier::Attention);
        assert_eq!(tier_of("disk.low", Critical), Tier::Blocker);
        assert_eq!(tier_of("clock.reset", Warn), Tier::Attention);
        assert_eq!(tier_of("power.mode", Info), Tier::Attention);
        for quiet in ["swap.used", "fan.stalled", "power.overcurrent", "cpu.overload", "proc.compiling",
                      "proc.exe_replaced", "build.release_stale", "build.release_other_commit", "config.duplicates"] {
            assert_eq!(tier_of(quiet, Warn), Tier::Info, "{quiet}");
        }
        // the troubled fixture: blockers come before attention before information
        let r = fixture("probe_troubled_full.json");
        let ws = evaluate(&r, &Ctx { station_unix: 1_792_600_000.0, prev: None });
        let tiers: Vec<Tier> = ws.iter().map(|w| w.tier).collect();
        assert!(tiers.windows(2).all(|p| p[0] >= p[1]), "{tiers:?}");
        assert!(tiers.contains(&Tier::Blocker) && tiers.contains(&Tier::Info));
    }

    /// With the live camera on BASIR never reads [data]: a recording that is not on the board is no missing
    /// input (the board of the report: Kashan_2 named in the flight config, not copied to it).
    #[test]
    fn the_recording_is_not_required_with_the_live_camera() {
        let mut r = fixture("probe_vns_full.json");
        let t = r.identity.as_ref().unwrap().time_unix.unwrap();
        let path = "/home/vns/Desktop/moj/Basir_HIL_06314e5/config/serial_hil_imx_flight.cfg";
        // (the report carries the running config twice: in its build's list and among the configs read)
        let each = |r: &mut ProbeReport, f: &dyn Fn(&mut crate::model::ConfigSummary)| {
            for c in r.builds.iter_mut().flat_map(|b| b.builds.iter_mut()).flat_map(|b| b.configs.iter_mut()).chain(r.configs.iter_mut().flatten()).filter(|c| c.path == path) {
                f(c);
            }
        };
        each(&mut r, &|c| {
            assert!(c.camera_mode());
            for p in c.paths.iter_mut().flatten().filter(|p| p.key.starts_with("data.")) {
                p.exists = false;
            }
        });
        let ws = evaluate(&r, &Ctx { station_unix: t, prev: None });
        assert!(!codes(&ws).contains(&"config.missing_inputs"), "{:?}", codes(&ws));
        let info = ws.iter().find(|w| w.code == "config.data_unused").expect("an information line");
        assert_eq!(info.tier, Tier::Info);
        assert_eq!(info.params["paths"], json!(["/home/vns/Desktop/moj/data/Kashan_2/timestamps.txt", "/home/vns/Desktop/moj/data/Kashan_2"]));
        // replaying the recording (live camera off), the same missing files stop the test
        each(&mut r, &|c| {
            if let Some(kv) = c.kv.as_mut() {
                kv.insert("hil_camera_serial.enabled".into(), "false".into());
            }
            c.camera = false;
        });
        let ws = evaluate(&r, &Ctx { station_unix: t, prev: None });
        let w = ws.iter().find(|w| w.code == "config.missing_inputs").expect("a blocker");
        assert_eq!((w.tier, w.params["count"].clone()), (Tier::Blocker, json!(2)));
        assert!(!codes(&ws).contains(&"config.data_unused"));
        // a summary without its path list (counted by an older probe) leaves the recording out the same way
        let mut c = crate::model::ConfigSummary { camera: true, data_file: Some("/x/Kashan_2/timestamps.txt".into()), missing_inputs: 3, ..Default::default() };
        c.missing_examples = vec!["/x/Kashan_2/timestamps.txt".into(), "/x/Kashan_2".into(), "/x/dem.tif".into()];
        assert_eq!(c.missing_required(), (1, vec!["/x/dem.tif".to_string()]));
        c.camera = false;
        assert_eq!(c.missing_required().0, 3);
    }

    #[test]
    fn troubled_board_flags_every_fault() {
        let r = fixture("probe_troubled_full.json");
        let ws = evaluate(&r, &Ctx { station_unix: 1_792_600_000.0, prev: None });
        let c = codes(&ws);
        for want in ["clock.reset", "disk.low", "disk.sdcard", "mem.low", "temp.high", "fan.stalled", "power.mode",
                     "power.overcurrent", "net.slow_link", "service.restart_loop", "proc.stray_basir",
                     "config.missing_inputs", "config.ui_pty_missing", "swap.used"] {
            assert!(c.contains(&want), "{want} missing from {c:?}");
        }
        assert_eq!(ws[0].severity, Severity::Critical);
        assert_eq!(ws[0].tier, Tier::Blocker);
        let missing = ws.iter().find(|w| w.code == "config.missing_inputs").unwrap();
        assert_eq!(missing.params["paths"], json!(["/home/vns/Desktop/moj/data/map/DEM/esfahan.tif"]));
    }
}
