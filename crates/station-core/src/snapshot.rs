//! Everything the dashboard shows about one board at one moment, computed from the probe.

use serde::Serialize;

use crate::derive::{self, ActiveBuild, HealthView};
use crate::features::{self, Comparison};
use crate::model::ProbeReport;
use crate::readiness::{self, Readiness};
use crate::warnings::{self, Ctx, Severity, Warning};

#[derive(Debug, Clone, Serialize)]
pub struct Snapshot {
    pub at_unix: f64,
    pub report: ProbeReport,
    pub health: HealthView,
    pub active: Option<ActiveBuild>,
    pub warnings: Vec<Warning>,
    pub worst: Option<Severity>,
    /// The answer to "is this board ready for a test?", with the checks behind it.
    pub readiness: Readiness,
    pub clock_skew_s: Option<f64>,
    /// `hil` (BASIR), `logger` (camera logger only) or `none`.
    pub mode: &'static str,
    /// The builds on the board compared with each other (needs a deep probe).
    pub comparison: Option<Comparison>,
    /// The board's two configs (flight, serial HIL), how far apart they are, and what else the config folders hold.
    pub configs: crate::configs::ConfigsView,
}

pub fn build(report: ProbeReport, prev: Option<&ProbeReport>, station_mid_unix: f64) -> Snapshot {
    let prev_health = prev
        .filter(|p| !crate::probe::rebooted(p, &report))
        .and_then(|p| p.health.as_ref());
    let health = report.health.as_ref().map(|h| derive::health_view(h, prev_health)).unwrap_or_default();
    let active = derive::active_build(&report);
    let warnings = warnings::evaluate(&report, &Ctx { station_unix: station_mid_unix, prev });
    let worst = warnings::worst(&warnings);
    let readiness = readiness::evaluate(&report, active.as_ref(), &warnings, station_mid_unix, prev);
    let clock_skew_s = derive::clock_skew_s(&report, station_mid_unix);
    let real: Vec<&crate::model::Build> =
        report.builds().iter().filter(|b| b.alias_of.is_none() && !b.truncated).collect();
    let comparison = (!real.is_empty() && real.iter().any(|b| b.main_binary().map(|x| x.scanned()).unwrap_or(false)))
        .then(|| features::compare(&real));
    let mode = derive::board_mode(&report);
    let configs = crate::configs::view(&report);
    Snapshot { at_unix: station_mid_unix, report, health, active, warnings, worst, readiness, clock_skew_s, mode, comparison, configs }
}
