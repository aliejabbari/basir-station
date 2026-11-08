//! The probe's JSON document, as typed Rust.
//!
//! Every struct is `#[serde(default)]` so a probe from an older or newer station still
//! parses: a missing field is the default, an unknown field is ignored. Numbers that
//! Python computes as floats are `f64` here, because `5.0` does not parse into an integer.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ProbeReport {
    pub schema: u32,
    pub probe_version: String,
    pub sections: Vec<String>,
    pub deep: bool,
    pub errors: BTreeMap<String, String>,
    pub identity: Option<Identity>,
    pub health: Option<Health>,
    pub services: Option<Services>,
    pub processes: Option<Processes>,
    pub devices: Option<Devices>,
    pub builds: Option<BuildsReport>,
    pub data: Option<DataReport>,
    pub runs: Option<Vec<RunRoot>>,
    pub configs: Option<Vec<ConfigSummary>>,
    pub analysis: Option<Vec<RunAnalysis>>,
    pub coverage: Option<Vec<Coverage>>,
    pub runtime: Option<Runtime>,
    /// What the camera logger is writing now (probe section `logger`, read with `runtime`).
    pub logger: Option<LoggerRuntime>,
    pub logs: Option<Vec<LogTail>>,
    pub files: Option<Vec<crate::actions::FileText>>,
    /// Folder sizes asked for with `--size` (recordings about to be deleted).
    pub sizes: Option<Vec<DirSize>>,
    /// Paths looked at with `--stat` (a recording, map and DEM before a serial-HIL config names them).
    pub stats: Option<Vec<PathStat>>,
    /// Every dataset a serial-HIL config can replay, with the maps and DEMs under each (section `hil_datasets`,
    /// what BASIR Station HIL offers).
    pub hil_datasets: Option<HilDatasets>,
    pub elapsed_ms: u64,
    pub truncated: bool,
}

impl ProbeReport {
    pub fn parse(json: &[u8]) -> Result<Self, serde_json::Error> {
        serde_json::from_slice(json)
    }

    pub fn unit(&self, name: &str) -> Option<&Unit> {
        self.services.as_ref()?.units.iter().find(|u| u.name.as_deref() == Some(name))
    }

    pub fn builds(&self) -> &[Build] {
        self.builds.as_ref().map(|b| b.builds.as_slice()).unwrap_or(&[])
    }

    pub fn build(&self, name: &str) -> Option<&Build> {
        self.builds().iter().find(|b| b.name == name)
    }
}

// ─────────────────────────────── identity ───────────────────────────────

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Identity {
    pub hostname: Option<String>,
    pub serial: Option<String>,
    pub model: Option<String>,
    pub l4t: Option<String>,
    pub l4t_raw: Option<String>,
    pub os: Option<String>,
    pub kernel: Option<String>,
    pub arch: Option<String>,
    pub user: Option<String>,
    pub home: Option<String>,
    pub groups: Vec<String>,
    pub homes: Vec<String>,
    pub uptime_s: Option<f64>,
    pub boot_id: Option<String>,
    pub machine_id: Option<String>,
    pub time_unix: Option<f64>,
    pub timezone: Option<String>,
    pub ntp_synced: bool,
    pub rtc: Rtc,
    pub interfaces: Vec<NetIf>,
    pub python: Option<String>,
    pub software: Software,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Rtc {
    pub present: bool,
    pub name: Option<String>,
    pub since_epoch: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NetIf {
    pub name: String,
    pub mac: Option<String>,
    pub state: Option<String>,
    pub speed_mbps: Option<i64>,
    pub carrier: Option<i64>,
    pub ipv4: Vec<String>,
    #[serde(rename = "virtual")]
    pub is_virtual: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Software {
    pub tensorrt: Vec<String>,
    pub cudnn: Vec<String>,
    pub opencv: Vec<String>,
    pub gstreamer: Vec<String>,
    pub gdal: Vec<String>,
    pub cuda: Vec<String>,
    pub cuda_default: Option<String>,
    pub nvargus: bool,
}

// ──────────────────────────────── health ────────────────────────────────

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Health {
    pub loadavg: Option<Vec<f64>>,
    pub tasks: Option<String>,
    pub cpu_jiffies: Vec<CpuJiffies>,
    pub cpu_count: u32,
    pub mem_kb: BTreeMap<String, u64>,
    pub thermal: Vec<Thermal>,
    pub gpu: Gpu,
    pub cpu_freq_khz: Vec<u64>,
    pub cpu_max_freq_khz: Option<u64>,
    pub power_mode: PowerMode,
    pub rails: Vec<Rail>,
    pub fan: Fan,
    pub oc_events: BTreeMap<String, Option<i64>>,
    pub disks: Vec<Disk>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CpuJiffies {
    pub name: String,
    pub total: u64,
    pub idle: u64,
    pub iowait: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Thermal {
    pub zone: Option<String>,
    pub temp_c: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Gpu {
    pub load_pct: Option<f64>,
    pub devfreq: Option<String>,
    pub freq_hz: Option<u64>,
    pub max_freq_hz: Option<u64>,
    pub min_freq_hz: Option<u64>,
    pub governor: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PowerMode {
    pub id: Option<i64>,
    pub name: Option<String>,
    pub fan_mode: Option<String>,
    pub default_id: Option<i64>,
    pub default_name: Option<String>,
    pub modes: Vec<PowerModeEntry>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PowerModeEntry {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Rail {
    pub label: String,
    pub mv: Option<f64>,
    pub ma: Option<f64>,
    pub mw: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Fan {
    pub pwm: Option<i64>,
    pub rpm: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Disk {
    pub mount: String,
    pub device: String,
    pub fstype: String,
    pub kind: String,
    pub readonly: bool,
    pub total: u64,
    pub free: u64,
    pub avail: u64,
    pub inodes_total: u64,
    pub inodes_avail: u64,
}

// ─────────────────────────────── services ───────────────────────────────

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Services {
    pub units: Vec<Unit>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Unit {
    pub name: Option<String>,
    pub description: Option<String>,
    pub load: Option<String>,
    pub active: Option<String>,
    pub sub: Option<String>,
    pub enabled: Option<String>,
    pub main_pid: i64,
    pub restarts: i64,
    pub result: Option<String>,
    pub restart_policy: Option<String>,
    pub fragment: Option<String>,
    pub dropins: Vec<String>,
    pub workdir: Option<String>,
    pub exec: Vec<String>,
    pub user: Option<String>,
    pub active_enter_mono_us: u64,
    pub inactive_enter_mono_us: u64,
    pub exec_main_start_mono_us: u64,
    pub exec_main_status: i64,
    pub stdout: Option<String>,
    pub stderr: Option<String>,
}

impl Unit {
    pub fn installed(&self) -> bool {
        self.load.as_deref() == Some("loaded")
    }
    pub fn is_active(&self) -> bool {
        self.active.as_deref() == Some("active")
    }
    pub fn is_enabled(&self) -> bool {
        matches!(self.enabled.as_deref(), Some("enabled") | Some("enabled-runtime") | Some("static"))
    }
}

// ────────────────────────────── processes ───────────────────────────────

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Processes {
    pub total: u32,
    pub watched: Vec<Proc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Proc {
    pub pid: i64,
    pub ppid: i64,
    pub comm: String,
    pub state: String,
    pub cmdline: String,
    pub exe: Option<String>,
    pub exe_deleted: bool,
    pub cwd: Option<String>,
    pub uid: Option<i64>,
    pub user: Option<String>,
    pub start_s: f64,
    pub cpu_s: f64,
    pub threads: i64,
    pub rss_kb: Option<u64>,
    pub fd_readable: bool,
    pub devices: Vec<String>,
}

// ─────────────────────────────── devices ────────────────────────────────

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Devices {
    pub serial: Vec<SerialDev>,
    pub serial_by_id: Vec<DevLink>,
    pub video: Vec<VideoDev>,
    pub video_by_id: Vec<DevLink>,
    pub usb: Vec<UsbDev>,
    /// Login prompts on serial lines.
    pub gettys: Vec<Getty>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Getty {
    pub tty: String,
    pub unit: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SerialDev {
    pub path: String,
    pub readable: bool,
    pub writable: bool,
    pub mode: Option<String>,
    /// The UART controller behind it (3100000.serial …).
    pub controller: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DevLink {
    pub link: String,
    pub target: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoDev {
    pub path: String,
    pub name: Option<String>,
    pub exists: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UsbDev {
    pub port: String,
    pub id: String,
    pub product: Option<String>,
    pub manufacturer: Option<String>,
    pub speed_mbps: Option<f64>,
}

// ──────────────────────────────── builds ────────────────────────────────

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BuildsReport {
    pub moj_dirs: Vec<String>,
    pub builds: Vec<Build>,
    pub agent_release: Option<Value>,
    pub history: BTreeMap<String, Vec<String>>,
    pub active_configs: Vec<String>,
    /// What Station set aside from the config folders: `<moj>/.config_archive/<name>/`.
    pub config_archives: Vec<ConfigArchive>,
}

/// A folder of `<moj>/.config_archive`: configs, copies and folders set aside from a build's `config/`
/// (`<build>_<time>`), or the copies Station keeps before each config edit (`<build>_backups`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ConfigArchive {
    pub path: String,
    pub name: String,
    /// The names it holds (the first 400).
    pub entries: Vec<String>,
    pub count: u64,
    pub truncated: bool,
    pub mtime: Option<i64>,
}

/// A folder inside a build's `config/` (a `.deleted_<time>` folder, or one made by hand).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ConfigDir {
    pub name: String,
    pub entries: u64,
}

/// Whether a path is on the board (`--stat`): a file with its size, a folder with its entries.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PathStat {
    pub path: String,
    pub exists: bool,
    /// `file`, `dir` or `other`
    pub kind: Option<String>,
    pub size: Option<u64>,
    pub entries: Option<u64>,
    pub mtime: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Build {
    pub name: String,
    pub path: String,
    pub is_link: bool,
    pub link_target: Option<String>,
    pub real: Option<String>,
    pub alias_of: Option<String>,
    pub truncated: bool,
    pub commit_from_name: Option<String>,
    pub name_suffix: Option<String>,
    pub mtime: Option<i64>,
    pub deployed_commit: Option<String>,
    pub release: Option<Value>,
    pub release_error: Option<String>,
    pub manifest: Option<BTreeMap<String, String>>,
    pub git: Option<GitInfo>,
    pub has_source: bool,
    pub tools: BTreeMap<String, bool>,
    pub run_script: Option<RunScript>,
    pub binaries: Vec<Binary>,
    pub flags: BTreeMap<String, Vec<String>>,
    pub cmake: Option<BTreeMap<String, String>>,
    pub configs: Vec<ConfigSummary>,
    pub config_backups: Vec<String>,
    pub config_dirs: Vec<ConfigDir>,
}

impl Build {
    /// The commit this directory holds, most trustworthy source first.
    pub fn commit(&self) -> Option<String> {
        let from_release = self
            .release
            .as_ref()
            .and_then(|r| r.get("commit"))
            .and_then(|c| c.as_str())
            .map(|s| s.to_string());
        self.git
            .as_ref()
            .and_then(|g| g.commit.clone())
            .or(from_release)
            .or_else(|| self.deployed_commit.clone())
            .or_else(|| self.commit_from_name.clone())
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty())
    }

    /// The binary the run script starts (build/basir unless the script says otherwise).
    pub fn main_binary(&self) -> Option<&Binary> {
        if let Some(rs) = &self.run_script {
            if let Some(bin) = rs.vars.get("BINARY") {
                if let Some(b) = self.binaries.iter().find(|b| bin.ends_with(&b.rel)) {
                    return Some(b);
                }
            }
        }
        self.binaries.iter().find(|b| b.rel == "build/basir").or(self.binaries.first())
    }

    pub fn config(&self, path: &str) -> Option<&ConfigSummary> {
        self.configs.iter().find(|c| c.path == path)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GitInfo {
    #[serde(rename = "ref")]
    pub reference: Option<String>,
    pub commit: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RunScript {
    pub path: String,
    pub vars: BTreeMap<String, String>,
    pub exec: Option<String>,
    pub no_viz: Option<bool>,
    pub quiet: Option<bool>,
    pub async_viz: Option<bool>,
    pub mem_log: Option<bool>,
    pub ld_paths: Vec<String>,
    pub mtime: Option<i64>,
    pub executable: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Binary {
    pub rel: String,
    pub size: u64,
    pub mtime: i64,
    pub exec: bool,
    pub cfg_keys: Vec<String>,
    pub matcher_keys: Vec<String>,
    pub classes: Vec<String>,
    pub libs: Vec<String>,
    pub sha256: Option<String>,
    pub ldd: Option<Ldd>,
    pub scan_error: Option<String>,
}

impl Binary {
    /// Was this binary scanned (deep probe)? Without a scan its keys and classes are unknown.
    pub fn scanned(&self) -> bool {
        self.sha256.is_some() || !self.cfg_keys.is_empty() || !self.classes.is_empty()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Ldd {
    pub missing: Vec<String>,
    pub ok: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ConfigSummary {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub mtime: Option<i64>,
    pub md5: Option<String>,
    pub label: Option<String>,
    pub sections: Vec<String>,
    pub n_keys: u32,
    pub duplicates: Vec<String>,
    pub includes: Vec<String>,
    pub missing_inputs: u32,
    pub missing_examples: Vec<String>,
    pub matcher_types: Vec<String>,
    /// The live camera is on in it (a flight config).
    pub camera: bool,
    /// The recording a dataset config replays.
    pub data_file: Option<String>,
    /// The principal point it sets (`map.lens_cx`, `map.lens_cy`): the camera it was calibrated for.
    pub lens: Option<Vec<Option<f64>>>,
    /// The role its own comments give it (`serial_hil`, `flight`; see `configs`), and for a serial-HIL config
    /// Station made, the flight config it was made from.
    pub role: Option<String>,
    pub made_from: Option<String>,
    pub text: Option<String>,
    pub kv: Option<BTreeMap<String, String>>,
    pub paths: Option<Vec<CfgPath>>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CfgPath {
    pub key: String,
    pub value: String,
    pub path: String,
    pub kind: String,
    pub exists: bool,
    pub parent_exists: Option<bool>,
}

// ───────────────────────────────── data ─────────────────────────────────

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DataReport {
    pub moj: Vec<MojDir>,
    pub tiles: Vec<TilesInfo>,
    pub dem: Vec<DemInfo>,
    pub datasets: Vec<DatasetInfo>,
    pub models: Vec<ModelInfo>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MojDir {
    pub path: String,
    pub entries: Vec<MojEntry>,
    pub engines: Vec<EngineFile>,
    pub runtime_libs: Vec<String>,
    pub libs: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MojEntry {
    pub name: String,
    pub dir: bool,
    pub link: bool,
    pub target: Option<String>,
    pub size: Option<u64>,
    pub mtime: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineFile {
    pub path: String,
    pub size: Option<u64>,
    pub mtime: Option<i64>,
    pub md5: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TilesInfo {
    pub root: String,
    pub exists: bool,
    pub zooms: BTreeMap<String, ZoomInfo>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ZoomInfo {
    pub columns: u64,
    pub x_min: Option<i64>,
    pub x_max: Option<i64>,
    pub sample: Option<String>,
    pub format: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DemInfo {
    pub path: String,
    pub exists: bool,
    pub size: Option<u64>,
    pub hdr_exists: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DatasetInfo {
    pub file: String,
    pub exists: bool,
    pub size: Option<u64>,
    pub images_dir: Option<String>,
    pub images_exist: Option<bool>,
    pub images: Option<u64>,
    pub gps_track: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelInfo {
    pub key: String,
    pub path: String,
    pub exists: bool,
    pub size: Option<u64>,
}

// ───────────────────────────────── runs ─────────────────────────────────

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RunRoot {
    pub root: String,
    pub kind: String,
    pub exists: bool,
    pub runs: Vec<RunEntry>,
    pub empty: u32,
    pub truncated: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RunEntry {
    pub name: String,
    pub path: String,
    pub mtime: Option<i64>,
    /// `basir` (a run_outputs folder) or `logger` (a camera-logger session)
    pub kind: String,
    /// The key files of the folder and their sizes (a logger session is not listed file by file).
    pub files: BTreeMap<String, u64>,
    pub dirs: BTreeMap<String, Option<u64>>,
    /// Saved camera images: `frames/` of a run, the `frame_*.jpg` of a logger session.
    pub images: u64,
    /// Thermal camera frames of a logger session (`ir/`, logger 2.0).
    pub ir_images: u64,
}

impl ConfigSummary {
    /// The live camera is on: BASIR takes its frames from the camera and never reads `[data]`.
    pub fn camera_mode(&self) -> bool {
        match &self.kv {
            Some(kv) => kv.get("hil_camera_serial.enabled").map(|v| crate::cfg::truthy(v)).unwrap_or(false),
            None => self.camera,
        }
    }

    /// The input files it names that are not on the board, which BASIR needs in this config's mode: with the
    /// live camera on, the recording in `[data]` is not one of them. Returns the count and up to a few paths.
    pub fn missing_required(&self) -> (usize, Vec<String>) {
        let camera = self.camera_mode();
        match &self.paths {
            Some(paths) => {
                let v: Vec<String> = paths.iter().filter(|p| p.kind == "input" && !p.exists && !(camera && p.key.starts_with("data."))).map(|p| p.path.clone()).collect();
                (v.len(), v)
            }
            None => {
                // a summary only (an older probe counted [data] in camera mode): leave out the recording's paths
                let data = self.data_file.as_deref().unwrap_or("");
                let rec = data.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
                let skip = |p: &str| camera && !data.is_empty() && (p == data || p == rec || p.starts_with(&format!("{rec}/")));
                let dropped = self.missing_examples.iter().filter(|p| skip(p)).count();
                let v: Vec<String> = self.missing_examples.iter().filter(|p| !skip(p)).cloned().collect();
                ((self.missing_inputs as usize).saturating_sub(dropped), v)
            }
        }
    }

    /// The recording's paths that are missing but not read (the live camera is on): an information only.
    pub fn unused_missing(&self) -> Vec<String> {
        if !self.camera_mode() {
            return vec![];
        }
        self.paths.iter().flatten().filter(|p| (p.kind == "unused" || p.key.starts_with("data.")) && p.kind != "disabled" && !p.exists).map(|p| p.path.clone()).collect()
    }
}

impl RunEntry {
    pub fn total_file_bytes(&self) -> u64 {
        self.files.values().sum()
    }
    /// A run whose frame log holds only its header never paired a MOHAJER packet.
    pub fn got_mohajer_data(&self) -> bool {
        self.files.get("frames_log.tsv").map(|s| *s >= 400).unwrap_or(false)
            || self.files.get("timestamps.txt").map(|s| *s >= 400).unwrap_or(false)
            || self.files.keys().any(|f| f.ends_with(".tsv") && !f.ends_with("frames_log.tsv")
                && self.files[f] > 4096)
    }
    /// The order of recording on this board, from the folder name (the clock cannot give it after a
    /// reset): `run_<date>_<time>_<counter>` and `<counter>_<date>_<time>` carry a counter; an older
    /// `run_<date>_<time>` has only its date and time, which sort among themselves.
    pub fn seq(&self) -> u64 {
        let parts: Vec<&str> = self.name.split('_').collect();
        let num = |s: &str| if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) { s.parse::<u64>().ok() } else { None };
        if parts[0] == "run" {
            return match parts.as_slice() {
                ["run", _date, _time, counter] => num(counter).unwrap_or(0),
                ["run", date, time] => num(&format!("{date}{time}")).unwrap_or(0),
                _ => 0,
            };
        }
        num(parts[0]).unwrap_or(0)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FlightWindow {
    /// Seconds from the first row to takeoff and to landing, and how long the flight lasted.
    pub takeoff_s: f64,
    pub landing_s: f64,
    pub flight_s: f64,
    /// `nav` (ground speed and altitude from the navigation fix) or `imu` (airframe vibration: approximate).
    pub basis: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RunAnalysis {
    pub run: String,
    pub path: String,
    /// `basir_run`, `logger_session` or `unknown`
    pub kind: String,
    /// Rows of the frame table (frames_log.tsv / timestamps.txt).
    pub rows: u64,
    pub paired: u64,
    pub images: u64,
    pub ir_images: u64,
    /// Rows that carry a MOHAJER packet (a frame counter above zero).
    pub packet_rows: u64,
    pub serial_rows: Option<u64>,
    /// The MOHAJER frame counters the recording spans: the range MOHAJER has to replay in a HIL.
    pub fc_lo: Option<i64>,
    pub fc_hi: Option<i64>,
    pub nav: u64,
    pub pos_source: Option<String>,
    pub lat_lo: Option<f64>,
    pub lat_hi: Option<f64>,
    pub lon_lo: Option<f64>,
    pub lon_hi: Option<f64>,
    pub alt_lo: Option<f64>,
    pub alt_hi: Option<f64>,
    pub v_max: f64,
    pub t0: Option<f64>,
    pub t1: Option<f64>,
    pub gps: u64,
    pub gps_span_m: f64,
    pub gps_alt_lo: Option<f64>,
    pub gps_alt_hi: Option<f64>,
    pub acc_cv: f64,
    pub geo_ok: u64,
    pub tx_valid: u64,
    pub tx_rows: u64,
    pub minutes: f64,
    pub main_tsv: Option<String>,
    /// How much later BASIR's log was written than the frame log: a recording cut short by a full disk.
    pub log_gap_s: Option<f64>,
    pub window: Option<FlightWindow>,
    /// Seconds of airframe vibration, flying or not (an engine run on the ground shakes too).
    pub vibration_s: f64,
    pub evidence: Vec<String>,
    pub flew: bool,
    pub error: Option<String>,
}

/// The map under a recording's track (probe `--coverage`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Coverage {
    pub path: String,
    pub tiles_root: String,
    pub zoom: u32,
    pub has_position: bool,
    pub points: u64,
    pub under: u64,
    pub ring_samples: u64,
    pub ring_complete: u64,
    pub ring_worst_pct: Option<f64>,
    pub dem_path: String,
    pub dem_points: u64,
    pub dem_valid: u64,
    pub dem_box: Option<Vec<f64>>,
    /// The sampled route, [lat, lon] (a few hundred points), to draw and to send the map along.
    pub track: Vec<[f64; 2]>,
    pub error: Option<String>,
}

/// The datasets on a board a serial-HIL config can replay (probe section `hil_datasets`): a frame table with BASIR's
/// `camera_unix` column and its images, and for each the maps and DEMs that hold its track.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct HilDatasets {
    pub datasets: Vec<HilDatasetInfo>,
    /// Tile trees found (the configs' own and those under `<moj>/data/map`).
    pub maps: Vec<HilMapInfo>,
    /// DEM GeoTIFFs found, with their box.
    pub dems: Vec<HilDemInfo>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct HilDatasetInfo {
    /// The frame table (`data.file`).
    pub file: String,
    pub images_dir: String,
    /// `data` (a folder under `<moj>/data`), `config` (a config names it), `logger` (a logger session) or
    /// `basir_run` (a BASIR run a HIL was made from).
    pub kind: String,
    /// The folder the table is in.
    pub name: String,
    pub rows: u64,
    pub images: u64,
    pub t0: Option<f64>,
    pub t1: Option<f64>,
    pub has_position: bool,
    /// `logger`: the table has the `camera_unix` column BASIR's dataset reader takes.
    pub columns: Option<String>,
    /// The session's MOHAJER serial log beside the table, if there is one.
    pub serial_full_file: Option<String>,
    /// [lat_lo, lat_hi, lon_lo, lon_hi] of its track.
    #[serde(rename = "box")]
    pub bbox: Option<Vec<f64>>,
    /// Maps with at least one point of the track under a z18 tile, the most covering first.
    pub maps: Vec<CoverHit>,
    /// DEMs with a value under at least one sampled point, the most covering first.
    pub dems: Vec<CoverHit>,
    /// Why it was not read (`budget`: the probe ran out of time first).
    pub error: Option<String>,
}

/// How much of a track one map (or DEM) holds: `hit` of `points` sampled points.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CoverHit {
    pub path: String,
    pub points: u64,
    pub hit: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct HilMapInfo {
    pub root: String,
    /// A config of the board names it.
    pub named: bool,
    pub zooms: Vec<u32>,
    pub x_min: Option<i64>,
    pub x_max: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct HilDemInfo {
    pub path: String,
    pub named: bool,
    /// [lat_lo, lat_hi, lon_lo, lon_hi]; none: not a GeoTIFF the probe reads.
    #[serde(rename = "box")]
    pub bbox: Option<Vec<f64>>,
}

/// A folder's size as `--size` measures it: what deleting it frees.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DirSize {
    pub path: String,
    pub exists: bool,
    pub bytes: u64,
    pub files: u64,
    pub images: u64,
    /// Seconds since anything in the folder's top two levels was written.
    pub newest_age_s: Option<f64>,
    /// False when the walk stopped early (time budget, an unreadable folder): `bytes` is a lower bound.
    pub complete: bool,
}

/// The camera logger's newest session and how recently each stream was written.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LoggerRuntime {
    pub active: bool,
    pub pid: Option<i64>,
    pub session: Option<String>,
    pub rgb_age_s: Option<f64>,
    pub ir_age_s: Option<f64>,
    pub serial_age_s: Option<f64>,
    pub rgb_bytes: Option<u64>,
    pub ir_bytes: Option<u64>,
    pub serial_bytes: Option<u64>,
}

/// What the running BASIR says it is doing, from its own log.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Runtime {
    pub pid: Option<i64>,
    pub log: Option<String>,
    pub run_dir: Option<String>,
    pub log_age_s: Option<f64>,
    pub config: Option<String>,
    pub mohajer_pkts: Option<u64>,
    pub mohajer_bytes: Option<u64>,
    pub paired: Option<u64>,
    pub frames_loaded: Option<u64>,
    pub errors: u64,
    pub last_error: Option<String>,
    pub frames_saved: Option<u64>,
    /// The autopilot link BASIR's log shows: `mohajer` or `poori` (`mohajer_pkts` counts its packets).
    pub link: Option<String>,
    /// Packets that failed their CRC (Poori's status line).
    pub crc_fail: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LogTail {
    pub path: String,
    pub size: Option<u64>,
    pub lines: Vec<String>,
    pub error: Option<String>,
}
