//! Writes the demo boards' snapshots, computed by the real core, for the UI's browser
//! preview (where there is no Rust backend):  cargo run --example demo_snapshots > src/demo/snapshots.json

use serde_json::json;
use station_core::actions::{self, Action};
use station_core::{cfg, cfg_settings, demo, probe, recordings, snapshot, station};

fn main() {
    let now = probe::now_unix();
    let mut boards = Vec::new();
    for b in demo::BOARDS {
        let full = b.full();
        let q0 = b.quick(0);
        let q1 = b.quick(1);
        let prev = probe::merge(&full, &q0);
        let mut cur = probe::merge(&full, &q1);
        // MOHAJER's packet counter moves between two looks, as it does on a board that receives
        if let Some(rt) = cur.runtime.as_mut() {
            rt.mohajer_pkts = rt.mohajer_pkts.map(|n| n + 300);
        }
        let snap = snapshot::build(cur, Some(&prev), now);
        let mut compat = serde_json::Map::new();
        if let Some(active) = &snap.active {
            if let Some(c) = station_core::warnings::active_config(&snap.report, Some(active)) {
                if let Some(kv) = &c.kv {
                    for build in snap.report.builds().iter().filter(|x| x.alias_of.is_none()) {
                        if let Some(bin) = build.main_binary().filter(|x| x.scanned()) {
                            compat.insert(build.name.clone(), serde_json::to_value(cfg::compatibility(kv, bin)).unwrap());
                        }
                    }
                }
            }
        }
        // plans the demo can show (it cannot run them)
        let mut wanted: Vec<Action> = vec![
            Action::SetClock,
            Action::DisableLegacyAgent,
            Action::Service { unit: "basir-hil.service".into(), op: "restart".into() },
            Action::Service { unit: "basir-hil.service".into(), op: "start".into() },
            Action::Service { unit: "basir-hil.service".into(), op: "stop".into() },
            Action::Service { unit: "basir-bridge.service".into(), op: "restart".into() },
        ];
        let service_build = snap.active.as_ref().and_then(|a| a.unit_build.clone());
        for build in snap.report.builds().iter().filter(|x| x.alias_of.is_none()) {
            if Some(&build.name) != service_build.as_ref() {
                wanted.push(Action::SwitchBuild { to_build: build.name.clone() });
            } else {
                wanted.push(Action::AddNoViz { build: build.name.clone() });
                for c in build.configs.iter().filter(|c| c.missing_inputs == 0) {
                    wanted.push(Action::SelectConfig { build: build.name.clone(), config: c.path.clone() });
                }
            }
        }
        // a HIL on every recording (the UI patches the config name into these), the power mode, a config of another build
        let pre = station::preflight_base(&snap.report);
        for run in snap.report.runs.iter().flatten().flat_map(|r| r.runs.iter()) {
            wanted.push(Action::PrepareHil { recording: run.path.clone(), name: "HIL_demo_name".into(), base_config: None });
        }
        if let Some(best) = snap.report.health.as_ref().and_then(|h| h.power_mode.modes.iter().find(|m| m.name.contains("MAXN"))) {
            wanted.push(Action::SetPowerMode { mode: best.name.clone() });
        }
        for build in snap.report.builds().iter().filter(|x| x.alias_of.is_none()) {
            for c in build.configs.iter().filter(|c| c.missing_inputs == 0).take(60) {
                wanted.push(Action::Activate { config: c.path.clone() });
            }
        }
        // what a preflight says about each recording
        let mut preflights = serde_json::Map::new();
        for run in snap.report.runs.iter().flatten().flat_map(|r| r.runs.iter()) {
            let mut p = pre.clone();
            p.coverage = snap.report.coverage.iter().flatten().find(|c| c.path == run.path).cloned();
            preflights.insert(run.path.clone(), serde_json::to_value(&p).unwrap());
        }
        // the recordings as they are first listed (nothing analysed) and once every one has been read
        let runs = snap.report.runs.clone().unwrap_or_default();
        let mut cache = std::collections::BTreeMap::new();
        for e in runs.iter().flat_map(|r| r.runs.iter()) {
            if let Some(a) = snap.report.analysis.iter().flatten().find(|a| a.path == e.path) {
                cache.insert(recordings::signature(e), a.clone());
            }
        }
        let rec_first = recordings::views(&runs, &std::collections::BTreeMap::new());
        let rec_full = recordings::views(&runs, &cache);
        // the settings form of every config whose text the probe read (the demo cannot re-check pending changes)
        let mut settings = serde_json::Map::new();
        for c in snap.report.configs.iter().flatten().chain(snap.report.builds().iter().flat_map(|b| b.configs.iter())).filter(|c| c.text.is_some()) {
            if !settings.contains_key(&c.path) {
                settings.insert(c.path.clone(), serde_json::to_value(cfg_settings::evaluate(&snap.report, c, None, &[])).unwrap());
            }
        }
        let mut plans = serde_json::Map::new();
        for a in wanted {
            let files = demo::files_for(&snap.report, &actions::files_needed(&snap.report, &a));
            if let Ok(p) = actions::plan(&snap.report, &a, &files, now) {
                plans.insert(serde_json::to_value(&a).unwrap().to_string(), serde_json::to_value(&p).unwrap());
            }
        }
        boards.push(json!({"id": b.id, "name": b.name, "host": b.host, "snapshot": snap, "compat": compat, "plans": plans, "settings": settings, "preflights": preflights, "recordings_first": rec_first, "recordings_full": rec_full}));
    }
    println!("{}", serde_json::to_string(&json!({"generated_unix": now, "boards": boards})).unwrap());
}
