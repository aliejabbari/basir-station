//! Demo boards: real probe documents recorded from a fake root built out of the vns
//! software copy, so the whole station can be shown and tested without a board.

use crate::model::ProbeReport;

/// The files a demo board's plans read, rebuilt from its probe (the run scripts are not in it verbatim).
pub fn files_for(r: &ProbeReport, paths: &[String]) -> Vec<crate::actions::FileText> {
    paths
        .iter()
        .map(|p| {
            let cfg = r.configs.iter().flatten().chain(r.builds().iter().flat_map(|b| b.configs.iter())).find(|c| &c.path == p && c.text.is_some());
            let text = match cfg {
                Some(c) => c.text.clone(),
                None => r.builds().iter().filter_map(|b| b.run_script.as_ref()).find(|rs| &rs.path == p).map(|rs| {
                    format!(
                        "#!/bin/bash\nset -euo pipefail\nBASE_DIR=\"{}\"\nCONFIG=\"{}\"\n{}\n",
                        rs.vars.get("BASE_DIR").cloned().unwrap_or_default(),
                        rs.vars.get("CONFIG").cloned().unwrap_or_default(),
                        rs.exec.clone().unwrap_or_default()
                    )
                }),
            };
            crate::actions::FileText { path: p.clone(), exists: text.is_some(), md5: Some("demo".into()), text, ..Default::default() }
        })
        .collect()
}

pub struct DemoBoard {
    pub id: &'static str,
    pub name: &'static str,
    pub host: &'static str,
    full: &'static str,
    quick: &'static str,
}

pub const BOARDS: &[DemoBoard] = &[
    DemoBoard {
        id: "demo-vns",
        name: "vns",
        host: "10.0.0.3",
        full: include_str!("../../../fixtures/probe_vns_full.json"),
        quick: include_str!("../../../fixtures/probe_vns_quick.json"),
    },
    DemoBoard {
        id: "demo-troubled",
        name: "vns-03",
        host: "10.0.0.3",
        full: include_str!("../../../fixtures/probe_troubled_full.json"),
        quick: include_str!("../../../fixtures/probe_troubled_quick.json"),
    },
];

pub fn board(id: &str) -> Option<&'static DemoBoard> {
    BOARDS.iter().find(|b| b.id == id)
}

impl DemoBoard {
    pub fn full(&self) -> ProbeReport {
        ProbeReport::parse(self.full.as_bytes()).unwrap_or_default()
    }

    /// A quick probe that moves a little each call, so the dashboard looks alive.
    pub fn quick(&self, tick: u64) -> ProbeReport {
        let mut r = ProbeReport::parse(self.quick.as_bytes()).unwrap_or_default();
        let wobble = |base: f64, amp: f64, period: f64| base + amp * ((tick as f64) / period * std::f64::consts::TAU).sin();
        if let Some(h) = r.health.as_mut() {
            for (i, c) in h.cpu_jiffies.iter_mut().enumerate() {
                let busy = wobble(0.35, 0.15, 17.0 + i as f64).clamp(0.02, 0.98);
                let step = 300 * (tick + 1);
                c.total += step;
                c.idle += ((1.0 - busy) * step as f64) as u64;
            }
            for z in h.thermal.iter_mut() {
                z.temp_c = ((z.temp_c + wobble(0.0, 1.2, 23.0)) * 10.0).round() / 10.0;
            }
            if let Some(g) = h.gpu.load_pct.as_mut() {
                *g = wobble(*g, 12.0, 11.0).clamp(0.0, 100.0);
            }
        }
        if let Some(i) = r.identity.as_mut() {
            if let Some(u) = i.uptime_s.as_mut() {
                *u += tick as f64 * 3.0;
            }
            if let Some(t) = i.time_unix.as_mut() {
                *t += tick as f64 * 3.0;
            }
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_fixtures_parse() {
        for b in BOARDS {
            let f = b.full();
            assert!(f.identity.is_some() && f.builds.is_some(), "{}", b.id);
            assert!(!f.builds().is_empty());
            let q1 = b.quick(1);
            let q2 = b.quick(2);
            assert!(q2.health.unwrap().cpu_jiffies[0].total > q1.health.unwrap().cpu_jiffies[0].total);
        }
    }
}
