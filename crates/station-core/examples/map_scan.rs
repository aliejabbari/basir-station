//! Scan a tile tree on this computer and compare with the board script's index:
//!   cargo run --release --example map_scan -- <tile root> [inventory.json from basir_maps.py]
use std::time::Instant;

use station_core::maps;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let t = Instant::now();
    let idx = maps::scan_local(std::path::Path::new(&a[1]), &|_, _| {});
    println!("rust: {} tiles, {:.2} GB in {:.1} s", idx.n, idx.bytes as f64 / 1e9, t.elapsed().as_secs_f64());
    if let Some(p) = a.get(2) {
        let inv: maps::Inventory = serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap();
        println!("python: {} tiles; zooms identical: {}", inv.index.n, inv.index.zooms == idx.zooms);
    }
}
