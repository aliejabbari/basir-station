//! BASIR Station desktop app: a native window (Tauri 2) over `station_core::station`.
//!
//! This layer only wires things together: the commands the UI calls, events back to the UI,
//! the OS keyring for passwords, and the station's own log file. All behaviour lives in
//! station-core, where it is tested without a window.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use serde::Serialize;
use serde_json::json;
use station_core::actions::{Action, KeyChange, Outcome, Plan};
use station_core::cfg_settings::Settings;
use station_core::cfg::{Compatibility, Diff};
use station_core::discovery::LocalNet;
use station_core::fleet::{KnownBoard, Profile};
use station_core::download::Progress;
use station_core::live::LiveView;
use station_core::model::{ConfigSummary, LogTail};
use station_core::snapshot::Snapshot;
use station_core::recordings::RecordingRoot;
use station_core::maps::{Region, ZoomCompare};
use station_core::flash;
use station_core::station::{CameraOptions, CameraReady, MapCopy, MapSide, SoftwarePlan};
use station_core::station::{BoardEvent, ConnectResult, Events, FoundView, HilPreflight, HilVerification, ProfileView, Secrets, Station};
use station_core::{ErrorInfo, probe};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_opener::OpenerExt;

type Res<T> = Result<T, ErrorInfo>;

mod provision_cmds;

struct AppState {
    station: Arc<Station>,
    data_dir: PathBuf,
    log_dir: PathBuf,
}

// ───────────────────────────── bridges ─────────────────────────────

struct UiEvents(AppHandle);

impl Events for UiEvents {
    fn snapshot(&self, board_key: &str, snap: &Snapshot) {
        let _ = self.0.emit("board-snapshot", json!({ "board_key": board_key, "snapshot": snap }));
    }
    fn board_event(&self, ev: &BoardEvent) {
        let _ = self.0.emit("board-event", ev.clone());
    }
    fn scan_progress(&self, done: usize, total: usize) {
        let _ = self.0.emit("scan-progress", json!({ "done": done, "total": total }));
    }
    fn live(&self, board_key: &str, view: &LiveView) {
        let _ = self.0.emit("board-live", json!({ "board_key": board_key, "view": view }));
    }
    fn download(&self, progress: &Progress) {
        let _ = self.0.emit("download-progress", progress.clone());
    }
    fn map_copy(&self, progress: &station_core::maptransfer::Progress) {
        let _ = self.0.emit("map-copy", progress.clone());
    }
    fn map_scan(&self, progress: &station_core::station::MapScan) {
        let _ = self.0.emit("map-scan", progress.clone());
    }
    fn root_job(&self, progress: &station_core::rootjob::JobProgress) {
        let _ = self.0.emit("root-job", progress.clone());
    }
    fn action_progress(&self, board_key: &str, plan_id: &str, step: usize, total: usize) {
        let _ = self.0.emit("action-progress", json!({ "board_key": board_key, "plan_id": plan_id, "step": step, "total": total }));
    }
}

/// Passwords live in the OS store: Windows Credential Manager, the Secret Service on Linux.
struct Keyring;

const KEYRING_SERVICE: &str = "basir-station";

impl Secrets for Keyring {
    fn get(&self, id: &str) -> Option<String> {
        keyring::Entry::new(KEYRING_SERVICE, id).ok()?.get_password().ok()
    }
    fn set(&self, id: &str, secret: &str) -> Result<(), String> {
        keyring::Entry::new(KEYRING_SERVICE, id)
            .map_err(|e| e.to_string())?
            .set_password(secret)
            .map_err(|e| e.to_string())
    }
    fn delete(&self, id: &str) {
        if let Ok(e) = keyring::Entry::new(KEYRING_SERVICE, id) {
            let _ = e.delete_credential();
        }
    }
}

// ───────────────────────────── commands ─────────────────────────────

#[derive(Serialize)]
struct AppInfo {
    version: &'static str,
    probe_version: &'static str,
    platform: String,
    data_dir: String,
    log_dir: String,
    demo_only: bool,
    /// Demo boards are listed (`BASIR_STATION_DEMO` or the tour); never in normal use.
    demo: bool,
    /// `BASIR_STATION_TOUR` set: the UI walks through its pages on the demo boards by itself
    /// (for screenshots and smoke tests); never set in normal use.
    tour: bool,
    /// A map folder the tour compares the demo board with (`BASIR_STATION_TOUR_MAP`).
    tour_map: Option<String>,
    /// A real board the tour connects to (`BASIR_STATION_TOUR_HOST`).
    tour_host: Option<String>,
}

fn demo_wanted() -> bool {
    std::env::var_os("BASIR_STATION_DEMO").is_some() || std::env::var_os("BASIR_STATION_TOUR").is_some()
}

#[tauri::command]
fn app_info(s: State<'_, AppState>) -> AppInfo {
    AppInfo {
        version: env!("CARGO_PKG_VERSION"),
        probe_version: probe::script_version(),
        platform: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        data_dir: s.data_dir.display().to_string(),
        log_dir: s.log_dir.display().to_string(),
        demo_only: false,
        demo: demo_wanted(),
        tour: std::env::var_os("BASIR_STATION_TOUR").is_some(),
        tour_map: std::env::var("BASIR_STATION_TOUR_MAP").ok(),
        tour_host: std::env::var("BASIR_STATION_TOUR_HOST").ok(),
    }
}

#[tauri::command]
async fn list_profiles(s: State<'_, AppState>) -> Res<Vec<ProfileView>> {
    Ok(s.station.list_profiles().await)
}

#[tauri::command]
async fn save_profile(s: State<'_, AppState>, profile: Profile, password: Option<String>) -> Res<Profile> {
    s.station.save_profile(profile, password).await.map_err(Into::into)
}

#[tauri::command]
async fn delete_profile(s: State<'_, AppState>, id: String) -> Res<()> {
    s.station.delete_profile(&id).await.map_err(Into::into)
}

#[tauri::command]
async fn known_boards(s: State<'_, AppState>) -> Res<Vec<KnownBoard>> {
    Ok(s.station.known_boards().await)
}

#[tauri::command]
fn local_networks(s: State<'_, AppState>) -> Vec<LocalNet> {
    s.station.local_networks()
}

#[tauri::command]
async fn scan_network(s: State<'_, AppState>, port: u16) -> Res<Vec<FoundView>> {
    Ok(s.station.scan(if port == 0 { 22 } else { port }).await)
}

/// Find boards on 10.0.0.0/24 through a wired Ethernet port and name them without a password (host key,
/// optionally this computer's SSH keys); where each saved board is.
#[tauri::command]
async fn scan_boards(s: State<'_, AppState>, port: u16, try_keys: bool) -> Res<station_core::station::BoardScan> {
    Ok(s.station.scan_boards(port, try_keys).await)
}

/// This computer's interfaces, judged, and its wired Ethernet links on 10.0.0.0/24 (the 10.0.0.x banner).
#[tauri::command]
async fn board_net() -> Res<station_core::discovery::BoardNet> {
    tauri::async_runtime::spawn_blocking(station_core::discovery::board_net).await.map_err(|e| ErrorInfo { code: "other", message: e.to_string() })
}

#[tauri::command]
async fn cancel_scan(s: State<'_, AppState>) -> Res<()> {
    s.station.cancel_scan().await;
    Ok(())
}

#[tauri::command]
async fn recording_sizes(s: State<'_, AppState>, board_key: String, paths: Vec<String>) -> Res<Vec<station_core::model::DirSize>> {
    s.station.recording_sizes(&board_key, paths).await.map_err(Into::into)
}

#[tauri::command]
async fn connect(s: State<'_, AppState>, profile_id: String, password: Option<String>) -> Res<ConnectResult> {
    s.station.connect(&profile_id, password).await.map_err(|e| {
        tracing::warn!(profile = %profile_id, "connect failed: {e}");
        e.into()
    })
}

#[tauri::command]
async fn disconnect(s: State<'_, AppState>, board_key: String) -> Res<()> {
    s.station.disconnect(&board_key).await;
    Ok(())
}

#[tauri::command]
async fn refresh(s: State<'_, AppState>, board_key: String, full: bool) -> Res<Snapshot> {
    s.station.refresh(&board_key, full).await.map_err(Into::into)
}

#[tauri::command]
async fn read_config(s: State<'_, AppState>, board_key: String, path: String) -> Res<ConfigSummary> {
    s.station.read_config(&board_key, &path).await.map_err(Into::into)
}

#[tauri::command]
async fn config_compat(s: State<'_, AppState>, board_key: String, config_path: String, build: String) -> Res<Compatibility> {
    s.station.config_compat(&board_key, &config_path, &build).await.map_err(Into::into)
}

#[tauri::command]
async fn config_settings(s: State<'_, AppState>, board_key: String, config_path: String, changes: Option<Vec<KeyChange>>) -> Res<Settings> {
    s.station.config_settings(&board_key, &config_path, &changes.unwrap_or_default()).await.map_err(Into::into)
}

/// Before a serial-HIL config names a recording, a map and a DEM: are they on the board, and do the map and
/// DEM lie under the recording's track?
#[tauri::command]
async fn serial_hil_check(s: State<'_, AppState>, board_key: String, source: station_core::configs::HilSource) -> Res<station_core::configs::HilCheck> {
    s.station.serial_hil_check(&board_key, source).await.map_err(Into::into)
}

#[tauri::command]
async fn config_diff(s: State<'_, AppState>, board_key: String, a: String, b: String) -> Res<Diff> {
    s.station.config_diff(&board_key, &a, &b).await.map_err(Into::into)
}

#[tauri::command]
async fn tail_log(s: State<'_, AppState>, board_key: String, path: String, lines: u32) -> Res<LogTail> {
    s.station.tail_log(&board_key, &path, lines).await.map_err(Into::into)
}

#[tauri::command]
async fn list_recordings(s: State<'_, AppState>, board_key: String) -> Res<Vec<RecordingRoot>> {
    s.station.recordings(&board_key).await.map_err(Into::into)
}

#[tauri::command]
async fn analyze_recording(s: State<'_, AppState>, board_key: String, path: String) -> Res<Vec<RecordingRoot>> {
    s.station.analyze_recording(&board_key, &path).await.map_err(Into::into)
}

#[tauri::command]
async fn hil_preflight(s: State<'_, AppState>, board_key: String, recording: String) -> Res<HilPreflight> {
    s.station.hil_preflight(&board_key, &recording).await.map_err(Into::into)
}

#[tauri::command]
async fn verify_hil(s: State<'_, AppState>, board_key: String, config_path: String) -> Res<HilVerification> {
    s.station.verify_hil(&board_key, &config_path, Duration::from_secs(75)).await.map_err(Into::into)
}

#[tauri::command]
async fn accept_host_key(s: State<'_, AppState>, serial: String, fingerprint: String) -> Res<()> {
    s.station.accept_host_key(&serial, &fingerprint).await.map_err(Into::into)
}

#[tauri::command]
async fn start_live(s: State<'_, AppState>, board_key: String) -> Res<()> {
    s.station.start_live(&board_key).await.map_err(Into::into)
}

/// A finished run on the ground-control page: its views come as `board-live` events keyed `replay:<id>`.
#[tauri::command]
async fn replay_open(s: State<'_, AppState>, source: station_core::station::ReplaySource) -> Res<station_core::ground::replay::ReplayInfo> {
    s.station.replay_open(source).await.map_err(Into::into)
}

#[tauri::command]
async fn replay_control(s: State<'_, AppState>, id: String, cmd: station_core::ground::replay::ReplayCmd) -> Res<()> {
    s.station.replay_control(&id, cmd).await.map_err(Into::into)
}

#[tauri::command]
async fn replay_close(s: State<'_, AppState>, id: String) -> Res<()> {
    s.station.replay_close(&id).await;
    Ok(())
}

#[tauri::command]
async fn stop_live(s: State<'_, AppState>, board_key: String) -> Res<()> {
    s.station.stop_live(&board_key).await;
    Ok(())
}

#[tauri::command]
async fn plan_action(s: State<'_, AppState>, board_key: String, action: Action) -> Res<Plan> {
    s.station.plan_action(&board_key, action).await.map_err(Into::into)
}

#[tauri::command]
async fn run_action(
    s: State<'_, AppState>,
    board_key: String,
    plan_id: String,
    sudo_password: Option<String>,
    use_login_password: bool,
) -> Res<Outcome> {
    s.station.run_action(&board_key, &plan_id, sudo_password, use_login_password).await.map_err(Into::into)
}

#[tauri::command]
async fn start_download(
    s: State<'_, AppState>,
    board_key: String,
    sources: Vec<String>,
    dest: String,
    preset: String,
    max_rate: u64,
) -> Res<String> {
    s.station.start_download(&board_key, sources, PathBuf::from(dest), &preset, max_rate).await.map_err(Into::into)
}

// ───── maps ─────

#[tauri::command]
async fn map_copy(s: State<'_, AppState>, side: MapSide, fresh: bool, deep: Option<bool>) -> Res<MapCopy> {
    s.station.map_copy_opts(side, fresh, deep.unwrap_or(false)).await.map_err(Into::into)
}

#[tauri::command]
async fn map_compare(s: State<'_, AppState>, source: MapSide, target: Option<MapSide>, region: Region) -> Res<Vec<ZoomCompare>> {
    s.station.map_compare(source, target, region).await.map_err(Into::into)
}

#[tauri::command]
async fn map_route(s: State<'_, AppState>, board_key: String, recording: String) -> Res<station_core::model::Coverage> {
    s.station.map_route(&board_key, &recording).await.map_err(Into::into)
}

#[tauri::command]
async fn start_map_copy(s: State<'_, AppState>, from: MapSide, to: MapSide, region: Region, zooms: Vec<u32>, dem: bool, meta_only: Option<bool>) -> Res<String> {
    s.station.start_map_copy(from, to, region, zooms, dem, meta_only.unwrap_or(false)).await.map_err(Into::into)
}

#[tauri::command]
async fn cancel_map_copy(s: State<'_, AppState>, id: String) -> Res<()> {
    s.station.cancel_map_copy(&id).await;
    Ok(())
}

#[tauri::command]
async fn fix_map_meta(s: State<'_, AppState>, side: MapSide, only: Option<Vec<u32>>) -> Res<String> {
    s.station.fix_map_meta(side, only).await.map_err(Into::into)
}

#[tauri::command]
async fn map_verify(s: State<'_, AppState>, source: MapSide, target: MapSide, region: Region, zooms: Vec<u32>, meta_only: Option<bool>) -> Res<station_core::maps::Verification> {
    s.station.map_verify(source, target, region, zooms, meta_only.unwrap_or(false)).await.map_err(Into::into)
}

#[tauri::command]
async fn map_zoom_plan(s: State<'_, AppState>, source: MapSide, target: MapSide, region: Region, zooms: Vec<u32>, meta_only: bool) -> Res<Vec<station_core::maps::MapFault>> {
    s.station.map_zoom_plan(source, target, region, zooms, meta_only).await.map_err(Into::into)
}

#[tauri::command]
async fn map_holes(s: State<'_, AppState>, source: Option<MapSide>, target: MapSide, region: Region, z: u32) -> Res<station_core::station::Holes> {
    s.station.map_holes(source, target, region, z).await.map_err(Into::into)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn export_holes(s: State<'_, AppState>, path: String, source: Option<MapSide>, target: MapSide, region: Region, z: u32, format: String) -> Res<u64> {
    s.station.export_holes(path, source, target, region, z, format).await.map_err(Into::into)
}

#[tauri::command]
async fn areas_list(s: State<'_, AppState>) -> Res<Vec<station_core::areas::SavedArea>> {
    Ok(s.station.areas_list().await)
}

#[tauri::command]
async fn area_save(s: State<'_, AppState>, area: station_core::areas::SavedArea) -> Res<station_core::areas::SavedArea> {
    s.station.area_save(area).await.map_err(Into::into)
}

#[tauri::command]
async fn area_delete(s: State<'_, AppState>, id: String) -> Res<()> {
    s.station.area_delete(&id).await.map_err(Into::into)
}

#[tauri::command]
async fn area_import(s: State<'_, AppState>, path: String, corridor_km: f64) -> Res<station_core::areas::Imported> {
    s.station.area_import(path, corridor_km).await.map_err(Into::into)
}

#[tauri::command]
async fn area_export(s: State<'_, AppState>, path: String, name: String, shapes: Vec<station_core::areas::AreaShape>, format: String) -> Res<()> {
    s.station.area_export(path, name, shapes, format).await.map_err(Into::into)
}

#[tauri::command]
async fn read_dem_file(s: State<'_, AppState>, path: String) -> Res<station_core::maps::DemSource> {
    s.station.read_dem_file(path).await.map_err(Into::into)
}

#[tauri::command]
async fn read_route_file(s: State<'_, AppState>, path: String) -> Res<station_core::waypoints::Waypoints> {
    s.station.read_route_file(path).await.map_err(Into::into)
}

// ───── setting up a board ─────

#[tauri::command]
async fn setup_checklist(s: State<'_, AppState>, board_key: String) -> Res<station_core::setup::Setup> {
    s.station.setup(&board_key).await.map_err(Into::into)
}

#[tauri::command]
async fn software_plan(s: State<'_, AppState>, from: String, to: String) -> Res<SoftwarePlan> {
    s.station.software_plan(&from, &to).await.map_err(Into::into)
}

#[tauri::command]
async fn start_software_copy(s: State<'_, AppState>, plan: SoftwarePlan, sudo_password: Option<String>, use_login_password: bool) -> Res<String> {
    s.station.start_software_copy(plan, sudo_password, use_login_password).await.map_err(Into::into)
}

#[derive(Serialize)]
struct FlashInfo {
    supported: bool,
    devices: Vec<flash::RecoveryDevice>,
    kits: Vec<flash::L4tDir>,
}

#[tauri::command]
async fn flash_info(extra: Vec<String>) -> Res<FlashInfo> {
    let extra: Vec<PathBuf> = extra.into_iter().map(PathBuf::from).collect();
    let r = tauri::async_runtime::spawn_blocking(move || FlashInfo { supported: flash::supported(), devices: flash::find_recovery_devices(), kits: flash::find_l4t_dirs(&extra) }).await;
    r.map_err(|e| ErrorInfo { code: "other", message: e.to_string() })
}

fn flash_plan_of(req: &flash::FlashRequest) -> Res<flash::FlashPlan> {
    let kit = flash::inspect_l4t(&req.l4t_dir).ok_or_else(|| ErrorInfo { code: "other", message: format!("not a Linux_for_Tegra folder: {}", req.l4t_dir.display()) })?;
    flash::plan(req, &kit).map_err(|e| ErrorInfo { code: "flash.invalid", message: e })
}

#[tauri::command]
async fn flash_plan(req: flash::FlashRequest) -> Res<flash::FlashPlan> {
    flash_plan_of(&req)
}

/// Write the flash script and open it in a terminal, where the operator gives sudo and watches.
#[tauri::command]
async fn flash_run(s: State<'_, AppState>, req: flash::FlashRequest) -> Res<String> {
    if !flash::supported() {
        return Err(ErrorInfo { code: "flash.unsupported", message: "flashing needs an Ubuntu PC".into() });
    }
    let mut plan = flash_plan_of(&req)?;
    plan.set_password(req.password.clone());
    let dir = s.data_dir.join("flash");
    let script = flash::write_script(&plan, &dir).map_err(|e| ErrorInfo { code: "io", message: e.to_string() })?;
    let cmd = flash::terminal_command(&script).ok_or_else(|| ErrorInfo { code: "flash.no_terminal", message: script.display().to_string() })?;
    std::process::Command::new(&cmd[0]).args(&cmd[1..]).spawn().map_err(|e| ErrorInfo { code: "io", message: e.to_string() })?;
    tracing::info!(script = %script.display(), host = %plan.hostname, ip = %plan.ip, "flash started in a terminal");
    Ok(script.display().to_string())
}


// ───── the new-board wizard ─────

/// Places on the development PC where the A603 archives and the merged DEM are kept: offered as
/// suggestions when they exist, never required.
const KNOWN_ARCHIVE_DIRS: &[&str] = &["/data/a603_jp62"];
const KNOWN_DEMS: &[&str] = &["/data/basir_sitl/abyek_dem/tehran_abyek_dem.tif"];

#[derive(Serialize)]
struct WizardEnv {
    flash_supported: bool,
    pkexec: bool,
    carriers: Vec<station_core::kit::CarrierInfo>,
    archive_dirs: Vec<String>,
    dems: Vec<String>,
    home: Option<String>,
}

#[tauri::command]
fn wizard_env(app: AppHandle) -> WizardEnv {
    let exists = |v: &[&str]| v.iter().filter(|p| Path::new(p).exists()).map(|p| p.to_string()).collect::<Vec<_>>();
    WizardEnv {
        flash_supported: flash::supported(),
        pkexec: station_core::rootjob::pkexec_available(),
        carriers: station_core::kit::Carrier::ALL.iter().map(|c| c.info()).collect(),
        archive_dirs: exists(KNOWN_ARCHIVE_DIRS),
        dems: exists(KNOWN_DEMS),
        home: app.path().home_dir().ok().map(|h| h.display().to_string()),
    }
}

#[tauri::command]
async fn kit_find(s: State<'_, AppState>, extra: Vec<String>, carrier: station_core::kit::Carrier) -> Res<Vec<station_core::kit::KitCheck>> {
    s.station.kit_find(extra, carrier).await.map_err(Into::into)
}

#[tauri::command]
async fn kit_check(s: State<'_, AppState>, path: String, carrier: station_core::kit::Carrier) -> Res<Option<station_core::kit::KitCheck>> {
    s.station.kit_check(path, carrier).await.map_err(Into::into)
}

#[tauri::command]
async fn kit_archives(s: State<'_, AppState>, dir: String, carrier: station_core::kit::Carrier, md5: bool) -> Res<station_core::kit::ArchiveSet> {
    s.station.kit_archives(dir, carrier, md5).await.map_err(Into::into)
}

#[tauri::command]
async fn kit_prepare_plan(s: State<'_, AppState>, req: station_core::kit::PrepareRequest) -> Res<station_core::kit::PreparePlan> {
    s.station.kit_prepare_plan(req).await.map_err(Into::into)
}

#[tauri::command]
async fn kit_prepare_start(s: State<'_, AppState>, req: station_core::kit::PrepareRequest) -> Res<String> {
    s.station.kit_prepare_start(req).await.map_err(Into::into)
}

/// Without pkexec: the same script in a terminal, where the operator gives sudo and watches.
#[tauri::command]
async fn kit_prepare_terminal(s: State<'_, AppState>, req: station_core::kit::PrepareRequest) -> Res<String> {
    let plan = s.station.kit_prepare_plan(req).await.map_err(ErrorInfo::from)?;
    let dir = station_core::rootjob::script_dir(&s.data_dir);
    std::fs::create_dir_all(&dir).map_err(|e| ErrorInfo { code: "io", message: e.to_string() })?;
    let path = dir.join(&plan.script_name);
    let _ = std::fs::remove_file(&path);
    std::fs::write(&path, plan.script.as_bytes()).map_err(|e| ErrorInfo { code: "io", message: e.to_string() })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700));
    }
    let cmd = flash::terminal_command(&path).ok_or_else(|| ErrorInfo { code: "flash.no_terminal", message: path.display().to_string() })?;
    std::process::Command::new(&cmd[0]).args(&cmd[1..]).spawn().map_err(|e| ErrorInfo { code: "io", message: e.to_string() })?;
    Ok(path.display().to_string())
}

#[tauri::command]
async fn flash_start(s: State<'_, AppState>, req: flash::FlashRequest) -> Res<String> {
    s.station.flash_start(req).await.map_err(Into::into)
}

#[tauri::command]
async fn root_job(s: State<'_, AppState>, id: String) -> Res<Option<station_core::rootjob::JobProgress>> {
    Ok(s.station.root_job(&id).await)
}

#[tauri::command]
async fn recovery_devices(s: State<'_, AppState>) -> Res<Vec<flash::RecoveryDevice>> {
    Ok(s.station.recovery_devices().await)
}

#[derive(Serialize)]
struct AddrCheckView {
    #[serde(flatten)]
    check: station_core::discovery::AddrCheck,
    known: Vec<String>,
}

#[tauri::command]
async fn check_addr(s: State<'_, AppState>, ip_cidr: String) -> Res<AddrCheckView> {
    let (check, known) = s.station.check_addr(&ip_cidr).await.map_err(ErrorInfo::from)?;
    Ok(AddrCheckView { check, known })
}

#[tauri::command]
async fn ssh_ready(s: State<'_, AppState>, ip: String) -> Res<Option<String>> {
    s.station.ssh_ready(&ip).await.map_err(Into::into)
}

#[tauri::command]
async fn local_archives(s: State<'_, AppState>, extra: Vec<String>) -> Res<Vec<station_core::restore::LocalArchive>> {
    Ok(s.station.local_archives(extra).await)
}

#[tauri::command]
async fn archive_plan(s: State<'_, AppState>, to: String, archive: String) -> Res<station_core::restore::ArchivePlan> {
    s.station.archive_plan(&to, &archive).await.map_err(Into::into)
}

#[tauri::command]
async fn start_archive_copy(s: State<'_, AppState>, plan: station_core::restore::ArchivePlan, sudo_password: Option<String>, use_login_password: bool) -> Res<String> {
    s.station.start_archive_copy(plan, sudo_password, use_login_password).await.map_err(Into::into)
}

#[derive(Serialize)]
struct DemCopyStarted {
    id: String,
    path: String,
}

#[tauri::command]
async fn start_dem_copy(s: State<'_, AppState>, to: String, local: String) -> Res<DemCopyStarted> {
    let (id, path) = s.station.start_dem_copy(&to, &local).await.map_err(ErrorInfo::from)?;
    Ok(DemCopyStarted { id, path })
}

#[tauri::command]
async fn wizard_list(s: State<'_, AppState>) -> Res<Vec<station_core::wizard::WizardState>> {
    Ok(s.station.wizard_list().await)
}

#[tauri::command]
async fn wizard_save(s: State<'_, AppState>, state: station_core::wizard::WizardState) -> Res<station_core::wizard::WizardState> {
    s.station.wizard_save(state).await.map_err(Into::into)
}

#[tauri::command]
async fn wizard_delete(s: State<'_, AppState>, id: String) -> Res<()> {
    s.station.wizard_delete(&id).await.map_err(Into::into)
}


// ───── camera ─────

#[tauri::command]
async fn camera_start(
    app: AppHandle,
    s: State<'_, AppState>,
    board_key: String,
    options: CameraOptions,
    sudo_password: Option<String>,
    use_login_password: bool,
) -> Res<CameraReady> {
    let wheels = app.path().resource_dir().ok().map(|d| d.join("camera"));
    s.station.camera_start(&board_key, options, sudo_password, use_login_password, wheels).await.map_err(Into::into)
}

#[tauri::command]
async fn camera_stop(s: State<'_, AppState>, board_key: String) -> Res<()> {
    s.station.camera_stop(&board_key).await.map_err(Into::into)
}

#[tauri::command]
async fn camera_running(s: State<'_, AppState>, board_key: String) -> Res<Option<CameraReady>> {
    Ok(s.station.camera_running(&board_key).await)
}

/// JSON from the camera server: GET without a body, POST with one. Non-2xx replies come back as
/// `{"http_status": n, ...body}` so the page can show the server's reason.
#[tauri::command]
async fn camera_call(s: State<'_, AppState>, board_key: String, path: String, body: Option<serde_json::Value>) -> Res<serde_json::Value> {
    let method = if body.is_some() { "POST" } else { "GET" };
    let data = body.map(|b| serde_json::to_vec(&b).unwrap_or_default());
    let r = s.station.camera_http(&board_key, method, &path, data).await.map_err(ErrorInfo::from)?;
    let mut v: serde_json::Value = serde_json::from_slice(&r.body).unwrap_or(serde_json::Value::Null);
    if !(200..300).contains(&r.status) {
        if !v.is_object() {
            v = json!({});
        }
        v["http_status"] = json!(r.status);
    }
    Ok(v)
}

#[tauri::command]
async fn cancel_download(s: State<'_, AppState>, id: String) -> Res<()> {
    s.station.cancel_download(&id).await;
    Ok(())
}

/// `~/BASIR_logs/<hostname>_<serial>`: where downloads go unless the operator picks a folder.
#[tauri::command]
async fn default_download_dir(app: AppHandle, s: State<'_, AppState>, board_key: String) -> Res<String> {
    let home = app.path().home_dir().map_err(|e| ErrorInfo { code: "other", message: e.to_string() })?;
    let name = match s.station.snapshot(&board_key).await.and_then(|snap| snap.report.identity) {
        Some(id) => format!("{}_{}", id.hostname.unwrap_or_else(|| "board".into()), id.serial.unwrap_or_default()),
        None => board_key,
    };
    Ok(home.join("BASIR_logs").join(name.trim_end_matches('_')).display().to_string())
}

#[tauri::command]
fn open_path(app: AppHandle, path: String) -> Res<()> {
    app.opener().open_path(path, None::<&str>).map_err(|e| ErrorInfo { code: "other", message: e.to_string() })
}

#[tauri::command]
fn open_log_dir(app: AppHandle, s: State<'_, AppState>) -> Res<()> {
    app.opener()
        .open_path(s.log_dir.display().to_string(), None::<&str>)
        .map_err(|e| ErrorInfo { code: "other", message: e.to_string() })
}

// ───────────────────────────── start ─────────────────────────────

static LOG_GUARD: OnceLock<tracing_appender::non_blocking::WorkerGuard> = OnceLock::new();

fn init_logging(dir: &Path) {
    use tracing_subscriber::EnvFilter;
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let Ok(appender) = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("station")
        .filename_suffix("log")
        .max_log_files(14)
        .build(dir)
    else {
        return;
    };
    let (writer, guard) = tracing_appender::non_blocking(appender);
    let filter = EnvFilter::try_from_env("BASIR_STATION_LOG")
        .unwrap_or_else(|_| EnvFilter::new("info,russh=warn,tao=warn,wry=warn"));
    if tracing_subscriber::fmt().with_writer(writer).with_ansi(false).with_target(false).with_env_filter(filter).try_init().is_ok() {
        let _ = LOG_GUARD.set(guard);
    }
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!("panic: {info}");
        default(info);
    }));
}

/// Satellite imagery under the map page: Google's tiles, fetched once and kept on this computer so
/// the same area shows again without internet (in the field).
async fn basemap_tile(cache: &Path, z: u32, x: u32, y: u32) -> Option<Vec<u8>> {
    if z > 21 || x >= (1u32 << z) || y >= (1u32 << z) {
        return None;
    }
    let file = cache.join(format!("{z}/{x}/{y}.jpg"));
    if let Ok(b) = tokio::fs::read(&file).await {
        return Some(b);
    }
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    let client = CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(concat!("BASIR-Station/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(12))
            .build()
            .unwrap_or_default()
    });
    let url = format!("https://mt{}.google.com/vt/lyrs=s&x={x}&y={y}&z={z}", (x + y) % 4);
    let r = client.get(url).send().await.ok()?;
    if !r.status().is_success() {
        return None;
    }
    let b = r.bytes().await.ok()?.to_vec();
    if b.len() > 100 {
        if let Some(d) = file.parent() {
            let _ = tokio::fs::create_dir_all(d).await;
        }
        let tmp = file.with_extension("part");
        if tokio::fs::write(&tmp, &b).await.is_ok() {
            let _ = tokio::fs::rename(&tmp, &file).await;
        }
    }
    Some(b)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_window_state::Builder::default().build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .register_asynchronous_uri_scheme_protocol("tiles", |ctx, request, responder| {
            let station = ctx.app_handle().state::<AppState>().station.clone();
            let path = request.uri().path().trim_start_matches('/').to_string();
            tauri::async_runtime::spawn(async move {
                let parts: Vec<&str> = path.split('/').collect();
                let tile = match parts.as_slice() {
                    [key, z, x, y] => match (z.parse(), x.parse(), y.trim_end_matches(".png").parse()) {
                        (Ok(z), Ok(x), Ok(y)) => station.tile(key, z, x, y).await.ok().flatten(),
                        _ => None,
                    },
                    _ => None,
                };
                let response = match tile {
                    Some((bytes, ctype)) => tauri::http::Response::builder()
                        .status(200)
                        .header("Content-Type", ctype)
                        .header("Cache-Control", "max-age=86400")
                        .body(bytes),
                    None => tauri::http::Response::builder().status(404).body(Vec::new()),
                };
                if let Ok(r) = response {
                    responder.respond(r);
                }
            });
        })
        .register_asynchronous_uri_scheme_protocol("basemap", |ctx, request, responder| {
            // basemap://localhost/<z>/<x>/<y>
            let cache = ctx.app_handle().state::<AppState>().data_dir.join("basemap").join("google");
            let path = request.uri().path().trim_start_matches('/').to_string();
            tauri::async_runtime::spawn(async move {
                let p: Vec<u32> = path.trim_end_matches(".jpg").split('/').filter_map(|v| v.parse().ok()).collect();
                let tile = if p.len() == 3 { basemap_tile(&cache, p[0], p[1], p[2]).await } else { None };
                let response = match tile {
                    Some(b) => tauri::http::Response::builder().status(200).header("Content-Type", "image/jpeg").header("Cache-Control", "max-age=604800").body(b),
                    None => tauri::http::Response::builder().status(404).body(Vec::new()),
                };
                if let Ok(r) = response {
                    responder.respond(r);
                }
            });
        })
        .register_asynchronous_uri_scheme_protocol("camera", |ctx, request, responder| {
            // camera://localhost/<board key>/<path>?<query>: images from the board's camera server
            let station = ctx.app_handle().state::<AppState>().station.clone();
            let uri = request.uri().clone();
            tauri::async_runtime::spawn(async move {
                let path = uri.path().trim_start_matches('/');
                let (key, rest) = path.split_once('/').unwrap_or((path, ""));
                let key = percent_decode(key);
                let target = match uri.query() {
                    Some(q) => format!("/{rest}?{q}"),
                    None => format!("/{rest}"),
                };
                let r = station.camera_http(&key, "GET", &target, None).await;
                let response = match r {
                    Ok(r) => tauri::http::Response::builder()
                        .status(r.status)
                        .header("Content-Type", r.content_type)
                        .header("Cache-Control", "no-store")
                        .header("Access-Control-Allow-Origin", "*")
                        .header("Access-Control-Expose-Headers", "X-Crop")
                        .body(r.body),
                    Err(_) => tauri::http::Response::builder().status(503).body(Vec::new()),
                };
                if let Ok(r) = response {
                    responder.respond(r);
                }
            });
        })
        .setup(|app| {
            let data_dir = app.path().app_data_dir().unwrap_or_else(|_| PathBuf::from("."));
            let log_dir = app.path().app_log_dir().unwrap_or_else(|_| data_dir.join("logs"));
            init_logging(&log_dir);
            tracing::info!(version = env!("CARGO_PKG_VERSION"), data = %data_dir.display(), "BASIR Station starting");
            let station = Station::new(&data_dir, Arc::new(UiEvents(app.handle().clone())), Arc::new(Keyring));
            station.set_demo(demo_wanted());
            // the tour takes screenshots of the window: keep it in front while it runs
            if std::env::var_os("BASIR_STATION_TOUR").is_some() {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.set_always_on_top(true);
                }
            }
            // a password the tour (or a fresh install) may try on every board; never logged
            if let Ok(pw) = std::env::var("BASIR_STATION_KNOWN_PW") {
                station.add_known_password(&pw);
            }
            app.manage(AppState { station, data_dir, log_dir });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            app_info,
            list_profiles,
            save_profile,
            delete_profile,
            known_boards,
            local_networks,
            scan_network,
            scan_boards,
            board_net,
            cancel_scan,
            recording_sizes,
            connect,
            disconnect,
            refresh,
            read_config,
            config_compat,
            config_diff,
            config_settings,
            serial_hil_check,
            tail_log,
            list_recordings,
            analyze_recording,
            hil_preflight,
            verify_hil,
            accept_host_key,
            open_log_dir,
            start_live,
            stop_live,
            replay_open,
            replay_control,
            replay_close,
            start_download,
            cancel_download,
            default_download_dir,
            map_copy,
            map_compare,
            map_route,
            start_map_copy,
            cancel_map_copy,
            map_verify,
            map_zoom_plan,
            map_holes,
            export_holes,
            areas_list,
            area_save,
            area_delete,
            area_import,
            area_export,
            read_dem_file,
            read_route_file,
            fix_map_meta,
            setup_checklist,
            software_plan,
            start_software_copy,
            flash_info,
            flash_plan,
            flash_run,
            camera_start,
            camera_stop,
            camera_running,
            camera_call,
            open_path,
            plan_action,
            run_action,
            wizard_env,
            kit_find,
            kit_check,
            kit_archives,
            kit_prepare_plan,
            kit_prepare_start,
            kit_prepare_terminal,
            flash_start,
            root_job,
            recovery_devices,
            check_addr,
            ssh_ready,
            local_archives,
            archive_plan,
            start_archive_copy,
            start_dem_copy,
            provision_cmds::prov_board_tools,
            provision_cmds::prov_board_tools_import,
            provision_cmds::prov_board_tools_download,
            provision_cmds::prov_board_tools_release,
            provision_cmds::prov_camera_software,
            provision_cmds::prov_camera_plan,
            provision_cmds::prov_camera_start,
            provision_cmds::prov_capture,
            provision_cmds::prov_code_info,
            provision_cmds::prov_build_plan,
            provision_cmds::prov_build_start,
            provision_cmds::prov_cmake_install,
            provision_cmds::prov_switch_plan,
            provision_cmds::prov_switch_start,
            provision_cmds::prov_restart,
            provision_cmds::prov_cleanup_plan,
            provision_cmds::prov_cleanup_run,
            provision_cmds::prov_owners,
            provision_cmds::prov_owners_fix,
            provision_cmds::prov_config_paths,
            provision_cmds::prov_final_check,
            wizard_list,
            wizard_save,
            wizard_delete,
        ])
        .build(tauri::generate_context!())
        .expect("BASIR Station failed to start");
    app.run(|handle, event| {
        if let tauri::RunEvent::Exit = event {
            let station = handle.state::<AppState>().station.clone();
            tauri::async_runtime::block_on(station.disconnect_all());
            tracing::info!("BASIR Station closed");
        }
    });
}
