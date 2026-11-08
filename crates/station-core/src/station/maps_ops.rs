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
use crate::areas::{self, AreaShape, Imported, SavedArea};
use crate::maps::{self, CfgZoom, DemSource, Inventory, MapFault, Region, Runs, Verification, ZoomCompare};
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
    /// `[classical] enabled` and `mosaic_source` of the active config (boards only).
    pub classical_enabled: Option<bool>,
    pub mosaic_source: Option<String>,
    /// The active config's path (boards only), for changing its zoom keys.
    pub config_path: Option<String>,
    /// The folder the operator picked, when the tiles were found inside it.
    pub picked: Option<String>,
    /// Sizes came from the last scan of this folder for every column (nothing changed).
    pub cached: bool,
    pub inventory: Inventory,
    pub config_faults: Vec<MapFault>,
    pub scan_ms: u64,
    pub error: Option<String>,
}

/// A folder on this computer being scanned: columns done of the total.
#[derive(Debug, Clone, Serialize)]
pub struct MapScan {
    pub path: String,
    pub done: u64,
    pub total: u64,
}

/// The tiles of a region at one zoom that no copy holds.
#[derive(Debug, Clone, Serialize, Default)]
pub struct Holes {
    pub z: u32,
    pub n: u64,
    pub cols: std::collections::BTreeMap<u32, Runs>,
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
        matches!(self.side, Some(MapSide::Board { .. })).then(|| CfgZoom {
            min_zoom: self.min_zoom,
            max_zoom: self.max_zoom,
            default_zoom: self.default_zoom,
            classical_tiles: Some(self.classical_enabled == Some(true) && self.mosaic_source.as_deref() == Some("tiles")),
        })
    }
}

impl Station {
    /// Scan one side of a comparison (cached until `fresh`).
    pub async fn map_copy(&self, side: MapSide, fresh: bool) -> Result<MapCopy> {
        self.map_copy_opts(side, fresh, false).await
    }

    /// `map_copy`; `deep` also stats every tile of a folder on this computer again (otherwise the
    /// sizes of the columns whose folder and tile names did not change come from the last scan).
    pub async fn map_copy_opts(&self, side: MapSide, fresh: bool, deep: bool) -> Result<MapCopy> {
        if !fresh {
            if let Some(c) = self.map_cache.lock().await.get(&side) {
                return Ok(c.clone());
            }
        }
        let started = Instant::now();
        let mut c = match &side {
            MapSide::Board { key } => self.scan_board_map(key).await?,
            MapSide::Local { path } => {
                let picked = std::path::Path::new(path).to_path_buf();
                let root = tokio::task::spawn_blocking(move || maps::find_tile_root(&picked)).await.map_err(|e| Error::Other(e.to_string()))?;
                let dem = maps::sibling_dem_dir(&root);
                let root2 = root.clone();
                let cache_file = self.data_dir.join("map_index").join(format!("{}.json", local_id(&root.display().to_string())));
                let events = self.events.clone();
                let shown = path.clone();
                let (inv, cached) = tokio::task::spawn_blocking(move || {
                    let old: maps::ColCache = if deep { Default::default() } else { std::fs::read(&cache_file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default() };
                    let last = std::sync::Mutex::new(Instant::now() - Duration::from_secs(1));
                    let report = |done: u64, total: u64| {
                        let mut l = last.lock().unwrap_or_else(|e| e.into_inner());
                        if done == total || l.elapsed() > Duration::from_millis(150) {
                            *l = Instant::now();
                            events.map_scan(&MapScan { path: shown.clone(), done, total });
                        }
                    };
                    let (index, new) = maps::scan_local_cached(&root2, &old, &report);
                    let cached = index.ok && !old.cols.is_empty() && new == old;
                    if index.ok && new != old {
                        if let Some(d) = cache_file.parent() {
                            let _ = std::fs::create_dir_all(d);
                        }
                        let tmp = cache_file.with_extension("json.tmp");
                        if serde_json::to_vec(&new).ok().and_then(|b| std::fs::write(&tmp, b).ok()).is_some() {
                            let _ = std::fs::rename(&tmp, &cache_file);
                        }
                    }
                    let mut inv = Inventory { format: maps::FORMAT, meta_faults: maps::meta_faults(&index), derived_meta: maps::derive_meta(&index), index, dem: Vec::new() };
                    if let Some(d) = maps::sibling_dem_dir(&root2) {
                        inv.dem = maps::scan_dem_local(&d);
                    }
                    (inv, cached)
                })
                .await
                .map_err(|e| Error::Other(e.to_string()))?;
                let id = local_id(&root.display().to_string());
                self.local_tiles.lock().await.insert(id.clone(), root.clone());
                let root_s = root.display().to_string();
                MapCopy {
                    id,
                    picked: (root_s != *path).then(|| path.clone()),
                    tiles_root: Some(root_s),
                    dem_dir: dem.map(|d| d.display().to_string()),
                    error: (!inv.index.ok).then(|| inv.index.error.clone()).or_else(|| (inv.index.n == 0).then(|| "no_tiles".to_string())),
                    cached,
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
        let classical_enabled = Some(kv.get("classical.enabled").map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes" | "on")).unwrap_or(false));
        let mosaic_source = Some(kv.get("classical.mosaic_source").map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).unwrap_or_else(|| "file".into()));
        let config_path = active.as_ref().and_then(|a| a.config_real.clone());
        let mut c = MapCopy {
            id: key.to_string(),
            tiles_root: pre.tiles_root.clone(),
            dem_path: pre.dem_path.clone(),
            min_zoom,
            max_zoom,
            default_zoom,
            classical_enabled,
            mosaic_source,
            config_path,
            ..Default::default()
        };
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
    /// `meta_only`: metadata.json names exactly the copied levels afterwards (BASIR then ignores
    /// the others on the board).
    pub async fn start_map_copy(self: &Arc<Self>, from: MapSide, to: MapSide, region: Region, zooms: Vec<u32>, dem: bool, meta_only: bool) -> Result<String> {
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
        let meta_zooms: Option<Vec<u32>> = (meta_only && !zooms.is_empty()).then(|| zooms.clone());
        if files.is_empty() && dem_files.is_empty() && meta_zooms.is_none() {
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
                let spec = Spec { id: task_id.clone(), src: s, dst: d, files: dem_files, est_bytes: dem_bytes, fix_meta: false, meta_zooms: None, mode: Mode::Files, overwrite: true };
                let p = maptransfer::run(spec, rx.clone(), &report).await;
                if p.state != "done" || files.is_empty() {
                    last = Some(p);
                }
            }
            if last.is_none() && (!files.is_empty() || meta_zooms.is_some()) {
                let spec = Spec { id: task_id.clone(), src: src_side, dst: dst_side, files, est_bytes: est, fix_meta: true, meta_zooms: meta_zooms.clone(), mode: Mode::Tiles, overwrite: false };
                let mut p = maptransfer::run(spec, rx, &report).await;
                p.phase = "verify".into();
                report(&p);
                let bad: std::collections::BTreeSet<String> = p.refused_source.iter().cloned().collect();
                match me.map_copy(to.clone(), true).await {
                    Ok(t) => p.verify = Some(maps::verify_target_with(&source_index, &t.inventory.index, &region, &zooms, t.cfg_zoom().as_ref(), &bad, meta_zooms.as_deref())),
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
    pub async fn map_verify(&self, source: MapSide, target: MapSide, region: Region, zooms: Vec<u32>, meta_only: bool) -> Result<Verification> {
        let s = self.map_copy(source, false).await?;
        let t = self.map_copy(target, true).await?;
        let only = (meta_only && !zooms.is_empty()).then_some(zooms.as_slice());
        Ok(maps::verify_target_with(&s.inventory.index, &t.inventory.index, &region, &zooms, t.cfg_zoom().as_ref(), &Default::default(), only))
    }

    /// What copying `zooms` of `source` to `target` (in `region`) will mean for BASIR on the target,
    /// before it runs (`maps::zoom_plan_faults`).
    pub async fn map_zoom_plan(&self, source: MapSide, target: MapSide, region: Region, zooms: Vec<u32>, meta_only: bool) -> Result<Vec<MapFault>> {
        let s = self.map_copy(source, false).await?;
        let t = self.map_copy(target, false).await?;
        let levels: Vec<u32> = t.inventory.index.zooms.iter().filter(|(_, z)| z.n > 0).map(|(z, _)| *z).collect();
        // after the copy the target holds zoom-18 tiles in the region: its own, or the source's
        let has18 = |i: &maps::TileIndex| maps::compare(i, None, &region).iter().any(|c| c.z == 18 && c.source > 0);
        let z18 = has18(&t.inventory.index) || (zooms.contains(&18) && has18(&s.inventory.index));
        Ok(maps::zoom_plan_faults(&zooms, &levels, t.cfg_zoom().as_ref(), meta_only, z18))
    }

    /// The tiles of `region` at zoom z that neither side holds.
    pub async fn map_holes(&self, source: Option<MapSide>, target: MapSide, region: Region, z: u32) -> Result<Holes> {
        let t = self.map_copy(target, false).await?;
        let s = match source {
            Some(s) => Some(self.map_copy(s, false).await?),
            None => None,
        };
        let mut copies = vec![&t.inventory.index];
        if let Some(s) = &s {
            copies.push(&s.inventory.index);
        }
        let cols = maps::holes(&region, z, &copies).unwrap_or_default();
        Ok(Holes { z, n: cols.values().map(|r| maps::rl_len(r)).sum(), cols })
    }

    /// Write the holes of a comparison to a file: `kml` (rectangles), `csv` (tile ranges) or `txt`
    /// (every tile, `z/x/y`). Returns how many tiles it names.
    pub async fn export_holes(&self, path: String, source: Option<MapSide>, target: MapSide, region: Region, z: u32, format: String) -> Result<u64> {
        let h = self.map_holes(source, target, region, z).await?;
        let name = std::path::Path::new(&path).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let text = match format.as_str() {
            "kml" => areas::holes_kml(&name, h.z, &h.cols),
            "csv" => areas::holes_csv(h.z, &h.cols),
            "txt" => areas::holes_list(h.z, &h.cols).ok_or_else(|| Error::Other(format!("too_many:{}", h.n)))?,
            f => return Err(Error::Other(format!("export_format:{f}"))),
        };
        let p = PathBuf::from(path);
        tokio::task::spawn_blocking(move || areas::write_export(&p, &text)).await.map_err(|e| Error::Other(e.to_string()))??;
        Ok(h.n)
    }

    // ─────────────────────────── areas ───────────────────────────

    pub async fn areas_list(&self) -> Vec<SavedArea> {
        self.areas.lock().await.list()
    }

    pub async fn area_save(&self, a: SavedArea) -> Result<SavedArea> {
        self.areas.lock().await.upsert(a, crate::probe::now_unix())
    }

    pub async fn area_delete(&self, id: &str) -> Result<()> {
        self.areas.lock().await.remove(id).map(|_| ())
    }

    /// An area file on this computer (KML, GeoJSON, QGC .plan, or any route file).
    pub async fn area_import(&self, path: String, corridor_km: f64) -> Result<Imported> {
        tokio::task::spawn_blocking(move || areas::import_file(std::path::Path::new(&path), corridor_km))
            .await
            .map_err(|e| Error::Other(e.to_string()))?
            .map_err(Error::Other)
    }

    /// A selection to a file: `geojson` or `kml`.
    pub async fn area_export(&self, path: String, name: String, shapes: Vec<AreaShape>, format: String) -> Result<()> {
        let text = match format.as_str() {
            "geojson" => areas::to_geojson(&shapes),
            "kml" => areas::to_kml(&name, &shapes),
            f => return Err(Error::Other(format!("export_format:{f}"))),
        };
        let p = PathBuf::from(path);
        tokio::task::spawn_blocking(move || areas::write_export(&p, &text)).await.map_err(|e| Error::Other(e.to_string()))?
    }

    /// A DEM file on this computer: its size and extent from its header.
    pub async fn read_dem_file(&self, path: String) -> Result<DemSource> {
        tokio::task::spawn_blocking(move || maps::read_geotiff(std::path::Path::new(&path))).await.map_err(|e| Error::Other(e.to_string()))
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

    /// Rewrite a side's metadata.json from the tiles it holds (the old one stays as .bak); with
    /// `only`, naming exactly those levels.
    pub async fn fix_map_meta(&self, side: MapSide, only: Option<Vec<u32>>) -> Result<String> {
        let c = self.map_copy(side.clone(), false).await?;
        let s = self.side_of(&side, &c).await?;
        let r = maptransfer::fix_meta_for(&s, only.as_deref()).await;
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
