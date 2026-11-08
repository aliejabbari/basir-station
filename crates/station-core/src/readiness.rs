//! "Is this board ready for a test?" in one answer, with the checks behind it.
//!
//! The verdict is blocked when something stops the test, attention when something needs a look,
//! ready otherwise. A green dashboard must never hide a silent MOHAJER or a stopped service, so
//! the checks include what BASIR itself reports (MOHAJER packets in its own log), not only what
//! systemd says.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{Value, json};

use crate::cfg;
use crate::derive::{ActiveBuild, SANE_CLOCK_UNIX, SERVICE};
use crate::model::ProbeReport;
use crate::warnings::{self, Tier, Warning};

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Ok,
    Unknown,
    Warn,
    Fail,
}

#[derive(Debug, Clone, Serialize)]
pub struct Check {
    pub id: &'static str,
    pub state: State,
    pub params: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Overall {
    Ready,
    Attention,
    Blocked,
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
pub struct Readiness {
    pub state: Overall,
    pub checks: Vec<Check>,
}

pub fn check(id: &'static str, state: State, params: Value) -> Check {
    let params = match params {
        Value::Object(m) => m.into_iter().collect(),
        _ => BTreeMap::new(),
    };
    Check { id, state, params }
}

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

/// `camera` (live IMX296), `dataset` (a recording replayed) or `unknown`.
pub fn config_mode(kv: &BTreeMap<String, String>) -> &'static str {
    let camera = kv.get("hil_camera_serial.enabled").map(|v| cfg::truthy(v)).unwrap_or(false);
    if camera {
        "camera"
    } else if kv.get("data.file").map(|f| !f.trim().is_empty()).unwrap_or(false) {
        "dataset"
    } else {
        "unknown"
    }
}

/// The autopilot protocol BASIR runs: what its own log shows (`runtime.link`), else what the config asks for
/// (`poori.enabled`, when the build reads `[poori]` or its binary was not scanned): `poori` or `mohajer`.
pub fn link_protocol(r: &ProbeReport, kv: Option<&BTreeMap<String, String>>, build: Option<&crate::model::Build>) -> &'static str {
    match r.runtime.as_ref().filter(|x| x.pid.is_some()).and_then(|x| x.link.as_deref()) {
        Some("poori") => return "poori",
        Some("mohajer") => return "mohajer",
        _ => {}
    }
    let on = kv.and_then(|k| k.get("poori.enabled")).map(|v| cfg::truthy(v)).unwrap_or(false);
    let reads = build.and_then(|b| b.main_binary()).filter(|b| b.scanned()).map(|b| b.cfg_keys.iter().any(|k| k == "poori.enabled"));
    if on && reads != Some(false) { "poori" } else { "mohajer" }
}

/// The serial port BASIR opens for that protocol, as its `config.cpp` reads it: Poori's `poori.port`
/// (default /dev/ttyTHS1); MOHAJER's `hil_serial.port` when set, else `streamer.port`.
pub fn link_port(kv: &BTreeMap<String, String>, protocol: &str) -> Option<String> {
    let get = |k: &str| kv.get(k).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    if protocol == "poori" {
        get("poori.port").or_else(|| Some("/dev/ttyTHS1".into()))
    } else {
        get("hil_serial.port").or_else(|| get("streamer.port"))
    }
}

fn has(ws: &[Warning], codes: &[&str]) -> bool {
    ws.iter().any(|w| codes.contains(&w.code) && w.tier == Tier::Blocker)
}

pub fn evaluate(r: &ProbeReport, active: Option<&ActiveBuild>, ws: &[Warning], station_unix: f64, prev: Option<&ProbeReport>) -> Readiness {
    if r.services.is_none() {
        return Readiness { state: Overall::Unknown, checks: vec![] };
    }
    if crate::derive::board_mode(r) == "logger" {
        return evaluate_logger(r, ws, station_unix);
    }
    let mut checks: Vec<Check> = Vec::new();
    let cfg_sum = warnings::active_config(r, active);
    let kv = cfg_sum.and_then(|c| c.kv.as_ref());
    let mode = kv.map(config_mode).unwrap_or("unknown");

    // 1. the service
    let unit = r.unit(SERVICE).filter(|u| u.installed());
    checks.push(match unit {
        None => check("service", if r.unit("camera_logger.service").map(|u| u.is_active()).unwrap_or(false) { State::Warn } else { State::Fail },
                      json!({"installed": false, "logger": r.unit("camera_logger.service").map(|u| u.is_active()).unwrap_or(false)})),
        Some(u) => {
            let bad = has(ws, &["service.failed", "service.restart_loop", "service.stopped", "service.camera_conflict"]);
            let state = if bad { State::Fail } else if !u.is_enabled() { State::Warn } else { State::Ok };
            check("service", state, json!({"installed": true, "active": u.is_active(), "enabled": u.is_enabled(), "restarts": u.restarts}))
        }
    });

    // 2. the software that runs
    let build = active.and_then(|a| a.unit_build.as_deref()).and_then(|n| r.build(n));
    let sw_bad = has(ws, &["build.unit_dir_missing", "build.binary_missing", "build.run_script_missing", "build.run_script_not_executable", "build.libs_missing"]);
    checks.push(check(
        "software",
        if build.is_none() { State::Unknown } else if sw_bad { State::Fail } else if has_attention(ws, &["build.no_viz_missing", "proc.build_mismatch"]) { State::Warn } else { State::Ok },
        json!({"build": build.map(|b| b.name.clone()), "commit": build.and_then(|b| b.commit()).map(|c| c.chars().take(7).collect::<String>()),
               "branch": build.and_then(|b| b.git.as_ref()).and_then(|g| g.reference.clone())}),
    ));

    // 3. the config
    let cfg_bad = has(ws, &["config.missing", "config.missing_inputs", "config.device_missing", "config.no_matcher"]);
    checks.push(check(
        "config",
        if cfg_sum.is_none() && active.and_then(|a| a.config_real.as_ref()).is_none() { State::Unknown }
        else if cfg_bad { State::Fail }
        else if has_attention(ws, &["config.kashan_camera", "config.unknown_keys", "config.unknown_sections", "proc.config_changed"]) { State::Warn }
        else { State::Ok },
        json!({"name": active.and_then(|a| a.config_name.clone()), "label": active.and_then(|a| a.config_label.clone()), "mode": mode,
               "dataset": kv.and_then(|k| k.get("data.file")).filter(|_| mode == "dataset")}),
    ));

    // 3b. the config folder: the flight config and the serial-HIL config, nothing else (`configs`); more is set
    // aside with one click, so a board flashed or set up before Station kept to two gets there too
    if let Some((roles, moves)) = crate::configs::service_extras(r) {
        let configs = moves.iter().filter(|m| m.kind == "config").count();
        checks.push(check(
            "configs",
            if !moves.is_empty() || roles.flight.is_none() { State::Warn } else { State::Ok },
            json!({"build": roles.build, "flight": roles.flight.map(|p| p.name), "hil": roles.hil.map(|p| p.name), "extras": moves.len(), "configs": configs}),
        ));
    }

    // 4. the UART to the autopilot (MOHAJER or Poori, whichever this config and build run)
    let protocol = link_protocol(r, kv, build);
    let port = kv.and_then(|k| link_port(k, protocol));
    let holders: Vec<&crate::model::Proc> = r.processes.iter().flat_map(|p| p.watched.iter())
        .filter(|p| port.as_deref().map(|d| p.devices.iter().any(|x| x == d)).unwrap_or(false)).collect();
    let main_pid = unit.map(|u| u.main_pid).unwrap_or(0);
    let by_basir = holders.iter().any(|p| p.pid == main_pid && main_pid > 0);
    let shared = holders.len() > 1 || holders.iter().any(|p| p.pid != main_pid);
    checks.push(check(
        "uart",
        if port.is_none() { State::Unknown } else if shared { State::Fail } else if by_basir { State::Ok } else if unit.map(|u| u.is_active()).unwrap_or(false) { State::Warn } else { State::Unknown },
        json!({"port": port, "held_by_basir": by_basir, "holders": holders.iter().map(|p| p.comm.clone()).collect::<Vec<_>>(), "protocol": protocol}),
    ));

    // 5. the autopilot's packets (MOHAJER's or Poori's), from BASIR's own log
    let rt = r.runtime.as_ref().filter(|x| x.pid.is_some() && x.log.is_some());
    let before = prev.and_then(|p| p.runtime.as_ref()).and_then(|x| x.mohajer_pkts);
    checks.push(match rt {
        None => check("mohajer", State::Unknown, json!({"protocol": protocol})),
        Some(x) => match x.mohajer_pkts {
            None => check("mohajer", State::Unknown, json!({"log_age_s": x.log_age_s, "protocol": protocol})),
            Some(0) => check("mohajer", State::Warn, json!({"packets": 0, "protocol": protocol})),
            Some(n) => {
                let stale = x.log_age_s.map(|a| a > 30.0).unwrap_or(false);
                let still = before.map(|b| b == n).unwrap_or(false);
                check("mohajer", if stale || still { State::Warn } else { State::Ok }, json!({"packets": n, "silent": stale || still, "protocol": protocol, "crc_fail": x.crc_fail}))
            }
        },
    });

    // 6. what is recorded
    checks.push(match mode {
        "camera" => {
            let on = kv.and_then(|k| k.get("hil_camera_serial.frame_log")).map(|v| cfg::truthy(v)).unwrap_or(false);
            check("recording", if on { State::Ok } else { State::Warn }, json!({"mode": "camera", "frame_log": on}))
        }
        "dataset" => check("recording", State::Ok, json!({"mode": "dataset"})),
        _ => check("recording", State::Unknown, json!({"mode": mode})),
    });

    // 7. map and DEM
    let tiles = r.data.as_ref().and_then(|d| d.tiles.first());
    let dem = r.data.as_ref().and_then(|d| d.dem.first());
    let z18 = tiles.and_then(|t| t.zooms.get("18")).map(|z| z.columns).unwrap_or(0);
    checks.push(check(
        "map",
        match (tiles, dem) {
            (None, None) => State::Unknown,
            (Some(t), d) if !t.exists || d.map(|d| !d.exists).unwrap_or(false) => State::Fail,
            (Some(_), _) if z18 == 0 => State::Warn,
            _ => State::Ok,
        },
        json!({"tiles_root": tiles.map(|t| t.root.clone()), "zoom18_columns": z18, "dem": dem.map(|d| d.path.clone()), "dem_exists": dem.map(|d| d.exists)}),
    ));

    // 8. power mode, 9. clock, 10. disk
    let pm = r.health.as_ref().map(|h| &h.power_mode);
    let best = pm.and_then(|p| p.modes.iter().map(|m| m.name.clone()).find(|n| n.contains("MAXN")));
    checks.push(check(
        "power",
        match (pm.and_then(|p| p.name.as_ref()), &best) { (Some(n), Some(b)) if n != b => State::Warn, (Some(_), _) => State::Ok, _ => State::Unknown },
        json!({"mode": pm.and_then(|p| p.name.clone()), "best": best}),
    ));
    let t = r.identity.as_ref().and_then(|i| i.time_unix);
    checks.push(check(
        "clock",
        match t { None => State::Unknown, Some(t) if t < SANE_CLOCK_UNIX || (t - station_unix).abs() > 120.0 => State::Warn, _ => State::Ok },
        json!({"skew_s": t.map(|t| (t - station_unix).round()), "reset": t.map(|t| t < SANE_CLOCK_UNIX)}),
    ));
    let root = r.health.as_ref().and_then(|h| h.disks.iter().find(|d| d.mount == "/"));
    checks.push(check(
        "disk",
        match root {
            None => State::Unknown,
            Some(d) => {
                let gib = d.avail as f64 / GIB;
                let pct = if d.total > 0 { 100.0 * d.avail as f64 / d.total as f64 } else { 100.0 };
                if has(ws, &["disk.readonly"]) || gib < 1.0 || pct < 3.0 { State::Fail } else if gib < 5.0 || pct < 10.0 { State::Warn } else { State::Ok }
            }
        },
        json!({"avail": root.map(|d| d.avail), "total": root.map(|d| d.total)}),
    ));

    let state = if checks.iter().any(|c| c.state == State::Fail) {
        Overall::Blocked
    } else if checks.iter().any(|c| c.state == State::Warn) || ws.iter().any(|w| w.tier == Tier::Attention) {
        Overall::Attention
    } else {
        Overall::Ready
    };
    Readiness { state, checks }
}

/// A board switched to the camera logger: is it recording? The logger records only while MOHAJER
/// streams (it exits after 10 s of silence and systemd starts it again), so a silent MOHAJER shows as
/// a waiting logger, not as a broken one.
fn evaluate_logger(r: &ProbeReport, ws: &[Warning], station_unix: f64) -> Readiness {
    let mut checks: Vec<Check> = Vec::new();
    let unit = r.unit("camera_logger.service");
    let lg = r.logger.clone().unwrap_or_default();
    let fresh = |age: Option<f64>, lim: f64| age.map(|a| a <= lim).unwrap_or(false);
    let serial_ok = lg.active && fresh(lg.serial_age_s, 5.0);
    checks.push(check(
        "logger_service",
        match unit {
            None => State::Fail,
            Some(u) if u.is_active() => State::Ok,
            Some(u) if u.is_enabled() => State::Warn,
            Some(_) => State::Fail,
        },
        json!({"enabled": unit.map(|u| u.is_enabled()), "restarts": unit.map(|u| u.restarts), "session": lg.session}),
    ));
    checks.push(check("mohajer_serial", if serial_ok { State::Ok } else { State::Warn }, json!({"age_s": lg.serial_age_s, "silent": !serial_ok})));
    checks.push(check(
        "logger_rgb",
        if !serial_ok { State::Unknown } else if fresh(lg.rgb_age_s, 5.0) { State::Ok } else { State::Fail },
        json!({"age_s": lg.rgb_age_s, "bytes": lg.rgb_bytes}),
    ));
    checks.push(check(
        "logger_ir",
        if !serial_ok { State::Unknown } else if fresh(lg.ir_age_s, 5.0) { State::Ok } else { State::Warn },
        json!({"age_s": lg.ir_age_s, "bytes": lg.ir_bytes, "installed": r.unit("ir-camera-up.service").map(|u| u.installed())}),
    ));
    // power, clock and disk, as for BASIR (the disk limits are higher: the logger writes ~7 GB an hour)
    checks.extend(evaluate_common(r, ws, station_unix));
    let state = if checks.iter().any(|c| c.state == State::Fail) {
        Overall::Blocked
    } else if checks.iter().any(|c| c.state == State::Warn) || ws.iter().any(|w| w.tier == Tier::Attention) {
        Overall::Attention
    } else {
        Overall::Ready
    };
    Readiness { state, checks }
}

fn evaluate_common(r: &ProbeReport, ws: &[Warning], station_unix: f64) -> Vec<Check> {
    let mut checks = Vec::new();
    let pm = r.health.as_ref().map(|h| &h.power_mode);
    let best = pm.and_then(|p| p.modes.iter().map(|m| m.name.clone()).find(|n| n.contains("MAXN")));
    checks.push(check(
        "power",
        match (pm.and_then(|p| p.name.as_ref()), &best) { (Some(n), Some(b)) if n != b => State::Warn, (Some(_), _) => State::Ok, _ => State::Unknown },
        json!({"mode": pm.and_then(|p| p.name.clone()), "best": best}),
    ));
    let t = r.identity.as_ref().and_then(|i| i.time_unix);
    checks.push(check(
        "clock",
        match t { None => State::Unknown, Some(t) if t < SANE_CLOCK_UNIX || (t - station_unix).abs() > 120.0 => State::Warn, _ => State::Ok },
        json!({"skew_s": t.map(|t| (t - station_unix).round()), "reset": t.map(|t| t < SANE_CLOCK_UNIX)}),
    ));
    let root = r.health.as_ref().and_then(|h| h.disks.iter().find(|d| d.mount == "/"));
    checks.push(check(
        "disk",
        match root {
            None => State::Unknown,
            Some(d) => {
                let gib = d.avail as f64 / GIB;
                let pct = if d.total > 0 { 100.0 * d.avail as f64 / d.total as f64 } else { 100.0 };
                // the logger writes about 7 GB an hour
                if has(ws, &["disk.readonly"]) || gib < 2.0 || pct < 3.0 { State::Fail } else if gib < 15.0 || pct < 10.0 { State::Warn } else { State::Ok }
            }
        },
        json!({"avail": root.map(|d| d.avail), "total": root.map(|d| d.total)}),
    ));
    checks
}

fn has_attention(ws: &[Warning], codes: &[&str]) -> bool {
    ws.iter().any(|w| codes.contains(&w.code) && w.tier >= Tier::Attention)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::derive;
    use crate::warnings::{Ctx, evaluate as warn};

    fn fixture(name: &str) -> ProbeReport {
        let p = format!("{}/../../fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        ProbeReport::parse(&std::fs::read(p).unwrap()).unwrap()
    }

    fn ready(r: &ProbeReport, unix: f64) -> Readiness {
        let ws = warn(r, &Ctx { station_unix: unix, prev: None });
        evaluate(r, derive::active_build(r).as_ref(), &ws, unix, None)
    }

    fn state(r: &Readiness, id: &str) -> State {
        r.checks.iter().find(|c| c.id == id).unwrap_or_else(|| panic!("no check {id}")).state
    }

    fn check_of<'a>(r: &'a Readiness, id: &str) -> &'a Check {
        r.checks.iter().find(|c| c.id == id).unwrap()
    }

    /// Poori runs on `poori.port` and reports its packets in its own status line; the checks say which link.
    #[test]
    fn the_link_checks_follow_the_protocol() {
        let mut r = fixture("probe_vns_full.json");
        let t = r.identity.as_ref().unwrap().time_unix.unwrap();
        let rd = ready(&r, t);
        assert_eq!((check_of(&rd, "uart").params["protocol"].clone(), check_of(&rd, "mohajer").params["protocol"].clone()), (json!("mohajer"), json!("mohajer")));
        assert_eq!(check_of(&rd, "uart").params["port"], json!("/dev/ttyTHS1"));
        // the flight config switched to Poori on ttyTHS2, and BASIR's log shows Poori's status line
        let path = "/home/vns/Desktop/moj/Basir_HIL_06314e5/config/serial_hil_imx_flight.cfg";
        for c in r.builds.iter_mut().flat_map(|b| b.builds.iter_mut()).flat_map(|b| b.configs.iter_mut()).chain(r.configs.iter_mut().flatten()).filter(|c| c.path == path) {
            if let Some(kv) = c.kv.as_mut() {
                kv.insert("poori.enabled".into(), "true".into());
                kv.insert("poori.port".into(), "/dev/ttyTHS2".into());
            }
        }
        let rt = r.runtime.as_mut().unwrap();
        rt.link = Some("poori".into());
        rt.mohajer_pkts = Some(250);
        rt.crc_fail = Some(4);
        let rd = ready(&r, t);
        let uart = check_of(&rd, "uart");
        assert_eq!((uart.params["protocol"].clone(), uart.params["port"].clone()), (json!("poori"), json!("/dev/ttyTHS2")));
        let pk = check_of(&rd, "mohajer");
        assert_eq!((pk.params["protocol"].clone(), pk.params["packets"].clone(), pk.params["crc_fail"].clone()), (json!("poori"), json!(250), json!(4)));
        // without a status line yet, the config decides; a build that does not read [poori] runs MOHAJER
        r.runtime.as_mut().unwrap().link = None;
        assert_eq!(link_protocol(&r, r.configs.as_ref().unwrap().iter().find(|c| c.path == path).and_then(|c| c.kv.as_ref()), None), "poori");
        let b = r.build("Basir_HIL_06314e5").unwrap();
        assert_eq!(link_protocol(&r, r.configs.as_ref().unwrap().iter().find(|c| c.path == path).and_then(|c| c.kv.as_ref()), Some(b)), "mohajer", "06314e5 has no [poori]");
        // MOHAJER: hil_serial.port overrides streamer.port, as BASIR reads them
        let kv: BTreeMap<String, String> = [("streamer.port".to_string(), "/dev/ttyTHS1".to_string()), ("hil_serial.port".to_string(), "/dev/ttyUSB0".to_string())].into();
        assert_eq!(link_port(&kv, "mohajer").as_deref(), Some("/dev/ttyUSB0"));
        assert_eq!(link_port(&BTreeMap::new(), "poori").as_deref(), Some("/dev/ttyTHS1"), "Poori's default");
    }

    #[test]
    fn a_troubled_board_is_blocked_and_says_why() {
        let r = fixture("probe_troubled_full.json");
        let rd = ready(&r, 1_792_600_000.0);
        assert_eq!(rd.state, Overall::Blocked);
        assert_eq!(state(&rd, "service"), State::Fail, "restart loop");
        assert_eq!(state(&rd, "config"), State::Fail, "missing DEM");
        assert_eq!(state(&rd, "disk"), State::Fail);
        assert_eq!(state(&rd, "clock"), State::Warn);
    }

    #[test]
    fn a_healthy_board_needs_attention_for_what_is_wrong_with_it() {
        let r = fixture("probe_vns_full.json");
        let t = r.identity.as_ref().unwrap().time_unix.unwrap();
        let rd = ready(&r, t);
        assert_ne!(rd.state, Overall::Blocked, "{:?}", rd.checks);
        assert_eq!(state(&rd, "service"), State::Ok);
        assert_eq!(state(&rd, "map"), State::Ok);
        let sw = rd.checks.iter().find(|c| c.id == "software").unwrap();
        assert_eq!(sw.params["build"], json!("Basir_HIL_06314e5"));
    }

    #[test]
    fn silent_mohajer_is_not_green() {
        let mut r = fixture("probe_vns_full.json");
        let t = r.identity.as_ref().unwrap().time_unix.unwrap();
        r.runtime = Some(crate::model::Runtime { pid: Some(1234), log: Some("/x/basir.log".into()), mohajer_pkts: Some(0), ..Default::default() });
        assert_eq!(state(&ready(&r, t), "mohajer"), State::Warn);
        r.runtime.as_mut().unwrap().mohajer_pkts = Some(5000);
        r.runtime.as_mut().unwrap().log_age_s = Some(2.0);
        assert_eq!(state(&ready(&r, t), "mohajer"), State::Ok);
        // the counter did not move since the last look: the packets stopped
        let prev = r.clone();
        let ws = warn(&r, &Ctx { station_unix: t, prev: None });
        let again = evaluate(&r, derive::active_build(&r).as_ref(), &ws, t, Some(&prev));
        assert_eq!(state(&again, "mohajer"), State::Warn);
        assert_eq!(config_mode(&[("data.file".to_string(), "/x".to_string())].into_iter().collect()), "dataset");
    }

    /// More than the two configs in the active build: attention, with the clean-up as the fix; two: fine.
    #[test]
    fn the_config_folder_holds_its_two() {
        let mut r = fixture("probe_vns_full.json");
        let t = r.identity.as_ref().unwrap().time_unix.unwrap();
        let rd = ready(&r, t);
        let c = check_of(&rd, "configs");
        assert_eq!(c.state, State::Warn);
        assert_eq!((c.params["build"].clone(), c.params["flight"].clone(), c.params["hil"].clone()), (json!("Basir_HIL_06314e5"), json!("serial_hil_imx_flight.cfg"), json!("serial_hil_dataset.cfg")));
        assert!(c.params["configs"].as_u64().unwrap() > 50, "{:?}", c.params);
        let b = r.builds.as_mut().unwrap().builds.iter_mut().find(|b| b.name == "Basir_HIL_06314e5").unwrap();
        b.configs.retain(|c| c.name.starts_with("serial_hil_imx_flight") || c.name == "serial_hil_dataset.cfg");
        b.config_backups.clear();
        let rd = ready(&r, t);
        assert_eq!(state(&rd, "configs"), State::Ok);
        assert_eq!(check_of(&rd, "configs").params["extras"], json!(0));
    }

    #[test]
    fn a_logger_board_is_judged_as_a_logger() {
        let mut r = fixture("probe_vns_full.json");
        let t = r.identity.as_ref().unwrap().time_unix.unwrap();
        for u in r.services.as_mut().unwrap().units.iter_mut() {
            match u.name.as_deref().unwrap_or("") {
                "basir-hil.service" | "basir-bridge.service" => {
                    u.active = Some("inactive".into());
                    u.enabled = Some("disabled".into());
                    u.main_pid = 0;
                }
                "camera_logger.service" => {
                    u.active = Some("active".into());
                    u.enabled = Some("enabled".into());
                    u.load = Some("loaded".into());
                }
                _ => {}
            }
        }
        assert_eq!(derive::board_mode(&r), "logger");
        r.logger = Some(crate::model::LoggerRuntime { active: true, serial_age_s: Some(0.4), rgb_age_s: Some(0.2), ir_age_s: Some(9.0), ..Default::default() });
        let rd = ready(&r, t);
        assert_eq!(state(&rd, "logger_service"), State::Ok);
        assert_eq!(state(&rd, "logger_rgb"), State::Ok);
        assert_eq!(state(&rd, "logger_ir"), State::Warn, "thermal camera stopped writing");
        assert!(rd.checks.iter().all(|c| c.id != "software"), "BASIR checks do not apply");
        let ws = warn(&r, &Ctx { station_unix: t, prev: None });
        assert!(ws.iter().all(|w| w.code != "service.stopped"), "a logger board's stopped BASIR is not a fault");
        // MOHAJER silent: the logger waits, the cameras are not judged
        r.logger.as_mut().unwrap().serial_age_s = Some(60.0);
        let rd = ready(&r, t);
        assert_eq!(state(&rd, "mohajer_serial"), State::Warn);
        assert_eq!(state(&rd, "logger_rgb"), State::Unknown);
    }
}
