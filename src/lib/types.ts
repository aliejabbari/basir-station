// The core's JSON, as TypeScript. Field names stay snake_case, exactly as serde writes them.

export type Severity = "info" | "warn" | "critical";

/** What a warning means for someone about to test: it stops the test, needs a look, or is for diagnosis only. */
export type Tier = "blocker" | "attention" | "info";

export interface Warning {
  code: string;
  severity: Severity;
  tier: Tier;
  category: string;
  subject: string | null;
  params: Record<string, unknown>;
}

export interface Identity {
  hostname: string | null;
  serial: string | null;
  model: string | null;
  l4t: string | null;
  os: string | null;
  kernel: string | null;
  arch: string | null;
  user: string | null;
  home: string | null;
  groups: string[];
  uptime_s: number | null;
  boot_id: string | null;
  time_unix: number | null;
  timezone: string | null;
  ntp_synced: boolean;
  rtc: { present: boolean; name: string | null; since_epoch: number | null };
  interfaces: NetIf[];
  python: string | null;
  software: {
    tensorrt: string[];
    cudnn: string[];
    opencv: string[];
    gstreamer: string[];
    gdal: string[];
    cuda: string[];
    cuda_default: string | null;
    nvargus: boolean;
  };
}

export interface NetIf {
  name: string;
  mac: string | null;
  state: string | null;
  speed_mbps: number | null;
  ipv4: string[];
  virtual: boolean;
}

export interface Disk {
  mount: string;
  device: string;
  fstype: string;
  kind: string;
  readonly: boolean;
  total: number;
  free: number;
  avail: number;
}

export interface Health {
  loadavg: number[] | null;
  cpu_count: number;
  mem_kb: Record<string, number>;
  thermal: { zone: string | null; temp_c: number }[];
  gpu: { load_pct: number | null; freq_hz: number | null; max_freq_hz: number | null };
  cpu_freq_khz: number[];
  cpu_max_freq_khz: number | null;
  power_mode: { id: number | null; name: string | null; default_name: string | null; modes: { id: number; name: string }[] };
  rails: { label: string; mv: number | null; ma: number | null; mw: number | null }[];
  fan: { pwm: number | null; rpm: number | null };
  oc_events: Record<string, number | null>;
  disks: Disk[];
}

export interface Unit {
  name: string | null;
  description: string | null;
  load: string | null;
  active: string | null;
  sub: string | null;
  enabled: string | null;
  main_pid: number;
  restarts: number;
  result: string | null;
  workdir: string | null;
  exec: string[];
  user: string | null;
  active_enter_mono_us: number;
  stdout: string | null;
  stderr: string | null;
}

export interface Proc {
  pid: number;
  comm: string;
  cmdline: string;
  exe: string | null;
  exe_deleted: boolean;
  cwd: string | null;
  user: string | null;
  start_s: number;
  cpu_s: number;
  threads: number;
  rss_kb: number | null;
  devices: string[];
}

export interface RunScript {
  path: string;
  vars: Record<string, string>;
  exec: string | null;
  no_viz: boolean | null;
  quiet: boolean | null;
  ld_paths: string[];
  mtime: number | null;
  executable: boolean;
}

export interface Binary {
  rel: string;
  size: number;
  mtime: number;
  exec: boolean;
  cfg_keys: string[];
  matcher_keys: string[];
  classes: string[];
  libs: string[];
  sha256: string | null;
  ldd: { missing: string[]; ok: boolean } | null;
}

export interface CfgPath {
  key: string;
  value: string;
  path: string;
  kind: "input" | "output" | "device" | "runtime" | "disabled" | string;
  exists: boolean;
  parent_exists: boolean | null;
}

export interface ConfigSummary {
  name: string;
  path: string;
  size: number;
  mtime: number | null;
  md5: string | null;
  label: string | null;
  sections: string[];
  n_keys: number;
  duplicates: string[];
  includes: string[];
  missing_inputs: number;
  missing_examples: string[];
  matcher_types: string[];
  /** The live camera is on in it: a flight config. */
  camera: boolean;
  /** The recording a dataset config replays. */
  data_file: string | null;
  /** Principal point it sets: the camera it was calibrated for. */
  lens: (number | null)[] | null;
  /** The role its own comments give it, and the flight config a Station-made serial-HIL config came from. */
  role?: "serial_hil" | "flight" | null;
  made_from?: string | null;
  text: string | null;
  kv: Record<string, string> | null;
  paths: CfgPath[] | null;
  error: string | null;
}

export interface Build {
  name: string;
  path: string;
  is_link: boolean;
  link_target: string | null;
  real: string | null;
  alias_of: string | null;
  truncated: boolean;
  commit_from_name: string | null;
  name_suffix: string | null;
  mtime: number | null;
  deployed_commit: string | null;
  release: Record<string, unknown> | null;
  git: { ref: string | null; commit: string | null } | null;
  has_source: boolean;
  run_script: RunScript | null;
  binaries: Binary[];
  flags: Record<string, string[]>;
  cmake: Record<string, string> | null;
  configs: ConfigSummary[];
  config_backups: string[];
  /** Folders inside config/ (`.deleted_<time>` and the like). */
  config_dirs?: { name: string; entries: number }[];
}

export interface RunEntry {
  name: string;
  path: string;
  mtime: number | null;
  /** basir (a run_outputs folder) or logger (a camera-logger session) */
  kind: string;
  files: Record<string, number>;
  dirs: Record<string, number | null>;
  /** Saved camera images. */
  images: number;
  /** Thermal camera frames of a logger session (ir/). */
  ir_images?: number;
}

export interface RunRoot {
  root: string;
  kind: string;
  exists: boolean;
  runs: RunEntry[];
  empty: number;
  truncated: boolean;
}

export interface FlightWindow {
  takeoff_s: number;
  landing_s: number;
  flight_s: number;
  /** nav: from the navigation fix; imu: approximate, from airframe vibration */
  basis: "nav" | "imu" | string;
}

export interface RunAnalysis {
  run: string;
  path: string;
  kind: "basir_run" | "logger_session" | "unknown" | string;
  rows: number;
  images: number;
  ir_images: number;
  packet_rows: number;
  serial_rows: number | null;
  fc_lo: number | null;
  fc_hi: number | null;
  nav: number;
  pos_source: string | null;
  lat_lo: number | null;
  lat_hi: number | null;
  lon_lo: number | null;
  lon_hi: number | null;
  alt_lo: number | null;
  alt_hi: number | null;
  v_max: number;
  t0: number | null;
  t1: number | null;
  minutes: number;
  log_gap_s: number | null;
  window: FlightWindow | null;
  vibration_s: number;
  evidence: string[];
  flew: boolean;
  error: string | null;
}

export type Quality = "complete" | "missing_images" | "images_only" | "empty" | "unknown";
export type PositionState = "yes" | "partial" | "none" | "unknown";

export interface VerdictNote {
  code: string;
  params: Record<string, unknown>;
}

export interface Verdict {
  analyzed: boolean;
  flew: boolean | null;
  quality: Quality;
  usable: number;
  hil_ready: boolean;
  position: PositionState;
  notes: VerdictNote[];
  score: number;
}

export interface RecordingView {
  entry: RunEntry;
  analysis: RunAnalysis | null;
  verdict: Verdict;
  recommended: boolean;
}

export interface RecordingRoot {
  root: string;
  kind: string;
  empty: number;
  truncated: boolean;
  items: RecordingView[];
}

export interface Coverage {
  path: string;
  tiles_root: string;
  zoom: number;
  has_position: boolean;
  points: number;
  under: number;
  ring_samples: number;
  ring_complete: number;
  ring_worst_pct: number | null;
  dem_path: string;
  dem_points: number;
  dem_valid: number;
  dem_box: number[] | null;
  /** The sampled route, [lat, lon]. */
  track: [number, number][];
  error: string | null;
}

export interface BaseCandidate {
  path: string;
  name: string;
  label: string | null;
  camera: boolean;
}

export interface HilPreflight {
  service_build: string | null;
  default_base: string | null;
  label: string | null;
  candidates: BaseCandidate[];
  config_names: string[];
  tiles_root: string | null;
  dem_path: string | null;
  coverage: Coverage | null;
}

export type CheckState = "ok" | "unknown" | "warn" | "fail";

export interface Check {
  id: string;
  state: CheckState;
  params: Record<string, unknown>;
}

export interface HilVerification {
  ok: boolean;
  checks: Check[];
}

export type Overall = "ready" | "attention" | "blocked" | "unknown";

export interface Readiness {
  state: Overall;
  checks: Check[];
}

export interface LogTail {
  path: string;
  size: number | null;
  lines: string[];
  error: string | null;
}

export interface ProbeReport {
  schema: number;
  probe_version: string;
  errors: Record<string, string>;
  identity: Identity | null;
  health: Health | null;
  services: { units: Unit[] } | null;
  processes: { total: number; watched: Proc[] } | null;
  devices: {
    serial: { path: string; readable: boolean; writable: boolean }[];
    video: { path: string; name: string | null; exists: boolean }[];
    usb: { port: string; id: string; product: string | null; manufacturer: string | null }[];
  } | null;
  builds: {
    moj_dirs: string[];
    builds: Build[];
    agent_release: Record<string, unknown> | null;
    history: Record<string, string[]>;
    active_configs: string[];
    config_archives?: ConfigArchive[];
  } | null;
  data: {
    tiles: { root: string; exists: boolean; zooms: Record<string, { columns: number; format: string | null }> }[];
    dem: { path: string; exists: boolean; size: number | null }[];
    datasets: { file: string; exists: boolean; images: number | null; gps_track: boolean }[];
    models: { key: string; path: string; exists: boolean; size: number | null }[];
    moj: { path: string; engines: { path: string; size: number | null; md5: string | null }[] }[];
  } | null;
  runs: RunRoot[] | null;
  configs: ConfigSummary[] | null;
  analysis: RunAnalysis[] | null;
  runtime: {
    pid: number | null;
    log: string | null;
    run_dir: string | null;
    log_age_s: number | null;
    config: string | null;
    mohajer_pkts: number | null;
    paired: number | null;
    frames_loaded: number | null;
    errors: number;
    last_error: string | null;
  } | null;
  logs: LogTail[] | null;
  stats?: PathStat[] | null;
  coverage?: Coverage[] | null;
  /** What the camera logger writes now (its newest session). */
  logger?: { active: boolean; session: string | null } | null;
  elapsed_ms: number;
  truncated: boolean;
}

export interface ActiveBuild {
  unit_dir: string | null;
  unit_build: string | null;
  via_symlink: string | null;
  running_build: string | null;
  running_pid: number | null;
  running_exe: string | null;
  running_exe_deleted: boolean;
  running_config: string | null;
  config_path: string | null;
  config_real: string | null;
  config_name: string | null;
  config_label: string | null;
}

export interface HealthView {
  cpu_pct: number | null;
  cpu_cores_pct: number[];
  iowait_pct: number | null;
  mem_used_pct: number | null;
  mem_avail_mb: number | null;
  swap_used_pct: number | null;
  max_temp_c: number | null;
  hottest_zone: string | null;
  power_w: number | null;
  gpu_load_pct: number | null;
  gpu_freq_mhz: number | null;
  root_disk: { mount: string; kind: string; total: number; avail: number; used_pct: number } | null;
}

export interface FeatureRow {
  id: string;
  group: "matcher" | "stage" | "io" | "fix" | "runtime";
  values: (boolean | null)[];
  differs: boolean;
}

export interface Comparison {
  builds: string[];
  commits: (string | null)[];
  opencv: (string | null)[];
  features: FeatureRow[];
  key_differences: { key: string; present: boolean[] }[];
  keys_common: number;
}

export interface Snapshot {
  at_unix: number;
  report: ProbeReport;
  health: HealthView;
  active: ActiveBuild | null;
  warnings: Warning[];
  worst: Severity | null;
  readiness: Readiness;
  clock_skew_s: number | null;
  /** hil (BASIR), logger (camera logger only) or none */
  mode: "hil" | "logger" | "none";
  comparison: Comparison | null;
  /** The board's two configs (flight, serial HIL), how far apart they are, and what else the config folders hold. */
  configs: ConfigsView;
}

// ── the board's two configs (station-core `configs`)

export interface ConfigArchive {
  path: string;
  name: string;
  entries: string[];
  count: number;
  truncated: boolean;
  mtime: number | null;
}

export interface PathStat {
  path: string;
  exists: boolean;
  kind: "file" | "dir" | "other" | null;
  size: number | null;
  entries: number | null;
  mtime: number | null;
}

export type ConfigRole = "flight" | "serial_hil";
export type FoundBy = "run_script" | "made_from" | "name" | "marker" | "label";

export interface ConfigCard {
  role: ConfigRole;
  path: string;
  name: string;
  build: string;
  by: FoundBy;
  active: boolean;
  protocol: "poori" | "mohajer" | null;
  camera: boolean;
  data_file: string | null;
  images_dir: string | null;
  tiles_root: string | null;
  dem_path: string | null;
  label: string | null;
  calibrated: string | null;
  lens: [number, number] | null;
  missing: number;
  md5: string | null;
  mtime: number | null;
  read: boolean;
}

export interface CfgKeyDiff {
  key: string;
  flight: string | null;
  hil: string | null;
}

export interface ConfigExtra {
  build: string;
  path: string;
  name: string;
  kind: "config" | "backup" | "folder";
  entries: number | null;
}

export interface ArchiveView {
  path: string;
  name: string;
  build: string | null;
  kind: "set_aside" | "backups";
  count: number;
  configs: number;
  entries: string[];
  mtime: number | null;
}

export interface ConfigsView {
  build: string | null;
  flight: ConfigCard | null;
  hil: ConfigCard | null;
  running_other: string | null;
  sync: { differ: CfgKeyDiff[]; hil_camera_on: boolean } | null;
  extras: ConfigExtra[];
  archives: ArchiveView[];
  tidy: boolean;
}

/** A serial-HIL config's data source as asked about (`serialHilCheck`); what is left out stays as it is. */
export interface HilSource {
  recording?: string | null;
  data_file?: string | null;
  images_dir?: string | null;
  tiles_root?: string | null;
  dem_path?: string | null;
}

export interface HilCheck {
  stats: PathStat[];
  coverage: Coverage | null;
}

export interface DataSource {
  data_file: string;
  images_dir: string;
  tiles_root: string;
  dem_path: string;
  format?: string | null;
  min_frame_index?: string | null;
}

export interface Compatibility {
  unknown_keys: string[];
  unknown_sections: string[];
  defaulted_keys: string[];
}

export interface CfgDiff {
  changed: [string, string, string][];
  added: [string, string][];
  removed: [string, string][];
}

export type AuthKind = "password" | "key" | "agent";

export interface Profile {
  id: string;
  name: string;
  host: string;
  port: number;
  user: string;
  auth: AuthKind;
  key_path: string | null;
  password_saved?: boolean;
  expected_serial: string | null;
  notes: string;
  created_unix: number;
  last_serial: string | null;
  last_hostname: string | null;
  last_seen_unix: number | null;
}

export interface ProfileView {
  profile: Profile;
  has_password: boolean;
  demo: boolean;
}

export interface KnownBoard {
  serial: string;
  hostname: string | null;
  model: string | null;
  fingerprints: string[];
  first_seen_unix: number;
  last_seen_unix: number;
  last_address: string | null;
  label: string | null;
}

export interface LocalNet {
  iface: string;
  addr: string;
  prefix: number;
}

export interface Found {
  ip: string;
  port: number;
  /** The SSH identification line: an SSH server, never proof of a board. */
  banner: string | null;
  rtt_ms: number;
  /** The interface it was reached through. */
  via: string;
  known_serial?: string | null;
  known_hostname?: string | null;
}

/** A board search's answer: an SSH server, named only when that is certain. */
export interface BoardFound extends Found {
  fingerprint: string | null;
  /** login (its serial, read by a key login) or host_key (the current key of one board opened here); null: not known. */
  known_by: "host_key" | "login" | null;
  /** Its host key is the current key of several known boards: the key cannot tell which. */
  shared_key: boolean;
  /** The saved board it is (by serial). */
  profile_id: string | null;
  identity: { user: string; auth: string; key_path: string | null; hostname: string | null; serial: string | null; model: string | null } | null;
  /** Confirmed: a board opened here, or a key login that read a Jetson's device tree. */
  jetson: boolean;
}

/** Where a saved board is after a search. */
export interface SavedPresence {
  profile_id: string;
  state: "here" | "other_board" | "unknown_device" | "unconfirmed" | "shared_key" | "absent" | "not_searched";
  other_serial: string | null;
  other_hostname: string | null;
  other_profile_id: string | null;
  /** Where it answered, when not at its own address. */
  seen_at: string | null;
}

/** An interface of this computer, judged: only wired Ethernet is used for boards. */
export interface NetIface {
  name: string;
  addrs: string[];
  wired: boolean;
  why_not: string | null;
}

/** The wired Ethernet links on 10.0.0.0/24 (the only ones a search uses) and every interface, judged. */
export interface BoardNet {
  links: LocalNet[];
  ifaces: NetIface[];
}

export interface BoardScan extends BoardNet {
  found: BoardFound[];
  saved: SavedPresence[];
  /** False: no wired Ethernet port on 10.0.0.x, nothing was searched. */
  searched: boolean;
}

/** What deleting a recording frees (`--size` on the board). */
export interface DirSize {
  path: string;
  exists: boolean;
  bytes: number;
  files: number;
  images: number;
  newest_age_s: number | null;
  /** False when the walk stopped early: bytes is a lower bound. */
  complete: boolean;
}

export type KeyVerdict =
  | { kind: "new_board" }
  | { kind: "known" }
  | { kind: "changed"; previous: string }
  | { kind: "no_serial" };

export type SlotVerdict =
  | { kind: "first" }
  | { kind: "same" }
  | { kind: "swapped"; previous_serial: string; previous_hostname: string | null };

export interface Observation {
  key: KeyVerdict;
  slot: SlotVerdict;
  pin_mismatch: string | null;
}

export interface HostKey {
  algorithm: string;
  fingerprint: string;
  openssh: string;
}

export interface ConnectResult {
  board_key: string;
  host_key: HostKey | null;
  observation: Observation | null;
  snapshot: Snapshot;
}

export interface ErrorInfo {
  code: string;
  message: string;
}

export interface AppInfo {
  version: string;
  probe_version: string;
  platform: string;
  data_dir: string;
  log_dir: string;
  demo_only: boolean;
  /** Demo boards are listed (a tour or screenshots). */
  demo: boolean;
  tour?: boolean;
  tour_map?: string | null;
  tour_host?: string | null;
}

export interface LiveView {
  streaming: boolean;
  since_unix: number | null;
  status: Record<string, unknown> | null;
  telemetry: Record<string, unknown> | null;
  status_age_s: number | null;
  telemetry_age_s: number | null;
  mohajer_hz: number | null;
  serial_kbps: number | null;
  invalid_per_s: number | null;
  telemetry_hz: number | null;
  match_ratio: number | null;
  phases: Record<string, number>;
  messages: number;
  error: ErrorInfo | null;
  /** The ground-control picture of the run (station-core `ground::GroundView`). */
  ground: GroundView | null;
}

// ───────────── the ground-control view (station-core `ground`) ─────────────

export type LL = [number, number];
export type Protocol = "mohajer" | "poori";
export type RunSource = "camera" | "dataset" | "offline" | "unknown";
export type BasirState =
  | "no_feed"
  | "stopped"
  | "starting"
  | "waiting_autopilot"
  | "no_camera"
  | "no_frames"
  | "tracking"
  | "searching"
  | "confirming"
  | "lost"
  | "no_fix";
export type MatchStatus = "match" | "feature_only" | "no_match" | "no_data" | "unknown";
export type FixSource = "matcher" | "classical_single" | "classical_filter" | "unknown";
export type TxLog = "none" | "mohajer" | "poori";

export interface RunView {
  dir: string;
  name: string;
  protocol: Protocol;
  source: RunSource;
  matcher?: string | null;
  label?: string | null;
  tx_log: TxLog;
  classical: boolean;
  masih: boolean;
  ui_serial: boolean;
  alive?: boolean | null;
  tiles_root?: string | null;
}

export interface FrameView {
  index: number;
  t: number;
  age_s: number;
  /** Older than the frames' pace explains: shown grey. */
  stale: boolean;
  step_s?: number | null;
  pos: LL;
  agl_m?: number | null;
  alt_m?: number | null;
  roll?: number | null;
  pitch?: number | null;
  yaw?: number | null;
  heading_used?: number | null;
  heading_est?: number | null;
  speed_mps?: number | null;
  course_deg?: number | null;
  footprint?: [LL, LL, LL, LL] | null;
  axis?: LL | null;
  status: MatchStatus;
  matcher?: string | null;
  inliers?: number | null;
  matches?: number | null;
  reproj_px?: number | null;
  reason?: string | null;
  raw?: LL | null;
  est?: LL | null;
  err_m?: number | null;
  t_match_ms?: number | null;
  t_frame_ms?: number | null;
}

export interface SentView {
  pos: LL;
  age_s: number;
  source: FixSource;
  matcher?: string | null;
  inliers?: number | null;
  margin?: number | null;
  mass?: number | null;
  sigma_m?: number | null;
  quality?: number | null;
  input?: LL | null;
  err_m?: number | null;
  frame_index?: number | null;
  current: boolean;
  confirmed: boolean;
}

export interface ClassicalView {
  index: number;
  pos: LL;
  kind: "filter" | "single";
  margin?: number | null;
  mass?: number | null;
  behind_s: number;
}

export interface MasihView {
  state: string;
  age_s: number;
  home?: LL | null;
  reach_m?: number | null;
  cell?: LL | null;
  roi_m?: number | null;
  lap?: number | null;
  since_match_s?: number | null;
}

export interface LinkView {
  protocol: Protocol;
  rx_hz?: number | null;
  rx_from?: "bridge" | "tx_log" | "frames" | null;
  tx_hz?: number | null;
  fix_hz?: number | null;
  crc_errors?: number | null;
  crc_recent?: number | null;
  invalid?: number | null;
  rx_age_s?: number | null;
  tx_age_s?: number | null;
  tx_errors?: number | null;
}

/** [kind, t, lat, lon]: kind 0 input, 1 match (corrected), 2 sent fix, 3 classical fix, 4 a break in the input line. */
export type TrailPt = [number, number, number, number];

export interface ReplayView {
  t: number;
  t0: number;
  t1: number;
  playing: boolean;
  speed: number;
  frames: number;
  /** [time, kind]: 1 matcher fix, 3 classical fix, 0 none; sent with a view that resets. */
  marks: [number, number][];
}

export interface FeedView {
  connected: boolean;
  bridge: boolean;
  error?: string | null;
  /** What the board's feed cannot follow (BASIR under another user, no results file yet). */
  warning?: string | null;
  data_age_s?: number | null;
  delay_s: number;
  log?: string[];
}

export interface GroundView {
  seq: number;
  run?: RunView | null;
  state: BasirState;
  frame?: FrameView | null;
  sent?: SentView | null;
  classical?: ClassicalView | null;
  masih?: MasihView | null;
  link: LinkView;
  trail?: TrailPt[];
  reset: boolean;
  replay?: ReplayView | null;
  live_input?: { pos: LL; age_s: number; yaw?: number | null } | null;
  feed: FeedView;
}

export interface ReplayInfo {
  id: string;
  name: string;
  dir: string;
  t0: number;
  t1: number;
  frames: number;
  sent: number;
  protocol: Protocol;
}

export type ReplaySource = { kind: "local"; path: string } | { kind: "board"; board_key: string; dir: string };
export type ReplayCmd = { op: "play" } | { op: "pause" } | { op: "speed"; x: number } | { op: "seek"; t: number };

export interface DownloadProgress {
  id: string;
  state: "listing" | "copying" | "verifying" | "done" | "cancelled" | "failed";
  files_total: number;
  files_done: number;
  files_skipped: number;
  bytes_total: number;
  bytes_done: number;
  current: string | null;
  rate_bps: number;
  eta_s: number | null;
  dest: string;
  error: string | null;
  verify_done: number;
  verify_total: number;
  verified: boolean | null;
  mismatches: string[];
}

export type CopyPreset = "all" | "no_images" | "mohajer";

export interface KeyChange {
  key: string;
  value: string;
}

// ───────────── the settings form of a config (station-core cfg_settings) ─────────────

export type SettingsGroup = "link" | "camera" | "map" | "matching" | "recording";
export type PathWhat = "tiles" | "dem" | "engine" | "dataset" | "dir" | "serial";
export type CheckLevel = "info" | "warn" | "crit";

export interface SettingsCheck {
  code: string;
  level: CheckLevel;
  keys: string[];
  params: Record<string, unknown>;
}

export interface SettingOpt {
  value: string;
  label: string | null;
  exists: boolean | null;
  detail: string | null;
  /** Keys that go with this choice (a recording's `data.images_dir`). */
  with: Record<string, string>;
}

export type SettingKind =
  | { type: "bool" }
  | { type: "choice"; options: SettingOpt[] }
  | { type: "int"; min: number; max: number; step: number; unit: string }
  | { type: "float"; min: number; max: number; step: number; unit: string }
  | { type: "path"; what: PathWhat; options: SettingOpt[] }
  /** Not a choice: the board's 40-pin header UART, or null with the reason it is not known. */
  | { type: "header_port"; port: string | null; controller: string | null; reason: string };

/** The autopilot's UART on a board: the 40-pin header's, read from sysfs (setup::header_uart). */
export interface HeaderUart {
  port: string | null;
  controller: string | null;
  family: string | null;
  carriers: string[];
  pins: string | null;
  /** header_uart | unknown_model | controller_absent | no_devices */
  reason: string;
}

export interface Setting {
  id: string;
  key: string;
  group: SettingsGroup;
  params: Record<string, string>;
  kind: SettingKind;
  value: string;
  in_file: boolean;
  default: string;
  disabled: string | null;
  when: { key: string; value: boolean } | null;
  validated: string | null;
}

export interface ConfigSettings {
  config: string;
  build: string | null;
  binary_scanned: boolean;
  active: boolean;
  groups: { id: SettingsGroup; settings: Setting[] }[];
  checks: SettingsCheck[];
  errors: SettingsCheck[];
  changes: KeyChange[];
  header_uart?: HeaderUart;
  /** What a write also changes so the link names the header UART at the protocol's speed. */
  link_fix?: KeyChange[];
  /** This config's role on the board, the serial-HIL config a write of it also goes into, the keys kept apart. */
  role?: ConfigRole | null;
  mirror_to?: string | null;
  data_source_keys?: string[];
  calibration?: { label: string | null; date: string | null; cx: number | null; cy: number | null; fx: number | null; fy: number | null; fov_x: number | null; fov_y: number | null };
}

export type Action =
  | { kind: "service"; unit: string; op: "start" | "stop" | "restart" }
  | { kind: "add_no_viz"; build: string }
  | { kind: "select_config"; build: string; config: string }
  | { kind: "set_config_values"; config: string; changes: KeyChange[]; restart?: boolean; sync?: boolean }
  | { kind: "carry_config"; config: string; to_build: string }
  | { kind: "switch_build"; to_build: string }
  | { kind: "set_clock" }
  | { kind: "disable_legacy_agent" }
  | { kind: "activate"; config: string }
  | { kind: "prepare_hil"; recording: string; name: string; base_config: string | null }
  | { kind: "set_power_mode"; mode: string }
  | { kind: "apply_calibration"; config: string; label: string; calibration: Calibration }
  | { kind: "enable_services" }
  | { kind: "set_mode"; mode: "hil" | "logger" }
  | { kind: "prepare_uart" }
  | { kind: "install_camera_driver"; carrier: CarrierId }
  | { kind: "power"; op: "poweroff" | "reboot" }
  | { kind: "delete_recordings"; paths: string[] }
  | { kind: "delete_configs"; configs: string[] }
  | { kind: "tidy_configs"; builds: string[] }
  | { kind: "restore_configs"; archive: string }
  | { kind: "make_serial_hil"; recording?: string; data_file?: string; images_dir?: string; tiles_root?: string; dem_path?: string; activate: boolean };

export interface DiffLine {
  op: " " | "-" | "+" | "~";
  old: number | null;
  new: number | null;
  text: string;
}

export type PlanStep =
  | { kind: "edit_file"; path: string; md5: string; diff: DiffLine[]; backup_dir?: string }
  | { kind: "copy_file"; src: string; dst: string }
  | { kind: "create_file"; path: string; preview: DiffLine[] }
  | { kind: "make_dataset"; run: string; dst: string }
  | { kind: "switch_link"; link: string; from: string; to: string; history: string }
  | { kind: "sudo"; what: string; command: string }
  | { kind: "install_file"; path: string; md5: string; size: number; mode: string; what: string }
  | { kind: "sudo_edit_file"; path: string; md5: string; diff: DiffLine[] }
  | { kind: "delete_dir"; path: string; root: string; what: string; bytes: number; files: number; images: number; measured: boolean }
  | { kind: "trash_file"; path: string; dst: string }
  | { kind: "archive_move"; path: string; dst: string; what: "config" | "backup" | "folder" }
  | { kind: "remove_empty_dir"; path: string };

export interface PlanNote {
  code: string;
  params: Record<string, unknown>;
}

export interface Plan {
  id: string;
  action: Action;
  serial: string | null;
  hostname: string | null;
  needs_sudo: boolean;
  steps: PlanStep[];
  notes: PlanNote[];
}

export interface ActionOutcome {
  ok: boolean;
  results: { ok: boolean; detail: unknown; error: string | null }[];
  error: string | null;
}

export type ConnState = "idle" | "connecting" | "connected" | "refreshing" | "lost" | "error";

// ───────────────────────────── maps ─────────────────────────────

export type MapSide = { kind: "board"; key: string } | { kind: "local"; path: string };
export type Runs = [number, number][];

export interface ZoomIndex {
  cols: Record<string, Runs>;
  colb: Record<string, number>;
  n: number;
  bytes: number;
  ext: string;
  x0: number;
  x1: number;
  y0: number;
  y1: number;
}

export interface TileIndex {
  root: string;
  ok: boolean;
  error: string;
  zooms: Record<string, ZoomIndex>;
  n: number;
  bytes: number;
  meta: Record<string, unknown> | null;
  meta_error: string;
  /** metadata.json as text (BASIR searches the text). */
  meta_raw?: string | null;
  free: { total: number; free: number } | null;
}

export interface DemSource {
  path: string;
  name: string;
  ok: boolean;
  error: string;
  size: number | null;
  width: number | null;
  height: number | null;
  epsg: number | null;
  /** west, south, east, north */
  bbox: [number, number, number, number] | null;
}

export interface MapFault {
  code: string;
  z?: string | null;
  text?: string | null;
}

export interface Inventory {
  format: number;
  index: TileIndex;
  meta_faults: MapFault[];
  derived_meta: Record<string, unknown> | null;
  dem: DemSource[];
}

export interface MapCopy {
  id: string;
  side: MapSide | null;
  tiles_root: string | null;
  dem_dir: string | null;
  dem_path: string | null;
  min_zoom: number | null;
  max_zoom: number | null;
  default_zoom?: number | null;
  /** `[classical] enabled` and `mosaic_source` of the active config (boards only). */
  classical_enabled?: boolean | null;
  mosaic_source?: string | null;
  /** The active config's path (boards only). */
  config_path?: string | null;
  /** The folder the operator picked, when the tiles were found inside it. */
  picked?: string | null;
  /** Nothing changed since the last scan of this folder. */
  cached?: boolean;
  inventory: Inventory;
  config_faults: MapFault[];
  scan_ms: number;
  error: string | null;
}

export type LatLon = [number, number];

export type Region =
  | { kind: "all" }
  | { kind: "box"; bbox: [number, number, number, number] }
  | { kind: "route"; points: LatLon[]; ring: number }
  /** Rings of [lat, lon]: the outline, then holes (even-odd), grown by `buffer_km`. */
  | { kind: "polygon"; rings: LatLon[][]; buffer_km: number }
  /** Everything within `km` of a path. */
  | { kind: "corridor"; points: LatLon[]; km: number }
  /** The union of its parts. */
  | { kind: "multi"; parts: Region[] };

/** One shape of an area selection (`areas::AreaShape`). */
export type AreaShape =
  | { kind: "polygon"; id: string; name: string; rings: LatLon[][]; buffer_km: number }
  | { kind: "corridor"; id: string; name: string; points: LatLon[]; km: number }
  | { kind: "rect"; id: string; name: string; bbox: [number, number, number, number] };

/** A named selection kept on this computer. */
export interface SavedArea {
  id: string;
  name: string;
  shapes: AreaShape[];
  created_unix: number;
  updated_unix: number;
}

/** What an area file gave. */
export interface ImportedArea {
  format: string;
  name: string;
  shapes: AreaShape[];
  skipped: number;
  notes: string[];
}

/** Tiles of a region at one zoom that no copy holds. */
export interface Holes {
  z: number;
  n: number;
  cols: Record<string, Runs>;
}

/** A folder on this computer being scanned. */
export interface MapScan {
  path: string;
  done: number;
  total: number;
}

export interface ZoomCompare {
  z: number;
  wanted: number | null;
  source: number;
  target: number;
  both: number;
  missing: number;
  missing_bytes: number;
  extra: number;
  nowhere: number | null;
}

export interface MapCopyProgress {
  id: string;
  state: "running" | "done" | "failed" | "cancelled";
  files_total: number;
  files_done: number;
  bytes: number;
  bytes_total: number;
  rate_bps: number;
  eta_s: number | null;
  error: string | null;
  meta: string | null;
  source: string;
  target: string;
  /** copy | meta | verify */
  phase?: string;
  sent?: number;
  verified?: number;
  kept?: number;
  rejected_source?: number;
  rejected_target?: number;
  mismatched?: number;
  lost?: number;
  vanished?: number;
  problems?: FileProblem[];
  verify?: Verification | null;
}

export interface FileProblem {
  rel: string;
  side: "source" | "target";
  reason: string;
}

/** A target checked after a copy, the way BASIR reads it. */
export interface Verification {
  ok: boolean;
  problems: MapFault[];
  warnings: MapFault[];
  zooms: number[];
  meta_minzoom: number | null;
  meta_maxzoom: number | null;
  meta_tilesize: number | null;
  basir_zoom: [number, number] | null;
  basir_default: number | null;
  wanted: number;
  present: number;
  missing: number;
  missing_bad_source: number;
}

/** A route read from a file (mission plan, KML, GPX, CSV). */
export interface Waypoints {
  format: string;
  name: string;
  /** [lat, lon] */
  points: [number, number][];
  skipped: number;
  length_km: number;
  longest_leg_km: number;
  bbox: [number, number, number, number] | null;
  notes: string[];
}

// ───────────────────────────── camera ─────────────────────────────

export interface CameraReady {
  ready: boolean;
  port: number;
  opencv: boolean;
  opencv_error: string | null;
  size: number[];
  fake: unknown;
  session: string | null;
  error: string | null;
  detail: string | null;
  stopped: string[];
  config: string | null;
}

export interface CameraOptions {
  gain?: string | null;
  exposure_us?: string | null;
  fake?: boolean;
}

export interface FocusRegion {
  name: "centre" | "tl" | "tr" | "bl" | "br";
  rect: [number, number, number, number];
  score: number;
  peak: number;
  pct: number;
}

export interface CameraState {
  seq: number;
  fps: number;
  size: [number, number];
  opencv: boolean;
  opencv_error: string | null;
  mode: "focus" | "calib";
  error: string | null;
  focus: { regions: FocusRegion[]; overall: number; peak: number };
  detect: { found: boolean; corners: [number, number][]; still: boolean; novel: boolean; capturing: boolean; board_frac: number; motion: number | null };
  views: { count: number; target: number; auto: boolean; last: { name: string; tilt: number } | null; list: { name: string; tilt: number }[] };
  coverage: { cols: number; rows: number; grid: number[][]; corners_missing: string[]; covered_pct: number };
  tips: string[];
  brightness: { mean: number; p99: number; saturated_pct: number };
  solve: { state: "idle" | "running" | "done" | "failed"; error?: string; progress?: string };
  session: string | null;
  http_status?: number;
}

export interface CalibSolution {
  fx: number;
  fy: number;
  cx: number;
  cy: number;
  dist: number[];
  rms: number;
  fov_x: number;
  fov_y: number;
}

export interface CalibResult {
  chosen: CalibSolution;
  used: "ro" | "plain";
  plain: CalibSolution | null;
  ro: CalibSolution | null;
  flatness_mm: number | null;
  halves_sigma: { fx?: number; fy?: number; cx?: number; cy?: number };
  views_used: string[];
  image_size: [number, number];
  created: string;
  http_status?: number;
}

export interface Calibration {
  fx: number;
  fy: number;
  cx: number;
  cy: number;
  dist: number[];
  rms: number;
  fov_x: number;
  fov_y: number;
  method: string;
  views: number;
  width: number;
  height: number;
  sigma_px: number | null;
  date: string;
}

// ───────────────────────────── setting up a board ─────────────────────────────

export type SetupFix =
  | { kind: "action"; action: Action }
  | { kind: "page"; page: "map" | "camera" }
  | { kind: "software" }
  | { kind: "flash" }
  | { kind: "wizard" };

export interface SetupItem extends Check {
  fix: SetupFix | null;
}

export interface Setup {
  done: number;
  items: SetupItem[];
}

export interface SoftwarePlan {
  from: string;
  to: string;
  moj: string;
  build: string;
  entries: string[];
  units: string[];
  bytes: number;
  free: number | null;
  replaces: boolean;
  same_l4t: boolean;
  from_l4t: string | null;
  to_l4t: string | null;
  label: string | null;
}

export interface RecoveryDevice {
  bus_path: string;
  product_id: string;
  model: string;
  orin_nano_family: boolean;
  serial: string | null;
}

export interface L4tKit {
  path: string;
  release: string | null;
  rootfs_populated: boolean;
  binaries_applied: boolean;
  rootfs_ownership_ok: boolean | null;
  board_confs: string[];
  vendor_confs: string[];
  camera_driver: boolean;
  camera_driver_evidence: string | null;
  missing_files: string[];
  world_writable_scripts: string[];
  existing_users: string[];
}

export interface FlashInfo {
  supported: boolean;
  devices: RecoveryDevice[];
  kits: L4tKit[];
}

export type FlashStorage = "nvme" | "sd" | "usb";

export interface FlashRequest {
  l4t_dir: string;
  board_conf: string;
  storage: FlashStorage;
  user: string;
  password: string;
  hostname: string;
  ip_cidr: string;
  gateway?: string | null;
  iface: string;
}

export interface FlashPlan {
  l4t_release: string | null;
  board_conf: string;
  storage: FlashStorage;
  external_device: string;
  user: string;
  hostname: string;
  ip: string;
  warnings: { code: string; message: string }[];
  steps: string[];
  flash_command: string;
}

// ───────────────────────────── the new-board wizard ─────────────────────────────

export type CarrierId = "seeed_a603" | "orin_nano_devkit" | "recomputer_j401";

export interface CarrierInfo {
  carrier: CarrierId;
  board_conf: string;
  overlay_archive: string | null;
  overlay_md5: string | null;
  overlay_dir: string | null;
  camera_dtbo: string;
  camera_port: string;
  usb_port: string;
  recovery_pins: string;
  power_input: string;
  iface: string;
  tested: boolean;
}

export interface WizardEnv {
  flash_supported: boolean;
  pkexec: boolean;
  carriers: CarrierInfo[];
  archive_dirs: string[];
  dems: string[];
  home: string | null;
}

export interface OverlayCheck {
  name: string;
  matched: string[];
  mismatched: string[];
  missing: string[];
  applied: boolean;
}

export interface KitCheck {
  path: string;
  carrier: CarrierId;
  kit: L4tKit;
  release_ok: boolean;
  overlay: OverlayCheck | null;
  board_conf: string;
  board_conf_present: boolean;
  ready: boolean;
  problems: { code: string; detail: string }[];
}

export interface KitArchive {
  role: "bsp" | "rootfs" | "overlay";
  name: string;
  path: string | null;
  size: number | null;
  expected_md5: string;
  md5: string | null;
  md5_ok: boolean | null;
}

export interface ArchiveSet {
  dir: string;
  carrier: CarrierId;
  archives: KitArchive[];
  complete: boolean;
  free_bytes: number | null;
}

export interface PrepareRequest {
  archives_dir: string;
  dest_dir: string;
  carrier: CarrierId;
}

export interface PreparePlan {
  request: PrepareRequest;
  l4t_dir: string;
  resume: boolean;
  already: boolean[];
  archives: KitArchive[];
  steps: string[];
  commands: string[];
  script_name: string;
  need_bytes: number;
  free_bytes: number | null;
}

export interface JobProgress {
  id: string;
  kind: "kit" | "flash";
  state: "running" | "done" | "failed";
  step: number;
  total: number;
  label: string;
  sub: number | null;
  phase: string | null;
  lines: string[];
  script: string;
  error: string | null;
  exit_code: number | null;
  started_unix: number;
  ended_unix: number | null;
  flash_ok: boolean;
}

export interface AddrCheck {
  ip: string;
  in_use: boolean;
  open_ports: number[];
  ssh_banner: string | null;
  reachable_subnet: boolean;
  is_self: boolean;
  known: string[];
}

export interface LocalArchive {
  path: string;
  name: string;
  size: number;
  mtime_unix: number;
  expected_md5: string | null;
  commit: string | null;
}

export interface ArchivePlan {
  to: string;
  archive: LocalArchive;
  user: string;
  home: string;
  remote_path: string;
  free: number | null;
  need: number;
  same_l4t_hint: string | null;
  commands: string[];
}

export type WizardStepId =
  | "carrier"
  | "kit"
  | "recovery"
  | "identity"
  | "flash"
  | "firstboot"
  | "camera_driver"
  | "software"
  | "services"
  | "config"
  | "dem"
  | "maps"
  | "camera"
  | "summary";

export interface WizardState {
  id: string;
  carrier: CarrierId | null;
  step: WizardStepId | string;
  done: string[];
  skipped: string[];
  kit_dir: string | null;
  archives_dir: string | null;
  user: string;
  hostname: string;
  ip_cidr: string;
  module: string | null;
  module_serial: string | null;
  board_serial: string | null;
  profile_id: string | null;
  kit_job: string | null;
  flash_job: string | null;
  flash_ok: boolean | null;
  created_unix: number;
  updated_unix: number;
  finished: boolean;
  data: Record<string, unknown>;
}
