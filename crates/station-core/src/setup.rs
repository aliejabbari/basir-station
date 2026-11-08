//! "Is this board set up?" — the one-time things a new board needs before it can fly BASIR, each
//! with what fixes it. The daily question ("ready for a test?") is `readiness`; this is the list an
//! operator walks once, after flashing, in about twenty minutes:
//!
//! JetPack L4T 36.4 → the IMX296 driver → BASIR (code, TensorRT engine, runtime libraries) → its
//! services, at boot → the UART to MOHAJER → MAXN_SUPER → the clock → the map and DEM → this
//! camera's own calibration → no old station agent.

use serde::Serialize;
use serde_json::{Value, json};

use crate::actions::Action;
use crate::derive::{self, SANE_CLOCK_UNIX, SERVICE};
use crate::model::ProbeReport;
use crate::readiness::{State, check, Check};
use crate::warnings;

/// What fixes an item: an action on this board, a page of the station, or a copy of BASIR.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Fix {
    Action { action: Action },
    Page { page: &'static str },
    /// Copy BASIR from another board or install a package.
    Software,
    /// Flash the board (from the boards screen, on Ubuntu).
    Flash,
    /// A step of the new-board wizard (the camera driver: it needs to know the carrier).
    Wizard,
}

#[derive(Debug, Clone, Serialize)]
pub struct Item {
    #[serde(flatten)]
    pub check: Check,
    pub fix: Option<Fix>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Setup {
    /// How many items are done.
    pub done: usize,
    pub items: Vec<Item>,
}

fn item(c: Check, fix: Option<Fix>) -> Item {
    let fix = if c.state == State::Ok { None } else { fix };
    Item { check: c, fix }
}

pub fn checklist(r: &ProbeReport, station_unix: f64) -> Setup {
    let mut items = Vec::new();
    let id = r.identity.as_ref();

    // 1. JetPack: the builds and engines are made for L4T 36.4
    let l4t = id.and_then(|i| i.l4t.clone());
    items.push(item(
        check("l4t", match &l4t { None => State::Unknown, Some(v) if v.starts_with("36.4") => State::Ok, Some(_) => State::Fail }, json!({"l4t": l4t, "model": id.and_then(|i| i.model.clone())})),
        Some(Fix::Flash),
    ));

    // 2. the camera driver (vendor kernels carry it; stock JetPack does not)
    let video = r.devices.as_ref().map(|d| d.video.clone()).unwrap_or_default();
    let imx = video.iter().find(|v| v.name.as_deref().unwrap_or("").to_ascii_lowercase().contains("imx296"));
    items.push(item(
        check(
            "camera_driver",
            if r.devices.is_none() { State::Unknown } else if imx.is_some() { State::Ok } else { State::Fail },
            json!({"video": video.iter().map(|v| format!("{} {}", v.path, v.name.as_deref().unwrap_or(""))).collect::<Vec<_>>()}),
        ),
        Some(Fix::Wizard),
    ));

    // 3. BASIR itself
    let active = derive::active_build(r);
    let build = active.as_ref().and_then(|a| a.unit_build.as_deref()).and_then(|n| r.build(n));
    let binary_ok = build.and_then(|b| b.main_binary()).map(|b| b.exec && b.size > 0).unwrap_or(false);
    let moj = r.data.as_ref().and_then(|d| d.moj.first());
    let runtime_libs = moj.map(|m| !m.runtime_libs.is_empty()).unwrap_or(false);
    let engines = moj.map(|m| m.engines.len()).unwrap_or(0);
    let ws = warnings::evaluate(r, &warnings::Ctx { station_unix, prev: None });
    let libs_missing = ws.iter().any(|w| w.code == "build.libs_missing");
    items.push(item(
        check(
            "basir",
            if r.builds.is_none() { State::Unknown } else if !binary_ok || libs_missing || !runtime_libs { State::Fail } else if engines == 0 { State::Warn } else { State::Ok },
            json!({"build": build.map(|b| b.name.clone()), "commit": build.and_then(|b| b.commit()).map(|c| c.chars().take(7).collect::<String>()),
                   "runtime_libs": runtime_libs, "engines": engines, "libs_missing": libs_missing}),
        ),
        Some(Fix::Software),
    ));

    // 4. the services, started at boot
    let hil = r.unit(SERVICE).filter(|u| u.installed());
    let bridge = r.unit("basir-bridge.service").filter(|u| u.installed());
    let enabled = hil.map(|u| u.is_enabled()).unwrap_or(false) && bridge.map(|u| u.is_enabled()).unwrap_or(false);
    items.push(item(
        check(
            "services",
            if r.services.is_none() { State::Unknown } else if hil.is_none() || bridge.is_none() { State::Fail } else if !enabled { State::Warn } else { State::Ok },
            json!({"basir_hil": hil.map(|u| u.enabled.clone()), "basir_bridge": bridge.map(|u| u.enabled.clone()), "active": hil.map(|u| u.is_active())}),
        ),
        if hil.is_some() && bridge.is_some() { Some(Fix::Action { action: Action::EnableServices }) } else { Some(Fix::Software) },
    ));

    // 5. the UART to MOHAJER: there, open to the user (dialout), and no login prompt on it
    // (always the 40-pin header's UART, read from sysfs: a fixed hardware fact, never a choice)
    let header = header_uart(r);
    let port = header.port.clone();
    let dev = port.as_ref().and_then(|p| r.devices.as_ref().and_then(|d| d.serial.iter().find(|s| &s.path == p)));
    let dialout = id.map(|i| i.groups.iter().any(|g| g == "dialout")).unwrap_or(false);
    let getty = port.as_ref().and_then(|p| r.devices.as_ref().and_then(|d| d.gettys.iter().find(|g| &g.tty == p)));
    items.push(item(
        check(
            "uart_setup",
            if r.devices.is_none() { State::Unknown } else if dev.is_none() { State::Warn } else if !dialout || getty.is_some() { State::Warn } else { State::Ok },
            json!({"port": port, "exists": dev.is_some(), "dialout": dialout, "getty": getty.and_then(|g| g.unit.clone()),
                   "known": header.port.is_some(), "reason": header.reason, "controller": header.controller}),
        ),
        if dev.is_some() { Some(Fix::Action { action: Action::PrepareUart }) } else { None },
    ));

    // 6. power
    let pm = r.health.as_ref().map(|h| &h.power_mode);
    let best = pm.and_then(|p| p.modes.iter().map(|m| m.name.clone()).find(|n| n.contains("MAXN")));
    let now = pm.and_then(|p| p.name.clone());
    items.push(item(
        check("power", match (&now, &best) { (Some(n), Some(b)) if n != b => State::Warn, (Some(_), _) => State::Ok, _ => State::Unknown }, json!({"mode": now, "best": best})),
        best.clone().map(|mode| Fix::Action { action: Action::SetPowerMode { mode } }),
    ));

    // 7. clock
    let t = id.and_then(|i| i.time_unix);
    items.push(item(
        check("clock", match t { None => State::Unknown, Some(t) if t < SANE_CLOCK_UNIX || (t - station_unix).abs() > 120.0 => State::Warn, _ => State::Ok }, json!({"skew_s": t.map(|t| (t - station_unix).round())})),
        Some(Fix::Action { action: Action::SetClock }),
    ));

    // 8. map and DEM
    let tiles = r.data.as_ref().and_then(|d| d.tiles.first());
    let dem = r.data.as_ref().and_then(|d| d.dem.first());
    let z18 = tiles.and_then(|t| t.zooms.get("18")).map(|z| z.columns).unwrap_or(0);
    items.push(item(
        check(
            "maps",
            if r.data.is_none() { State::Unknown } else if !tiles.map(|t| t.exists).unwrap_or(false) || z18 == 0 || !dem.map(|d| d.exists).unwrap_or(false) { State::Fail } else { State::Ok },
            json!({"zoom18_columns": z18, "dem": dem.map(|d| d.exists)}),
        ),
        Some(Fix::Page { page: "map" }),
    ));

    // 9. this camera's own calibration in the camera config
    let cam_cfg = crate::actions::pick_base_config(r);
    let cfg = cam_cfg.as_deref().and_then(|p| r.builds().iter().flat_map(|b| b.configs.iter()).find(|c| c.path == p));
    let kashan = ws.iter().any(|w| w.code == "config.kashan_camera");
    let label = cfg.and_then(|c| c.label.clone());
    items.push(item(
        check("calibration", if cfg.is_none() { State::Unknown } else if label.is_none() || kashan { State::Warn } else { State::Ok }, json!({"label": label, "config": cam_cfg})),
        Some(Fix::Page { page: "camera" }),
    ));

    // 10. the old station's agent (root, no password, port 7710) has no place on a board
    let agent = r.unit("basir-agent.service").map(|u| u.is_active() || u.is_enabled()).unwrap_or(false);
    items.push(item(check("legacy_agent", if r.services.is_none() { State::Unknown } else if agent { State::Warn } else { State::Ok }, json!({})), Some(Fix::Action { action: Action::DisableLegacyAgent })));

    let done = items.iter().filter(|i| i.check.state == State::Ok).count();
    Setup { done, items }
}

/// Params for the UI that do not fit a check (kept for symmetry with readiness).
pub fn summary(s: &Setup) -> Value {
    json!({"done": s.done, "total": s.items.len()})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> ProbeReport {
        let p = format!("{}/../../fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        ProbeReport::parse(&std::fs::read(p).unwrap()).unwrap()
    }

    fn state(s: &Setup, id: &str) -> State {
        s.items.iter().find(|i| i.check.id == id).unwrap().check.state
    }

    #[test]
    fn a_set_up_board_has_its_basics() {
        let r = fixture("probe_vns_full.json");
        let t = r.identity.as_ref().unwrap().time_unix.unwrap();
        let s = checklist(&r, t);
        assert_eq!(state(&s, "l4t"), State::Ok);
        assert_eq!(state(&s, "camera_driver"), State::Ok, "imx296 on /dev/video0");
        assert_eq!(state(&s, "services"), State::Ok);
        assert_eq!(state(&s, "maps"), State::Ok);
        assert_eq!(state(&s, "legacy_agent"), State::Warn, "vns still runs basir-agent");
        assert!(s.items.iter().filter(|i| i.check.state == State::Ok).all(|i| i.fix.is_none()));
    }

    #[test]
    fn a_new_board_without_camera_driver_or_basir() {
        let mut r = fixture("probe_vns_full.json");
        r.devices.as_mut().unwrap().video.clear();
        r.identity.as_mut().unwrap().l4t = Some("36.3.0".into());
        r.builds.as_mut().unwrap().builds.clear();
        let t = r.identity.as_ref().unwrap().time_unix.unwrap();
        let s = checklist(&r, t);
        assert_eq!(state(&s, "camera_driver"), State::Fail);
        assert_eq!(state(&s, "l4t"), State::Fail);
        assert!(matches!(s.items.iter().find(|i| i.check.id == "basir").unwrap().fix, Some(Fix::Software)));
        assert!(matches!(s.items.iter().find(|i| i.check.id == "camera_driver").unwrap().fix, Some(Fix::Wizard)), "the wizard installs the driver");
    }
}

// ─────────────────────────── the autopilot's UART ───────────────────────────

/// One carrier family's 40-pin header UART: the module family it holds (matched in the board's model
/// string), the carriers of that family, and the UART controller wired to the header's pins 8 and 10.
/// These are hardware facts, not settings: BASIR always talks to the autopilot on this UART.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct HeaderUartMap {
    pub family: &'static str,
    /// Any of these in the model string (`/proc/device-tree/model`) selects this family.
    #[serde(skip)]
    pub model_has: &'static [&'static str],
    /// The carriers of this family whose 40-pin header is known (the fleet's carrier first).
    pub carriers: &'static [&'static str],
    /// The controller behind the header's UART, as sysfs names it (`/sys/class/tty/ttyTHSn/device`).
    pub controller: &'static str,
    pub pins: &'static str,
}

/// The 40-pin header UART of each carrier family. On Orin (Orin Nano, Orin NX and their carriers: the
/// Seeed reComputer A603, the Orin Nano developer kit p3768, the reComputer J401) and on Xavier it is
/// UARTA, `3100000.serial`; on the Jetson Nano developer kit it is UARTB, `70006040.serial`. JetPack
/// renamed the tty between releases (ttyTHS0 on JetPack 5 Orin, ttyTHS1 on JetPack 6), so the tty is
/// always read from sysfs, never guessed from a number.
pub const HEADER_UARTS: &[HeaderUartMap] = &[
    HeaderUartMap { family: "orin", model_has: &["Orin"], carriers: &["seeed_a603", "orin_nano_devkit", "recomputer_j401"], controller: "3100000.serial", pins: "8/10" },
    HeaderUartMap { family: "xavier", model_has: &["Xavier"], carriers: &["xavier_nx_devkit", "agx_xavier_devkit"], controller: "3100000.serial", pins: "8/10" },
    HeaderUartMap { family: "nano", model_has: &["Jetson Nano", "jetson-nano"], carriers: &["nano_devkit"], controller: "70006040.serial", pins: "8/10" },
];

/// The UART BASIR uses for the autopilot (MOHAJER or Poori) on this board: the 40-pin header's UART,
/// found from the board's model and the controllers sysfs reports. `port` is `None` when the station
/// cannot know it, and `reason` says why; the UI then says so instead of guessing.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct HeaderUart {
    pub port: Option<String>,
    pub controller: Option<String>,
    pub family: Option<String>,
    pub carriers: Vec<String>,
    pub pins: Option<String>,
    /// `header_uart` (found), `unknown_model` (no family in the table), `controller_absent` (the
    /// controller is not among the board's ttys, or the probe read no controllers), `no_devices`.
    pub reason: &'static str,
}

pub fn header_uart(r: &ProbeReport) -> HeaderUart {
    let model = r.identity.as_ref().and_then(|i| i.model.clone()).unwrap_or_default();
    let mut out = HeaderUart { port: None, controller: None, family: None, carriers: vec![], pins: None, reason: "no_devices" };
    let Some(map) = HEADER_UARTS.iter().find(|m| m.model_has.iter().any(|k| model.contains(k))) else {
        out.reason = "unknown_model";
        return out;
    };
    out.family = Some(map.family.to_string());
    out.carriers = map.carriers.iter().map(|c| c.to_string()).collect();
    out.controller = Some(map.controller.to_string());
    out.pins = Some(map.pins.to_string());
    let Some(dv) = r.devices.as_ref() else { return out };
    match dv.serial.iter().find(|s| s.path.starts_with("/dev/ttyTHS") && s.controller.as_deref() == Some(map.controller)) {
        Some(s) => {
            out.port = Some(s.path.clone());
            out.reason = "header_uart";
        }
        None => out.reason = "controller_absent",
    }
    out
}

/// The serial line BASIR talks to the autopilot on: the 40-pin header's UART (see `header_uart`).
pub fn mohajer_port(r: &ProbeReport) -> Option<String> {
    header_uart(r).port
}

#[cfg(test)]
mod port_tests {
    use super::*;
    use crate::model::{Devices, Identity, SerialDev};

    fn board(model: &str, lines: &[(&str, &str)]) -> ProbeReport {
        let serial = lines.iter().map(|(p, c)| SerialDev { path: (*p).into(), controller: Some((*c).into()), ..Default::default() }).collect();
        ProbeReport {
            identity: Some(Identity { model: Some(model.into()), ..Default::default() }),
            devices: Some(Devices { serial, ..Default::default() }),
            ..Default::default()
        }
    }

    const ORIN: &str = "NVIDIA Jetson Orin Nano Engineering Reference Developer Kit Super";

    #[test]
    fn the_40_pin_uart_is_read_from_sysfs() {
        // JetPack 5 Orin: pins 8/10 were ttyTHS0
        assert_eq!(mohajer_port(&board(ORIN, &[("/dev/ttyTHS0", "3100000.serial"), ("/dev/ttyTHS1", "3140000.serial")])).as_deref(), Some("/dev/ttyTHS0"));
        // JetPack 6 Orin (the A603 and the developer kit alike)
        let h = header_uart(&board(ORIN, &[("/dev/ttyTHS1", "3100000.serial"), ("/dev/ttyTHS2", "3140000.serial"), ("/dev/ttyTCU0", "serial")]));
        assert_eq!((h.port.as_deref(), h.reason, h.family.as_deref()), (Some("/dev/ttyTHS1"), "header_uart", Some("orin")));
        assert!(h.carriers.iter().any(|c| c == "seeed_a603"));
        // Jetson Nano: UARTB
        assert_eq!(mohajer_port(&board("NVIDIA Jetson Nano Developer Kit", &[("/dev/ttyTHS1", "70006040.serial"), ("/dev/ttyTHS2", "70006200.serial")])).as_deref(), Some("/dev/ttyTHS1"));
    }

    #[test]
    fn nothing_is_guessed() {
        // a known family without its controller among the ttys: no port, never "ttyTHS1 probably"
        let h = header_uart(&board(ORIN, &[("/dev/ttyTHS3", "x.serial"), ("/dev/ttyTHS1", "y.serial")]));
        assert_eq!((h.port, h.reason), (None, "controller_absent"));
        // an unknown module family
        let h = header_uart(&board("Raspberry Pi 4", &[("/dev/ttyTHS1", "3100000.serial")]));
        assert_eq!((h.port, h.reason), (None, "unknown_model"));
        // no devices read yet
        let mut r = board(ORIN, &[]);
        r.devices = None;
        assert_eq!(header_uart(&r).reason, "no_devices");
    }
}
