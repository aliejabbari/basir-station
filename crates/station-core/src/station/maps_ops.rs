//! The map page's operations: what a board carries, what a folder on this computer or another board
//! carries, the route of a recording, and copying the difference.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use super::{Link, Station};
use crate::error::{Error, Result};
use crate::maps::{self, CfgZoom, Inventory, MapFault, Region, Verification, ZoomCompare};
use crate::maptransfer::{self, Mode, Side, Spec, MAPS_SCRIPT};
use crate::model::Coverage;
use crate::ssh::shell_quote;

/// One copy of the map: a connected board or a folder on this computer (a disk counts).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MapSide {
    Board { key: String },
    Local { path: String },
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct MapCopy {
    /// Identifies the side (also the key of its imagery in `tiles://`).
    pub id: String,
    pub side: Option<MapSide>,
    pub tiles_root: Option<String>,
    pub dem_dir: Option<String>,
    /// The DEM file the service config names (boards only).
    pub dem_path: Option<String>,
    /// The zoom range the service config loads (boards only).
    pub min_zoom: Option<u32>,
    pub max_zoom: Option<u32>,
    pub default_zoom: Option<u32>,
    pub inventory: Inventory,
    pub config_faults: Vec<MapFault>,
    pub scan_ms: u64,
    pub error: Option<String>,
}

pub(super) type MapCache = HashMap<MapSide, MapCopy>;

fn local_id(path: &str) -> String {
    format!("local-{:x}", md5::compute(path.as_bytes()))[..14].to_string()
}

/// A demo board's map: the real Isfahan z18 index of a PC folder (src/demo/maps.json), minus a strip
/// in the south-east, as if a download had stopped.
fn demo_inventory() -> Inventory {
    #[derive(Deserialize)]
    struct Pc {
        zoom: maps::ZoomIndex,
        meta: serde_json::Value,
    }
    #[derive(Deserialize)]
    struct Demo {
        pc: Pc,
    }
    let Ok(d) = serde_json::from_str::<Demo>(include_str!("../../../../src/demo/maps.json")) else { return Inventory::default() };
    let mut zi = d.pc.zoom;
    let cut = zi.x0 + (f64::from(zi.x1 - zi.x0) * 0.62) as u32;
    let hole = [[zi.y0 + (f64::from(zi.y1 - zi.y0) * 0.55) as u32, zi.y1]];
    let mean = if zi.n > 0 { zi.bytes / zi.n } else { 0 };
    for (x, rs) in zi.cols.iter_mut() {
        if *x > cut {
            *rs = maps::rl_sub(rs, &hole);
        }
    }
    zi.cols.retain(|_, r| !r.is_empty());
    zi.n = zi.cols.values().map(|r| maps::rl_len(r)).sum();
    zi.bytes = zi.n * mean;
    let index = maps::TileIndex {
        root: "/home/vns/Desktop/moj/data/map/Sattlite/merged_all".into(),
        ok: true,
        n: zi.n,
        bytes: zi.bytes,
        zooms: [(18, zi)].into(),
        meta: Some(d.pc.meta),
        format: maps::FORMAT,
        free: Some(maps::DiskSpace { total: 470_000_000_000, free: 38_000_000_000 }),
        ..Default::default()
    };
    Inventory { format: maps::FORMAT, meta_faults: maps::meta_faults(&index), derived_meta: maps::derive_meta(&index), index, dem: Vec::new() }
}

impl MapCopy {
    /// The zoom keys of the board's active config (None for a folder: no config reads it).
    pub fn cfg_zoom(&self) -> Option<CfgZoom> {
        matches!(self.side, Some(MapSide::Board { .. })).then_some(CfgZoom { min_zoom: self.min_zoom, max_zoom: self.max_zoom, default_zoom: self.default_zoom })
    }
}

impl Station {
    /// Scan one side of a comparison (cached until `fresh`).
    pub async fn map_copy(&self, side: MapSide, fresh: bool) -> Result<MapCopy> {
        if !fresh {
            if let Some(c) = self.map_cache.lock().await.get(&side) {
                return Ok(c.clone());
            }
        }
        let started = Instant::now();
        let mut c = match &side {
            MapSide::Board { key } => self.scan_board_map(key).await?,
            MapSide::Local { path } => {
                let root = maps::find_tile_root(std::path::Path::new(path));
                let dem = maps::sibling_dem_dir(&root);
                let root2 = root.clone();
                let inv = tokio::task::spawn_blocking(move || {
                    let index = maps::scan_local(&root2, &|_, _| {});
                    let mut inv = Inventory { format: maps::FORMAT, meta_faults: maps::meta_faults(&index), derived_meta: maps::derive_meta(&index), index, dem: Vec::new() };
                    if let Some(d) = maps::sibling_dem_dir(&root2) {
                        inv.dem = maps::scan_dem_local(&d);
                    }
                    inv
                })
                .await
                .map_err(|e| Error::Other(e.to_string()))?;
                let id = local_id(&root.display().to_string());
                self.local_tiles.lock().await.insert(id.clone(), root.clone());
                MapCopy {
                    id,
                    tiles_root: Some(root.display().to_string()),
                    dem_dir: dem.map(|d| d.display().to_string()),
                    error: (!inv.index.ok).then(|| inv.index.error.clone()),
                    inventory: inv,
                    ..Default::default()
                }
            }
        };
        c.side = Some(side.clone());
        c.scan_ms = started.elapsed().as_millis() as u64;
        self.map_cache.lock().await.insert(side, c.clone());
        Ok(c)
    }

    async fn scan_board_map(&self, key: &str) -> Result<MapCopy> {
        let b = self.board(key).await?;
        let full = b.data.lock().await.merged.clone().ok_or_else(|| Error::NotConnected(key.into()))?;
        let pre = super::preflight_base(&full);
        let active = crate::derive::active_build(&full);
        let kv = crate::warnings::active_config(&full, active.as_ref()).and_then(|c| c.kv.clone()).unwrap_or_default();
        let zoom = |k: &str| kv.get(k).and_then(|v| v.trim().parse::<u32>().ok());
        let (min_zoom, max_zoom, default_zoom) = (zoom("map.min_zoom"), zoom("map.max_zoom"), zoom("map.default_zoom"));
        let mut c = MapCopy { id: key.to_string(), tiles_root: pre.tiles_root.clone(), dem_path: pre.dem_path.clone(), min_zoom, max_zoom, default_zoom, ..Default::default() };
        c.dem_dir = pre.dem_path.as_deref().and_then(|p| p.rsplit_once('/')).map(|(d, _)| d.to_string());
        let Some(root) = pre.tiles_root.clone() else {
            c.error = Some("no_tiles_root".into());
            return Ok(c);
        };
        let session = match &*b.link.lock().await {
            Link::Ssh { session, .. } => session.clone(),
            Link::Demo(_) => {
                c.inventory = demo_inventory();
                c.config_faults = maps::config_faults(&c.inventory.index, min_zoom, max_zoom);
                return Ok(c);
            }
        };
        let mut args = vec![shell_quote(&root)];
        if let Some(d) = &c.dem_dir {
            args.push(shell_quote(d));
        }
        let out = session.exec(&format!("python3 - --inventory {}", args.join(" ")), Some(MAPS_SCRIPT.as_bytes()), Duration::from_secs(300)).await?;
        let inv: Inventory = serde_json::from_slice(&out.stdout).map_err(|e| Error::Other(format!("map inventory: {e}: {}", out.stderr_text().trim())))?;
        if inv.format != maps::FORMAT {
            return Err(Error::Other(format!("map index format {} (this station reads {})", inv.format, maps::FORMAT)));
        }
        c.config_faults = maps::config_faults(&inv.index, min_zoom, max_zoom);
        c.error = (!inv.index.ok).then(|| inv.index.error.clone());
        c.inventory = inv;
        Ok(c)
    }

    /// Per zoom: how much of `source` the `target` carries, inside `region` (both already scanned).
    pub async fn map_compare(&self, source: MapSide, target: Option<MapSide>, region: Region) -> Result<Vec<ZoomCompare>> {
        let s = self.map_copy(source, false).await?;
        let t = match target {
            Some(t) => Some(self.map_copy(t, false).await?),
            None => None,
        };
        Ok(maps::compare(&s.inventory.index, t.as_ref().map(|t| &t.inventory.index), &region))
    }

    /// The route of a recording on a board, with how much of the board's map and DEM lies under it.
    pub async fn map_route(&self, key: &str, recording: &str) -> Result<Coverage> {
        let pre = self.hil_preflight(key, recording).await?;
        pre.coverage.ok_or_else(|| Error::Other("no_route".into()))
    }

    async fn side_of(&self, side: &MapSide, copy: &MapCopy) -> Result<Side> {
        let root = copy.tiles_root.clone().ok_or_else(|| Error::Other("no_tiles_root".into()))?;
        Ok(match side {
            MapSide::Local { .. } => Side::Local(PathBuf::from(root)),
            MapSide::Board { key } => {
                let b = self.board(key).await?;
                let session = match &*b.link.lock().await {
                    Link::Ssh { session, .. } => session.clone(),
                    Link::Demo(_) => return Err(Error::Other("demo".into())),
                };
                Side::Board { session, root }
            }
        })
    }

    /// Copy what `to` is missing of `from` (inside `region`, at `zooms`; all zooms when empty), plus
    /// the DEM files it lacks. Progress arrives as `map_copy` events; the id cancels it.
    pub async fn start_map_copy(self: &Arc<Self>, from: MapSide, to: MapSide, region: Region, zooms: Vec<u32>, dem: bool) -> Result<String> {
        if from == to {
            return Err(Error::Other("same_side".into()));
        }
        let src = self.map_copy(from.clone(), false).await?;
        let dst = self.map_copy(to.clone(), true).await?;
        let files = maps::missing_paths(&src.inventory.index, Some(&dst.inventory.index), &zooms, &region);
        let est: u64 = maps::compare(&src.inventory.index, Some(&dst.inventory.index), &region)
            .iter()
            .filter(|c| zooms.is_empty() || zooms.contains(&c.z))
            .map(|c| c.missing_bytes)
            .sum();
        let have: std::collections::HashSet<(String, Option<u64>)> = dst.inventory.dem.iter().map(|d| (d.name.clone(), d.size)).collect();
        let dem_files: Vec<String> = if dem {
            src.inventory.dem.iter().filter(|d| d.ok && !have.contains(&(d.name.clone(), d.size))).map(|d| d.name.clone()).collect()
        } else {
            Vec::new()
        };
        let dem_bytes: u64 = src.inventory.dem.iter().filter(|d| dem_files.contains(&d.name)).filter_map(|d| d.size).sum();
        if files.is_empty() && dem_files.is_empty() {
            return Err(Error::Other("nothing_missing".into()));
        }
        if let Some(free) = dst.inventory.index.free.map(|f| f.free).filter(|f| *f > 0) {
            let need = est + dem_bytes + (files.len() as u64) * 4096;
            if need > free {
                return Err(Error::Other(format!("no_space:{need}:{free}")));
            }
        }
        let src_side = self.side_of(&from, &src).await?;
        let dst_side = self.side_of(&to, &dst).await?;
        let dem_pair = if dem_files.is_empty() {
            None
        } else {
            let sd = src.dem_dir.clone().ok_or_else(|| Error::Other("no_dem_dir".into()))?;
            let dd = dst.dem_dir.clone().or_else(|| dst.tiles_root.as_deref().and_then(|r| std::path::Path::new(r).parent()?.parent().map(|p| p.join("DEM").display().to_string())));
            let dd = dd.ok_or_else(|| Error::Other("no_dem_dir".into()))?;
            let re_root = |s: &Side, r: String| match s {
                Side::Local(_) => Side::Local(PathBuf::from(r)),
                Side::Board { session, .. } => Side::Board { session: session.clone(), root: r },
            };
            Some((re_root(&src_side, sd), re_root(&dst_side, dd)))
        };
        let id = crate::fleet::new_id();
        let (tx, rx) = watch::channel(false);
        self.map_copies.lock().await.insert(id.clone(), tx);
        let me = self.clone();
        let task_id = id.clone();
        tracing::info!(id = %id, from = ?from, to = ?to, tiles = files.len(), dem = dem_files.len(), bytes = est, "map copy started");
        let source_index = src.inventory.index.clone();
        tokio::spawn(async move {
            let events = me.events.clone();
            // the page hears "finished" only once the target has been checked
            let report = move |p: &maptransfer::Progress| {
                if p.state == "running" {
                    events.map_copy(p);
                } else {
                    let mut q = p.clone();
                    q.state = "running".into();
                    events.map_copy(&q);
                }
            };
            let mut last = None;
            if let Some((s, d)) = dem_pair {
                let spec = Spec { id: task_id.clone(), src: s, dst: d, files: dem_files, est_bytes: dem_bytes, fix_meta: false, mode: Mode::Files, overwrite: true };
                let p = maptransfer::run(spec, rx.clone(), &report).await;
                if p.state != "done" || files.is_empty() {
                    last = Some(p);
                }
            }
            if last.is_none() && !files.is_empty() {
                let spec = Spec { id: task_id.clone(), src: src_side, dst: dst_side, files, est_bytes: est, fix_meta: true, mode: Mode::Tiles, overwrite: false };
                let mut p = maptransfer::run(spec, rx, &report).await;
                p.phase = "verify".into();
                report(&p);
                let bad: std::collections::BTreeSet<String> = p.refused_source.iter().cloned().collect();
                match me.map_copy(to.clone(), true).await {
                    Ok(t) => p.verify = Some(maps::verify_target(&source_index, &t.inventory.index, &region, &zooms, t.cfg_zoom().as_ref(), &bad)),
                    Err(e) => p.error = Some(p.error.take().map(|x| format!("{x}; ")).unwrap_or_default() + &format!("verify: {e}")),
                }
                last = Some(p);
            }
            if last.as_ref().map(|p| p.verify.is_none()).unwrap_or(true) {
                me.map_cache.lock().await.remove(&to);
            }
            if let Some(p) = &last {
                tracing::info!(id = %task_id, state = %p.state, sent = p.sent, verified = p.verified, rejected_source = p.rejected_source, rejected_target = p.rejected_target,
                    mismatched = p.mismatched, lost = p.lost, ok = ?p.verify.as_ref().map(|v| v.ok), error = ?p.error, "map copy finished");
                me.events.map_copy(p);
            }
            me.map_copies.lock().await.remove(&task_id);
        });
        Ok(id)
    }

    /// Check a side the way BASIR will read it (metadata.json, the board's config) and against the
    /// tiles `source` holds in `region` at `zooms`. The side is scanned afresh (on a board only the
    /// columns that changed are listed again).
    pub async fn map_verify(&self, source: MapSide, target: MapSide, region: Region, zooms: Vec<u32>) -> Result<Verification> {
        let s = self.map_copy(source, false).await?;
        let t = self.map_copy(target, true).await?;
        Ok(maps::verify_target(&s.inventory.index, &t.inventory.index, &region, &zooms, t.cfg_zoom().as_ref(), &Default::default()))
    }

    /// A route file on this computer (a mission plan, KML, GPX, CSV).
    pub async fn read_route_file(&self, path: String) -> Result<crate::waypoints::Waypoints> {
        tokio::task::spawn_blocking(move || crate::waypoints::read_file(std::path::Path::new(&path)))
            .await
            .map_err(|e| Error::Other(e.to_string()))?
            .map_err(Error::Other)
    }

    pub async fn cancel_map_copy(&self, id: &str) {
        if let Some(tx) = self.map_copies.lock().await.get(id) {
            let _ = tx.send(true);
        }
    }

    /// Rewrite a side's metadata.json from the tiles it holds (the old one stays as .bak).
    pub async fn fix_map_meta(&self, side: MapSide) -> Result<String> {
        let c = self.map_copy(side.clone(), false).await?;
        let s = self.side_of(&side, &c).await?;
        let r = maptransfer::fix_meta(&s).await;
        self.map_cache.lock().await.remove(&side);
        r
    }

    /// A tile from a folder on this computer, for the map page's imagery.
    pub(super) async fn local_tile(&self, id: &str, z: u32, x: u32, y: u32) -> Option<Vec<u8>> {
        let root = self.local_tiles.lock().await.get(id).cloned()?;
        for ext in ["png", "jpg", "jpeg", "webp"] {
            if let Ok(b) = tokio::fs::read(root.join(format!("{z}/{x}/{y}.{ext}"))).await {
                return Some(b);
            }
        }
        None
    }
}
