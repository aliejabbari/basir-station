//! BASIR Station desktop app: a native window (Tauri 2) over `station_core::station`, in one of two editions chosen
//! when it is compiled:
//!
//! - **BASIR Station** (the default): every page and command (`full`).
//! - **BASIR Station HIL**, the field edition (Cargo feature `field`): one function, switching the dataset a
//!   board's serial-HIL config replays (`field`). Its product name, bundle identifier and data folder are its
//!   own, its window has no devtools, and none of the full edition's commands, plugins or protocols are compiled
//!   in. Built with `npx tauri build --config src-tauri/tauri.field.conf.json`.
//!
//! Both start the same way (`common`).

mod common;

#[cfg(not(feature = "field"))]
mod full;

#[cfg(feature = "field")]
mod field;

#[cfg(feature = "field")]
mod poori_serial;

pub fn run() {
    common::prepare_process_env();
    #[cfg(not(feature = "field"))]
    full::run();
    #[cfg(feature = "field")]
    field::run();
}
