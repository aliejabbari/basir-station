//! Read-only smoke test against a real board: connect, probe, list and read recordings, check the map
//! under one, and print what the station would show. Nothing on the board is changed.
//!
//!   STATION_PW=... cargo run --example board_smoke -- <host> <user> [recordings-to-read]

use std::sync::Arc;
use std::time::Instant;

use station_core::download;
use station_core::fleet::{AuthKind, Profile};
use station_core::live::LiveView;
use station_core::snapshot::Snapshot;
use station_core::station::{BoardEvent, Events, Secrets, Station};

struct Quiet;
impl Events for Quiet {
    fn snapshot(&self, _: &str, _: &Snapshot) {}
    fn board_event(&self, _: &BoardEvent) {}
    fn scan_progress(&self, _: usize, _: usize) {}
    fn live(&self, _: &str, _: &LiveView) {}
    fn download(&self, _: &download::Progress) {}
}
struct Vault;
impl Secrets for Vault {
    fn get(&self, _: &str) -> Option<String> {
        None
    }
    fn set(&self, _: &str, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn delete(&self, _: &str) {}
}

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (host, user) = (a[1].clone(), a[2].clone());
    let n_read: usize = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(3);
    let pw = std::env::var("STATION_PW").expect("STATION_PW");
    let dir = std::env::temp_dir().join(format!("station-smoke-{}", std::process::id()));
    let st = Station::new(&dir, Arc::new(Quiet), Arc::new(Vault));
    let p = st.save_profile(Profile { host, user, auth: AuthKind::Password, ..Default::default() }, None).await.unwrap();
    let t0 = Instant::now();
    let r = st.connect(&p.id, Some(pw)).await.expect("connect");
    let id = r.snapshot.report.identity.clone().unwrap_or_default();
    println!("connected in {:.1}s: {} serial {:?} L4T {:?}", t0.elapsed().as_secs_f64(), id.hostname.clone().unwrap_or_default(), id.serial, id.l4t);
    println!("probe: {} ms, truncated {}", r.snapshot.report.elapsed_ms, r.snapshot.report.truncated);
    let rd = &r.snapshot.readiness;
    println!("readiness: {:?}", rd.state);
    for c in &rd.checks {
        println!("  {:<10} {:?} {}", c.id, c.state, serde_json::to_string(&c.params).unwrap());
    }
    println!("warnings by tier:");
    for w in &r.snapshot.warnings {
        println!("  {:?} {}", w.tier, w.code);
    }
    let t0 = Instant::now();
    let roots = st.recordings("{}".replace("{}", &p.id).as_str()).await.expect("recordings");
    println!("recordings listed in {:.2}s", t0.elapsed().as_secs_f64());
    let mut paths = Vec::new();
    for root in &roots {
        println!("  {} ({}): {} items, {} empty", root.root, root.kind, root.items.len(), root.empty);
        for it in root.items.iter().take(4) {
            println!("    {} images {} bytes {}", it.entry.name, it.entry.images, it.entry.total_file_bytes());
        }
        paths.extend(root.items.iter().filter(|i| i.verdict.quality != station_core::recordings::Quality::Empty).take(n_read).map(|i| i.entry.path.clone()));
    }
    let mut last = roots;
    for path in paths.iter().take(n_read) {
        let t0 = Instant::now();
        last = st.analyze_recording(&p.id, path).await.expect("analyze");
        let it = last.iter().flat_map(|r| r.items.iter()).find(|i| &i.entry.path == path).unwrap();
        let v = &it.verdict;
        println!(
            "read {} in {:.1}s: flew {:?} quality {:?} hil {} position {:?} usable {} notes {:?}",
            it.entry.name,
            t0.elapsed().as_secs_f64(),
            v.flew,
            v.quality,
            v.hil_ready,
            v.position,
            v.usable,
            v.notes.iter().map(|n| n.code).collect::<Vec<_>>()
        );
        if let Some(a) = &it.analysis {
            println!("    rows {} images {} packets {} window {:?} counters {:?}..{:?}", a.rows, a.images, a.packet_rows, a.window.as_ref().map(|w| (w.takeoff_s, w.flight_s, w.basis.clone())), a.fc_lo, a.fc_hi);
        }
    }
    if let Some(rec) = last.iter().flat_map(|r| r.items.iter()).find(|i| i.verdict.hil_ready) {
        let t0 = Instant::now();
        let pre = st.hil_preflight(&p.id, &rec.entry.path).await.expect("preflight");
        println!("preflight for {} in {:.1}s: build {:?} base {:?} label {:?} tiles {:?} dem {:?}", rec.entry.name, t0.elapsed().as_secs_f64(), pre.service_build, pre.default_base, pre.label, pre.tiles_root, pre.dem_path);
        if let Some(c) = &pre.coverage {
            println!("    coverage: points {} under {} ring {}/{} worst {:?} dem {}/{} err {:?}", c.points, c.under, c.ring_complete, c.ring_samples, c.ring_worst_pct, c.dem_valid, c.dem_points, c.error);
        }
        let plan = st.plan_action(&p.id, station_core::actions::Action::PrepareHil { recording: rec.entry.path.clone(), name: "HIL_smoke_test".into(), base_config: None }).await;
        match plan {
            Ok(pl) => println!("plan (not run): {} steps, notes {:?}", pl.steps.len(), pl.notes.iter().map(|n| n.code).collect::<Vec<_>>()),
            Err(e) => println!("plan error: {e}"),
        }
    }
    st.disconnect(&p.id).await;
    let _ = std::fs::remove_dir_all(&dir);
}
