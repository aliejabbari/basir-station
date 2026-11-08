//! BASIR Station core.
//!
//! Everything the station knows about a board comes from one read-only probe, run over SSH
//! (`probe`). The rest of the crate turns that document into answers: which build and
//! config the service really runs (`derive`), what each build can do (`features`), how a
//! config fits a build (`cfg`), and what is wrong (`warnings`). `fleet` remembers boards by
//! serial number; `discovery` finds them on the LAN. No UI code lives here.

pub mod actions;
pub mod board_tools;
pub mod camera_driver;
pub mod cfg;
pub mod cfg_settings;
pub mod configs;
pub mod demo;
pub mod derive;
pub mod discovery;
pub mod download;
pub mod error;
pub mod features;
pub mod field;
pub mod flash;
pub mod fleet;
pub mod gitsrc;
pub mod ground;
pub mod kit;
pub mod live;
pub mod maps;
pub mod maptransfer;
pub mod model;
pub mod probe;
pub mod provision;
pub mod provisioner;
pub mod readiness;
pub mod recordings;
pub mod restore;
pub mod rootjob;
pub mod setup;
pub mod snapshot;
pub mod software_copy;
pub mod ssh;
pub mod station;
pub mod tilecheck;
pub mod tilepyramid;
pub mod warnings;
pub mod waypoints;
pub mod areas;
pub mod wizard;

pub use error::{Error, ErrorInfo, Result};

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
