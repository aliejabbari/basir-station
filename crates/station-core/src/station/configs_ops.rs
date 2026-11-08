//! The Software page's two configs: what the board says about a serial-HIL config's recording, map and DEM
//! before it is written, and the clean-up after a software install (`configs`).

use super::{Link, Station};
use crate::configs::{self, HilCheck, HilSource, Outcome};
use crate::error::{Error, Result};
use crate::model::PathStat;
use crate::probe::Request;

impl Station {
    /// Are a data source's paths on the board, and do its map and DEM lie under the recording's track?
    pub async fn serial_hil_check(&self, key: &str, source: HilSource) -> Result<HilCheck> {
        let b = self.board(key).await?;
        let full = b.data.lock().await.merged.clone().ok_or_else(|| Error::NotConnected(key.into()))?;
        let (stats, cov) = configs::make_hil_lookups(&full, &source.request());
        if matches!(&*b.link.lock().await, Link::Demo(_)) {
            // a demo board answers from what its probe already holds
            let stats = stats
                .iter()
                .map(|p| {
                    let k = configs::path_known(&full, p);
                    PathStat { path: p.clone(), exists: k.map(|x| x.0).unwrap_or(false), kind: k.and_then(|x| x.1).map(String::from), ..Default::default() }
                })
                .collect();
            let coverage = cov.and_then(|(t, _, _)| full.coverage.iter().flatten().find(|c| c.path == t).cloned());
            return Ok(HilCheck { stats, coverage });
        }
        let mut req = Request::extras();
        req.stats = stats;
        if let Some((target, tiles, dem)) = cov {
            req.coverage = vec![target];
            req.tiles_root = tiles;
            req.dem_path = dem;
        }
        req.budget_s = 60.0;
        let r = self.extras(key, req).await?;
        Ok(HilCheck { stats: r.stats.unwrap_or_default(), coverage: r.coverage.and_then(|c| c.into_iter().next()) })
    }

    /// After a software install on board `key`: the build's config folder down to its two (`configs::after_install`).
    pub async fn configs_after_install(&self, key: &str, build: &str) -> Result<Outcome> {
        let b = self.board(key).await?;
        let session = match &*b.link.lock().await {
            Link::Ssh { session, .. } => session.clone(),
            Link::Demo(_) => return Err(Error::Other("a demo board cannot be changed".into())),
        };
        let who = format!("station@{}", std::env::var("HOSTNAME").or_else(|_| std::env::var("COMPUTERNAME")).unwrap_or_else(|_| "pc".into()));
        configs::after_install(&session, None, build, &who).await
    }
}
