//! The new pages against a real board: map inventory and comparison, the setup checklist, and the
//! camera (which stops basir-hil while it runs and starts it again).
//!
//!   STATION_PW=... cargo run --example board_features -- <host> <user> [map folder on this PC] [--camera] [--wheels DIR]

use std::sync::Arc;
use std::time::{Duration, Instant};

use station_core::download;
use station_core::fleet::{AuthKind, Profile};
use station_core::live::LiveView;
use station_core::maps::Region;
use station_core::snapshot::Snapshot;
use station_core::station::{BoardEvent, CameraOptions, Events, MapSide, Secrets, Station};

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
    let folder = a.get(3).filter(|s| !s.starts_with("--")).cloned();
    let camera = a.iter().any(|x| x == "--camera");
    let wheels = a.iter().position(|x| x == "--wheels").and_then(|i| a.get(i + 1)).map(std::path::PathBuf::from);
    let pw = std::env::var("STATION_PW").expect("STATION_PW");
    let dir = std::env::temp_dir().join(format!("station-features-{}", std::process::id()));
    let st = Station::new(&dir, Arc::new(Quiet), Arc::new(Vault));
    let p = st.save_profile(Profile { host, user, auth: AuthKind::Password, ..Default::default() }, None).await.unwrap();
    let r = st.connect(&p.id, Some(pw.clone())).await.expect("connect");
    let id = r.snapshot.report.identity.clone().unwrap_or_default();
    println!("connected: {:?} serial {:?}", id.hostname, id.serial);

    let s = st.setup(&p.id).await.unwrap();
    println!("setup {}/{}:", s.done, s.items.len());
    for i in &s.items {
        println!("  {:<14} {:?} {}", i.check.id, i.check.state, serde_json::to_string(&i.check.params).unwrap());
    }

    let t = Instant::now();
    let board = st.map_copy(MapSide::Board { key: p.id.clone() }, true).await.expect("board map");
    let inv = &board.inventory;
    println!("board map in {:.1}s: root {:?}, {} tiles, {:.1} GB, zooms {:?}, meta faults {:?}, config faults {:?}, dem {:?}",
        t.elapsed().as_secs_f64(), board.tiles_root, inv.index.n, inv.index.bytes as f64 / 1e9, inv.index.zooms.keys().collect::<Vec<_>>(),
        inv.meta_faults, board.config_faults, inv.dem.iter().map(|d| (&d.name, d.ok, d.bbox)).collect::<Vec<_>>());
    if let Some(f) = folder {
        let t = Instant::now();
        let pc = st.map_copy(MapSide::Local { path: f }, true).await.expect("folder");
        println!("folder scanned in {:.1}s: {} tiles", t.elapsed().as_secs_f64(), pc.inventory.index.n);
        for c in st.map_compare(MapSide::Local { path: pc.tiles_root.clone().unwrap() }, Some(MapSide::Board { key: p.id.clone() }), Region::All).await.unwrap() {
            println!("  folder -> board z{}: folder {} board {} both {} missing {} ({:.2} GB) extra {}", c.z, c.source, c.target, c.both, c.missing, c.missing_bytes as f64 / 1e9, c.extra);
        }
    }

    if camera {
        let t = Instant::now();
        let ready = st.camera_start(&p.id, CameraOptions { gain: Some("1 16".into()), exposure_us: Some("180 8000".into()), fake: false }, Some(pw.clone()), false, wheels).await;
        println!("camera start in {:.1}s: {:?}", t.elapsed().as_secs_f64(), ready);
        if matches!(&ready, Ok(r) if r.ready) {
            tokio::time::sleep(Duration::from_secs(3)).await;
            let s = st.camera_http(&p.id, "GET", "/state", None).await.unwrap();
            let v: serde_json::Value = serde_json::from_slice(&s.body).unwrap();
            println!("state: fps {} size {} opencv {} focus {} brightness {} tips {}", v["fps"], v["size"], v["opencv"], v["focus"]["overall"], v["brightness"], v["tips"]);
            let img = st.camera_http(&p.id, "GET", "/preview.jpg?w=960", None).await.unwrap();
            let out = dir.join("preview.jpg");
            std::fs::write(&out, &img.body).unwrap();
            println!("preview {} {} bytes -> {}", img.content_type, img.body.len(), out.display());
            st.camera_http(&p.id, "POST", "/mode", Some(br#"{"mode":"calib"}"#.to_vec())).await.unwrap();
            tokio::time::sleep(Duration::from_secs(2)).await;
            let v: serde_json::Value = serde_json::from_slice(&st.camera_http(&p.id, "GET", "/state", None).await.unwrap().body).unwrap();
            println!("calib mode: detect {} timing {}", v["detect"]["found"], v["timing"]);
        }
        st.camera_stop(&p.id).await.unwrap();
        // the service comes back by itself
        for _ in 0..20 {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let snap = st.refresh(&p.id, false).await.unwrap();
            let active = snap.report.unit("basir-hil.service").map(|u| u.is_active()).unwrap_or(false);
            if active {
                println!("basir-hil active again");
                break;
            }
        }
    }
    st.disconnect(&p.id).await;
}
