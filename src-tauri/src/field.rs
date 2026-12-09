//! BASIR Station HIL, the field edition (Cargo feature `field`): the one function of `station_core::field`, and
//! nothing else. Only the commands in `field_commands!` are registered with Tauri; the full edition's commands,
//! its plugins (file dialogs, opener, window state), its URI protocols (tiles, camera, basemap) and the OS keyring
//! are not compiled into this edition at all. Its window has no devtools and its capability grants no Tauri
//! permission (`capabilities/field.json`): the page can call these commands and nothing more.
//!
//! The candidate passwords are put into the program when it is built (`build.rs`: `BASIR_FIELD_PASSWORDS` or
//! `field_secrets.local`), masked, never in the repository.

use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::poori_serial::{Role, SerialBench, Stats};

use serde::Serialize;
use station_core::discovery::BoardNet;
use station_core::field::{FieldConfig, FieldView, SwitchRequest};
use station_core::snapshot::Snapshot;
use station_core::station::{BoardEvent, Events, FieldSearch, Secrets, Station, SwitchOutcome};
use station_core::{ErrorInfo, probe};
use tauri::{Manager, Runtime, State};

type Res<T> = Result<T, ErrorInfo>;

/// The candidate passwords, as `build.rs` put them in (masked; see `build.rs`).
mod secrets {
    include!(concat!(env!("OUT_DIR"), "/field_secrets.rs"));

    pub fn candidates() -> Vec<String> {
        BLOB.iter()
            .map(|(mask, data)| {
                // black_box: the optimizer never folds the unmasked text into the program
                let mask = std::hint::black_box(*mask);
                String::from_utf8(data.iter().zip(mask.iter()).map(|(d, m)| d ^ m).collect()).unwrap_or_default()
            })
            .filter(|p| !p.is_empty())
            .collect()
    }
}

/// The field edition's state: the station (one board at most) and where it keeps its data and logs.
pub(crate) struct FieldApp {
    station: Arc<Station>,
    data_dir: PathBuf,
    log_dir: PathBuf,
    serial: Mutex<SerialBench>,
}

/// The field edition shows the board by asking for its state; it listens to no event.
struct Quiet;

impl Events for Quiet {
    fn snapshot(&self, _board_key: &str, _snap: &Snapshot) {}
    fn board_event(&self, ev: &BoardEvent) {
        tracing::info!(board = %ev.board_key, state = ev.state, "field: link {}", ev.state);
    }
    fn scan_progress(&self, _done: usize, _total: usize) {}
    fn live(&self, _board_key: &str, _view: &station_core::live::LiveView) {}
    fn download(&self, _progress: &station_core::download::Progress) {}
}

/// No password is ever stored: the field edition carries its candidates and keeps nothing.
struct NoSecrets;

impl Secrets for NoSecrets {
    fn get(&self, _id: &str) -> Option<String> {
        None
    }
    fn set(&self, _id: &str, _secret: &str) -> Result<(), String> {
        Err("BASIR Station HIL keeps no password".into())
    }
    fn delete(&self, _id: &str) {}
}

// ───────────────────────────── the commands ─────────────────────────────

#[derive(Serialize)]
struct FieldInfo {
    product: &'static str,
    version: &'static str,
    probe_version: &'static str,
    platform: String,
    /// The addresses it tries.
    hosts: Vec<String>,
    data_dir: String,
    log_dir: String,
    /// A test build: it carries the dummy passwords and cannot open a real board.
    test_build: bool,
}

#[tauri::command]
fn field_info(s: State<'_, FieldApp>) -> FieldInfo {
    FieldInfo {
        product: "BASIR Station HIL",
        version: env!("CARGO_PKG_VERSION"),
        probe_version: probe::script_version(),
        platform: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        hosts: station_core::field::HOSTS.iter().map(|h| h.to_string()).collect(),
        data_dir: s.data_dir.display().to_string(),
        log_dir: s.log_dir.display().to_string(),
        test_build: secrets::DUMMY,
    }
}

/// This computer's wired Ethernet links on 10.0.0.0/24 (none: the banner that says how to set 10.0.0.1/24).
#[tauri::command]
async fn field_net(s: State<'_, FieldApp>) -> Res<BoardNet> {
    s.station.field_net().await.map_err(Into::into)
}

/// Look for the board on 10.0.0.2–4; `auto`: connect when exactly one lets the station in.
#[tauri::command]
async fn field_search(s: State<'_, FieldApp>, auto: bool) -> Res<FieldSearch> {
    s.station.field_search(auto).await.map_err(Into::into)
}

#[tauri::command]
async fn field_connect(s: State<'_, FieldApp>, ip: String) -> Res<FieldView> {
    let ip: Ipv4Addr = ip.trim().parse().map_err(|_| ErrorInfo { code: "field.not_a_board_address", message: format!("{ip} is not an address") })?;
    s.station.field_connect(ip).await.map_err(Into::into)
}

#[tauri::command]
async fn field_state(s: State<'_, FieldApp>) -> Res<Option<FieldView>> {
    Ok(s.station.field_state().await)
}

#[tauri::command]
async fn field_refresh(s: State<'_, FieldApp>) -> Res<FieldView> {
    s.station.field_refresh().await.map_err(Into::into)
}

/// The one function: the serial-HIL config onto another dataset of the board, then BASIR restarted on it.
#[tauri::command]
async fn field_switch(s: State<'_, FieldApp>, request: SwitchRequest) -> Res<SwitchOutcome> {
    s.station.field_switch(request).await.map_err(Into::into)
}

#[tauri::command]
async fn field_frame(s: State<'_, FieldApp>, previous: String) -> Res<serde_json::Value> {
    s.station.field_frame(&previous).await.map_err(Into::into)
}

#[tauri::command]
async fn field_disconnect(s: State<'_, FieldApp>) -> Res<()> {
    s.station.field_disconnect().await;
    Ok(())
}

#[tauri::command]
fn field_serial_ports() -> Result<Vec<String>, String> {
    SerialBench::ports()
}

#[tauri::command]
fn field_serial_start(s: State<'_, FieldApp>, port: String, role: Role) -> Result<(), String> {
    s.serial.lock().unwrap().start(port, role)
}

#[tauri::command]
fn field_serial_status(s: State<'_, FieldApp>) -> Stats {
    s.serial.lock().unwrap().snapshot()
}

#[tauri::command]
fn field_serial_stop(s: State<'_, FieldApp>) -> Stats {
    let mut serial = s.serial.lock().unwrap();
    serial.close();
    serial.snapshot()
}

/// Every command of the field edition, in one place: the handler and the list the tests check come from it.
macro_rules! field_commands {
    ($then:ident) => {
        $then!(field_info, field_net, field_search, field_connect, field_state, field_refresh, field_switch, field_frame, field_disconnect, field_serial_ports, field_serial_start, field_serial_status, field_serial_stop)
    };
}

macro_rules! handler_of {
    ($($c:ident),*) => {
        tauri::generate_handler![$($c),*]
    };
}

macro_rules! names_of {
    ($($c:ident),*) => {
        &[$(stringify!($c)),*]
    };
}

/// The commands registered with Tauri in this edition, and only these.
pub(crate) const FIELD_COMMANDS: &[&str] = field_commands!(names_of);

fn with_commands<R: Runtime>(b: tauri::Builder<R>) -> tauri::Builder<R> {
    b.invoke_handler(field_commands!(handler_of))
}

/// The edition's context: `tauri.conf.json` with `tauri.field.conf.json` over it (`build.rs` makes sure of it
/// whichever way it is built).
fn field_context<R: Runtime>() -> tauri::Context<R> {
    tauri::generate_context!()
}

pub(crate) fn run() {
    let app = with_commands(tauri::Builder::default())
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
            }
        }))
        .setup(|app| {
            let data_dir = app.path().app_data_dir().unwrap_or_else(|_| PathBuf::from("."));
            let log_dir = app.path().app_log_dir().unwrap_or_else(|_| data_dir.join("logs"));
            crate::common::init_logging(&log_dir);
            let candidates = secrets::candidates();
            tracing::info!(version = env!("CARGO_PKG_VERSION"), data = %data_dir.display(), passwords = candidates.len(), test_build = secrets::DUMMY, commands = ?FIELD_COMMANDS, "BASIR Station HIL starting");
            let station = Station::new(&data_dir, Arc::new(Quiet), Arc::new(NoSecrets));
            tauri::async_runtime::block_on(station.field_configure(FieldConfig::field(candidates)));
            if let Some(w) = app.get_webview_window("main") {
                crate::common::guard_web_process(&w);
            }
            app.manage(FieldApp { station, data_dir, log_dir, serial: Mutex::default() });
            Ok(())
        })
        .build(field_context())
        .expect("BASIR Station HIL failed to start");
    app.run(|handle, event| {
        if let tauri::RunEvent::Exit = event {
            let state = handle.state::<FieldApp>();
            state.serial.lock().unwrap().close();
            let station = state.station.clone();
            tauri::async_runtime::block_on(station.field_disconnect());
            tracing::info!("BASIR Station HIL closed");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri::test::{INVOKE_KEY, MockRuntime, get_ipc_response, mock_builder};
    use tauri::webview::InvokeRequest;

    /// Every `#[tauri::command]` of the full edition, read from its source (`full.rs` and its modules).
    fn full_commands() -> Vec<String> {
        let mut out = Vec::new();
        for src in [include_str!("full.rs"), include_str!("full/provision_cmds.rs")] {
            let mut next = false;
            for line in src.lines().map(str::trim) {
                if line == "#[tauri::command]" {
                    next = true;
                    continue;
                }
                if next && !line.starts_with("#[") {
                    let rest = line.trim_start_matches("pub ").trim_start_matches("async ");
                    if let Some(name) = rest.strip_prefix("fn ").map(|r| r.split(['(', '<']).next().unwrap_or("").to_string()) {
                        out.push(name);
                    }
                    next = false;
                }
            }
        }
        out
    }

    fn call(w: &tauri::WebviewWindow<MockRuntime>, cmd: &str) -> Result<serde_json::Value, serde_json::Value> {
        let url = if cfg!(windows) { "http://tauri.localhost" } else { "tauri://localhost" };
        get_ipc_response(
            w,
            InvokeRequest {
                cmd: cmd.into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: url.parse().unwrap(),
                body: tauri::ipc::InvokeBody::default(),
                headers: Default::default(),
                invoke_key: INVOKE_KEY.to_string(),
            },
        )
        .map(|b| b.deserialize::<serde_json::Value>().unwrap_or(serde_json::Value::Null))
    }

    fn unknown(r: &Result<serde_json::Value, serde_json::Value>) -> bool {
        matches!(r, Err(serde_json::Value::String(m)) if m.contains("not found") || m.contains("not allowed"))
    }

    #[test]
    fn the_field_build_registers_its_commands_and_nothing_else() {
        assert_eq!(FIELD_COMMANDS, &["field_info", "field_net", "field_search", "field_connect", "field_state", "field_refresh", "field_switch", "field_frame", "field_disconnect", "field_serial_ports", "field_serial_start", "field_serial_status", "field_serial_stop"]);
        // the edition's own identity, from the feature alone (build.rs puts tauri.field.conf.json over the base)
        let ctx = field_context::<MockRuntime>();
        let c = ctx.config();
        assert_eq!((c.identifier.as_str(), c.product_name.as_deref(), c.main_binary_name.as_deref()), ("ir.basir.station.hil", Some("BASIR Station HIL"), Some("basir-station-hil")));
        assert_eq!(c.app.windows.len(), 1);
        assert_eq!((c.app.windows[0].title.as_str(), c.app.windows[0].devtools), ("بصیر استیشن HIL", Some(false)));
        assert_eq!(c.app.security.capabilities.len(), 1, "only the field capability");
        // the app, on the mock runtime, with a station that searches nowhere
        let tmp = std::env::temp_dir().join(format!("station-field-ipc-{}", std::process::id()));
        let station = Station::new(&tmp, Arc::new(Quiet), Arc::new(NoSecrets));
        tauri::async_runtime::block_on(station.field_configure(FieldConfig { hosts: vec![], ..FieldConfig::field(vec![]) }));
        let app = with_commands(mock_builder()).manage(FieldApp { station, data_dir: tmp.clone(), log_dir: tmp.clone(), serial: Mutex::default() }).build(ctx).expect("the field app builds");
        let w = match app.get_webview_window("main") {
            Some(w) => w,
            None => tauri::WebviewWindowBuilder::new(&app, "main", Default::default()).build().unwrap(),
        };
        // each field command is there (its own answer, or its own complaint about missing arguments)
        for c in FIELD_COMMANDS {
            let r = call(&w, c);
            assert!(!unknown(&r), "{c}: {r:?}");
        }
        assert_eq!(call(&w, "field_info").unwrap()["product"], "BASIR Station HIL");
        assert_eq!(call(&w, "field_state"), Ok(serde_json::Value::Null), "no board");
        // every command of the full edition is absent, and the plugins' and Tauri's own are refused
        let full = full_commands();
        assert!(full.len() > 80 && full.iter().any(|c| c == "run_action") && full.iter().any(|c| c == "prov_restart"), "{full:?}");
        for c in &full {
            assert!(!FIELD_COMMANDS.contains(&c.as_str()), "{c} is a full-edition name");
            let r = call(&w, c);
            assert!(unknown(&r), "{c} answered in the field edition: {r:?}");
        }
        for c in [
            "plugin:dialog|open",
            "plugin:dialog|save",
            "plugin:opener|open_path",
            "plugin:opener|open_url",
            "plugin:window-state|save_window_state",
            "plugin:window|close",
            "plugin:webview|internal_toggle_devtools",
            "plugin:path|resolve_directory",
            "plugin:app|version",
            "plugin:event|listen",
        ] {
            let r = call(&w, c);
            assert!(unknown(&r), "{c} answered in the field edition: {r:?}");
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_test_build_carries_the_dummy_passwords_only() {
        // `cargo test` builds without BASIR_FIELD_PASSWORDS: the dummies of the loopback tests
        if secrets::DUMMY {
            assert_eq!(secrets::candidates(), vec!["basir-field-dummy-1", "basir-field-dummy-2"]);
        } else {
            assert!(!secrets::candidates().is_empty());
        }
    }
}
