// The station's backend: the Rust core through Tauri. In a plain browser (UI development, screenshots)
// the demo backend answers from snapshots the core computed ahead of time; it is a separate chunk that
// the installed app never loads.

import type {
  Action,
  ActionOutcome,
  AppInfo,
  CfgDiff,
  Compatibility,
  ConfigSettings,
  ConfigSummary,
  ConnectResult,
  CopyPreset,
  DownloadProgress,
  ErrorInfo,
  CameraOptions,
  FlashInfo,
  FlashPlan,
  FlashRequest,
  Setup,
  SoftwarePlan,
  CameraReady,
  Coverage,
  Found,
  AreaShape,
  DemSource,
  Holes,
  ImportedArea,
  BoardNet,
  BoardScan,
  DirSize,
  MapCopy,
  MapCopyProgress,
  MapFault,
  MapScan,
  MapSide,
  SavedArea,
  Verification,
  Waypoints,
  Region,
  ZoomCompare,
  HilPreflight,
  HilVerification,
  HilCheck,
  HilSource,
  KeyChange,
  KnownBoard,
  LiveView,
  ReplayCmd,
  ReplayInfo,
  ReplaySource,
  LocalNet,
  LogTail,
  Plan,
  Profile,
  ProfileView,
  RecordingRoot,
  Snapshot,
  AddrCheck,
  ArchivePlan,
  ArchiveSet,
  CarrierId,
  JobProgress,
  KitCheck,
  LocalArchive,
  PreparePlan,
  PrepareRequest,
  RecoveryDevice,
  WizardEnv,
  WizardState,
} from "./types";

export type Unlisten = () => void;

export interface BoardEvent {
  board_key: string;
  state: "connected" | "refreshing" | "lost" | "error" | "closed";
  error?: ErrorInfo;
}

export interface Backend {
  readonly kind: "tauri" | "browser";
  appInfo(): Promise<AppInfo>;
  listProfiles(): Promise<ProfileView[]>;
  saveProfile(p: Profile, password?: string | null): Promise<Profile>;
  deleteProfile(id: string): Promise<void>;
  knownBoards(): Promise<KnownBoard[]>;
  localNetworks(): Promise<LocalNet[]>;
  scan(port: number): Promise<Found[]>;
  /** Search 10.0.0.0/24 through a wired Ethernet port for boards, named without a password; `tryKeys` also logs in with this computer's SSH keys. */
  scanBoards(port: number, tryKeys: boolean): Promise<BoardScan>;
  /** This computer's wired Ethernet links on 10.0.0.0/24, and every interface judged. */
  boardNet(): Promise<BoardNet>;
  cancelScan(): Promise<void>;
  /** What deleting each recording frees, measured on the board. */
  recordingSizes(boardKey: string, paths: string[]): Promise<DirSize[]>;
  connect(profileId: string, password?: string | null): Promise<ConnectResult>;
  disconnect(boardKey: string): Promise<void>;
  refresh(boardKey: string, full: boolean): Promise<Snapshot>;
  readConfig(boardKey: string, path: string): Promise<ConfigSummary>;
  compat(boardKey: string, configPath: string, build: string): Promise<Compatibility>;
  diff(boardKey: string, a: string, b: string): Promise<CfgDiff>;
  /** The settings form of a config, with the checks as they would be after `changes`. */
  configSettings(boardKey: string, configPath: string, changes: KeyChange[]): Promise<ConfigSettings>;
  /** Are a serial-HIL config's recording, map and DEM on the board, and how much of the track do they cover? */
  serialHilCheck(boardKey: string, source: HilSource): Promise<HilCheck>;
  tailLog(boardKey: string, path: string, lines: number): Promise<LogTail>;
  listRecordings(boardKey: string): Promise<RecordingRoot[]>;
  analyzeRecording(boardKey: string, path: string): Promise<RecordingRoot[]>;
  hilPreflight(boardKey: string, recording: string): Promise<HilPreflight>;
  verifyHil(boardKey: string, configPath: string): Promise<HilVerification>;
  acceptHostKey(serial: string, fingerprint: string): Promise<void>;
  openLogDir(): Promise<void>;
  pickKeyFile(title: string): Promise<string | null>;
  startLive(boardKey: string): Promise<void>;
  stopLive(boardKey: string): Promise<void>;
  /** Views of a board (`board_key`) and of replays (`replay:<id>`), ten a second. */
  onLive(cb: (boardKey: string, view: LiveView) => void): Promise<Unlisten>;
  /** A finished run for the ground-control page: its views come through `onLive` as `replay:<id>`. */
  replayOpen(source: ReplaySource): Promise<ReplayInfo>;
  replayControl(id: string, cmd: ReplayCmd): Promise<void>;
  replayClose(id: string): Promise<void>;
  /** Leaflet URL template of the board's own map tiles, or null without a desktop backend. */
  tileUrl(boardKey: string, platform: string): string | null;
  startDownload(boardKey: string, sources: string[], dest: string, preset: CopyPreset, maxRate: number): Promise<string>;
  cancelDownload(id: string): Promise<void>;
  defaultDownloadDir(boardKey: string): Promise<string>;
  pickFolder(title: string, start?: string): Promise<string | null>;
  openPath(path: string): Promise<void>;
  onDownload(cb: (p: DownloadProgress) => void): Promise<Unlisten>;
  /** `deep`: stat every tile of a folder again instead of trusting unchanged columns. */
  mapCopy(side: MapSide, fresh: boolean, deep?: boolean): Promise<MapCopy>;
  mapCompare(source: MapSide, target: MapSide | null, region: Region): Promise<ZoomCompare[]>;
  mapRoute(boardKey: string, recording: string): Promise<Coverage>;
  /** `metaOnly`: metadata.json names exactly the copied levels afterwards. */
  startMapCopy(from: MapSide, to: MapSide, region: Region, zooms: number[], dem: boolean, metaOnly: boolean): Promise<string>;
  cancelMapCopy(id: string): Promise<void>;
  fixMapMeta(side: MapSide, only?: number[] | null): Promise<string>;
  mapVerify(source: MapSide, target: MapSide, region: Region, zooms: number[], metaOnly: boolean): Promise<Verification>;
  /** What copying these levels will mean for BASIR on the target (`maps::zoom_plan_faults`). */
  mapZoomPlan(source: MapSide, target: MapSide, region: Region, zooms: number[], metaOnly: boolean): Promise<MapFault[]>;
  /** Tiles of the region at zoom z that neither side has. */
  mapHoles(source: MapSide | null, target: MapSide, region: Region, z: number): Promise<Holes>;
  /** Write those holes to a file (kml | csv | txt); returns how many tiles it names. */
  exportHoles(path: string, source: MapSide | null, target: MapSide, region: Region, z: number, format: string): Promise<number>;
  areasList(): Promise<SavedArea[]>;
  areaSave(area: SavedArea): Promise<SavedArea>;
  areaDelete(id: string): Promise<void>;
  /** KML, GeoJSON, QGC .plan or a route file; paths become corridors of `corridorKm`. */
  areaImport(path: string, corridorKm: number): Promise<ImportedArea>;
  areaExport(path: string, name: string, shapes: AreaShape[], format: "geojson" | "kml"): Promise<void>;
  pickAreaFile(title: string): Promise<string | null>;
  /** A path to save to, or null. */
  pickSavePath(title: string, defaultName: string, extensions: string[]): Promise<string | null>;
  /** A DEM file on this computer: its size and extent. */
  readDemFile(path: string): Promise<DemSource>;
  onMapScan(cb: (p: MapScan) => void): Promise<Unlisten>;
  /** A route file on this computer: QGC .plan, Mission Planner .waypoints, KML, GPX, CSV. */
  readRouteFile(path: string): Promise<Waypoints>;
  pickRouteFile(title: string): Promise<string | null>;
  onMapCopy(cb: (p: MapCopyProgress) => void): Promise<Unlisten>;
  /** Satellite imagery (Google, cached on this computer), as a Leaflet URL template. */
  basemapUrl(platform: string): string;
  /** URL template of a map copy's imagery (`MapCopy.id`). */
  imageryUrl(id: string, platform: string): string | null;
  setupChecklist(boardKey: string): Promise<Setup>;
  softwarePlan(from: string, to: string): Promise<SoftwarePlan>;
  startSoftwareCopy(plan: SoftwarePlan, sudoPassword: string | null, useLoginPassword: boolean): Promise<string>;
  flashInfo(extra: string[]): Promise<FlashInfo>;
  flashPlan(req: FlashRequest): Promise<FlashPlan>;
  flashRun(req: FlashRequest): Promise<string>;
  cameraStart(boardKey: string, options: CameraOptions, sudoPassword: string | null, useLoginPassword: boolean): Promise<CameraReady>;
  cameraStop(boardKey: string): Promise<void>;
  cameraRunning(boardKey: string): Promise<CameraReady | null>;
  /** GET (no body) or POST (a body) on the board's camera server. */
  cameraCall<T>(boardKey: string, path: string, body?: unknown): Promise<T>;
  /** URL of an image from the camera server (`/preview.jpg?w=960`). */
  cameraUrl(boardKey: string, path: string, platform: string): string;
  // ── the new-board wizard
  wizardEnv(): Promise<WizardEnv>;
  kitFind(extra: string[], carrier: CarrierId): Promise<KitCheck[]>;
  kitCheck(path: string, carrier: CarrierId): Promise<KitCheck | null>;
  kitArchives(dir: string, carrier: CarrierId, md5: boolean): Promise<ArchiveSet>;
  kitPreparePlan(req: PrepareRequest): Promise<PreparePlan>;
  /** Prepare the kit as root (pkexec); progress as root jobs. */
  kitPrepareStart(req: PrepareRequest): Promise<string>;
  kitPrepareTerminal(req: PrepareRequest): Promise<string>;
  /** Flash as root (pkexec), followed line by line; returns the root job's id. */
  flashStart(req: FlashRequest): Promise<string>;
  rootJob(id: string): Promise<JobProgress | null>;
  onRootJob(cb: (p: JobProgress) => void): Promise<Unlisten>;
  recoveryDevices(): Promise<RecoveryDevice[]>;
  checkAddr(ipCidr: string): Promise<AddrCheck>;
  sshReady(ip: string): Promise<string | null>;
  localArchives(extra: string[]): Promise<LocalArchive[]>;
  archivePlan(to: string, archive: string): Promise<ArchivePlan>;
  startArchiveCopy(plan: ArchivePlan, sudoPassword: string | null, useLoginPassword: boolean): Promise<string>;
  startDemCopy(to: string, local: string): Promise<{ id: string; path: string }>;
  wizardList(): Promise<WizardState[]>;
  wizardSave(state: WizardState): Promise<WizardState>;
  wizardDelete(id: string): Promise<void>;
  pickFile(title: string, extensions?: string[]): Promise<string | null>;
  planAction(boardKey: string, action: Action): Promise<Plan>;
  runAction(boardKey: string, planId: string, sudoPassword: string | null, useLoginPassword: boolean): Promise<ActionOutcome>;
  onSnapshot(cb: (boardKey: string, snap: Snapshot) => void): Promise<Unlisten>;
  onBoardEvent(cb: (e: BoardEvent) => void): Promise<Unlisten>;
  onScanProgress(cb: (done: number, total: number) => void): Promise<Unlisten>;
  /** Step `step` (0-based, of `total`) of a running plan started. */
  onActionProgress(cb: (p: { board_key: string; plan_id: string; step: number; total: number }) => void): Promise<Unlisten>;
}

export function asError(e: unknown): ErrorInfo {
  if (e && typeof e === "object" && "code" in e && "message" in e) return e as ErrorInfo;
  return { code: "other", message: String(e) };
}

/** JSON with sorted keys: the same text serde_json writes for a `Value` (the demo plans are keyed by it). */
export function canonical(v: unknown): string {
  if (Array.isArray(v)) return `[${v.map(canonical).join(",")}]`;
  if (v && typeof v === "object") {
    const o = v as Record<string, unknown>;
    return `{${Object.keys(o)
      .sort()
      .map((k) => `${JSON.stringify(k)}:${canonical(o[k])}`)
      .join(",")}}`;
  }
  return JSON.stringify(v);
}

class TauriBackend implements Backend {
  readonly kind = "tauri" as const;
  private async call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
    const { invoke } = await import("@tauri-apps/api/core");
    try {
      return await invoke<T>(cmd, args);
    } catch (e) {
      throw asError(e);
    }
  }
  private async on<T>(event: string, cb: (payload: T) => void): Promise<Unlisten> {
    const { listen } = await import("@tauri-apps/api/event");
    return listen<T>(event, (e) => cb(e.payload));
  }
  appInfo = () => this.call<AppInfo>("app_info");
  listProfiles = () => this.call<ProfileView[]>("list_profiles");
  saveProfile = (profile: Profile, password?: string | null) => this.call<Profile>("save_profile", { profile, password: password ?? null });
  deleteProfile = (id: string) => this.call<void>("delete_profile", { id });
  knownBoards = () => this.call<KnownBoard[]>("known_boards");
  localNetworks = () => this.call<LocalNet[]>("local_networks");
  scan = (port: number) => this.call<Found[]>("scan_network", { port });
  scanBoards = (port: number, tryKeys: boolean) => this.call<BoardScan>("scan_boards", { port, tryKeys });
  boardNet = () => this.call<BoardNet>("board_net");
  cancelScan = () => this.call<void>("cancel_scan");
  recordingSizes = (boardKey: string, paths: string[]) => this.call<DirSize[]>("recording_sizes", { boardKey, paths });
  connect = (profileId: string, password?: string | null) => this.call<ConnectResult>("connect", { profileId, password: password ?? null });
  disconnect = (boardKey: string) => this.call<void>("disconnect", { boardKey });
  refresh = (boardKey: string, full: boolean) => this.call<Snapshot>("refresh", { boardKey, full });
  readConfig = (boardKey: string, path: string) => this.call<ConfigSummary>("read_config", { boardKey, path });
  compat = (boardKey: string, configPath: string, build: string) => this.call<Compatibility>("config_compat", { boardKey, configPath, build });
  diff = (boardKey: string, a: string, b: string) => this.call<CfgDiff>("config_diff", { boardKey, a, b });
  configSettings = (boardKey: string, configPath: string, changes: KeyChange[]) => this.call<ConfigSettings>("config_settings", { boardKey, configPath, changes });
  serialHilCheck = (boardKey: string, source: HilSource) => this.call<HilCheck>("serial_hil_check", { boardKey, source });
  tailLog = (boardKey: string, path: string, lines: number) => this.call<LogTail>("tail_log", { boardKey, path, lines });
  listRecordings = (boardKey: string) => this.call<RecordingRoot[]>("list_recordings", { boardKey });
  analyzeRecording = (boardKey: string, path: string) => this.call<RecordingRoot[]>("analyze_recording", { boardKey, path });
  hilPreflight = (boardKey: string, recording: string) => this.call<HilPreflight>("hil_preflight", { boardKey, recording });
  verifyHil = (boardKey: string, configPath: string) => this.call<HilVerification>("verify_hil", { boardKey, configPath });
  acceptHostKey = (serial: string, fingerprint: string) => this.call<void>("accept_host_key", { serial, fingerprint });
  openLogDir = () => this.call<void>("open_log_dir");
  pickKeyFile = async (title: string): Promise<string | null> => {
    const { open } = await import("@tauri-apps/plugin-dialog");
    const r = await open({ multiple: false, directory: false, title });
    return typeof r === "string" ? r : null;
  };
  startDownload = (boardKey: string, sources: string[], dest: string, preset: CopyPreset, maxRate: number) =>
    this.call<string>("start_download", { boardKey, sources, dest, preset, maxRate });
  cancelDownload = (id: string) => this.call<void>("cancel_download", { id });
  defaultDownloadDir = (boardKey: string) => this.call<string>("default_download_dir", { boardKey });
  pickFolder = async (title: string, start?: string): Promise<string | null> => {
    const { open } = await import("@tauri-apps/plugin-dialog");
    const r = await open({ multiple: false, directory: true, title, defaultPath: start });
    return typeof r === "string" ? r : null;
  };
  openPath = (path: string) => this.call<void>("open_path", { path });
  onDownload = (cb: (p: DownloadProgress) => void) => this.on<DownloadProgress>("download-progress", cb);
  mapCopy = (side: MapSide, fresh: boolean, deep?: boolean) => this.call<MapCopy>("map_copy", { side, fresh, deep: deep ?? false });
  mapCompare = (source: MapSide, target: MapSide | null, region: Region) => this.call<ZoomCompare[]>("map_compare", { source, target, region });
  mapRoute = (boardKey: string, recording: string) => this.call<Coverage>("map_route", { boardKey, recording });
  startMapCopy = (from: MapSide, to: MapSide, region: Region, zooms: number[], dem: boolean, metaOnly: boolean) =>
    this.call<string>("start_map_copy", { from, to, region, zooms, dem, metaOnly });
  cancelMapCopy = (id: string) => this.call<void>("cancel_map_copy", { id });
  fixMapMeta = (side: MapSide, only?: number[] | null) => this.call<string>("fix_map_meta", { side, only: only ?? null });
  mapVerify = (source: MapSide, target: MapSide, region: Region, zooms: number[], metaOnly: boolean) => this.call<Verification>("map_verify", { source, target, region, zooms, metaOnly });
  mapZoomPlan = (source: MapSide, target: MapSide, region: Region, zooms: number[], metaOnly: boolean) => this.call<MapFault[]>("map_zoom_plan", { source, target, region, zooms, metaOnly });
  mapHoles = (source: MapSide | null, target: MapSide, region: Region, z: number) => this.call<Holes>("map_holes", { source, target, region, z });
  exportHoles = (path: string, source: MapSide | null, target: MapSide, region: Region, z: number, format: string) =>
    this.call<number>("export_holes", { path, source, target, region, z, format });
  areasList = () => this.call<SavedArea[]>("areas_list");
  areaSave = (area: SavedArea) => this.call<SavedArea>("area_save", { area });
  areaDelete = (id: string) => this.call<void>("area_delete", { id });
  areaImport = (path: string, corridorKm: number) => this.call<ImportedArea>("area_import", { path, corridorKm });
  areaExport = (path: string, name: string, shapes: AreaShape[], format: "geojson" | "kml") => this.call<void>("area_export", { path, name, shapes, format });
  pickAreaFile = async (title: string): Promise<string | null> => {
    const { open } = await import("@tauri-apps/plugin-dialog");
    const r = await open({
      multiple: false,
      directory: false,
      title,
      filters: [
        { name: "Area", extensions: ["kml", "geojson", "json", "plan", "waypoints", "mission", "gpx", "csv", "txt"] },
        { name: "*", extensions: ["*"] },
      ],
    });
    return typeof r === "string" ? r : null;
  };
  pickSavePath = async (title: string, defaultName: string, extensions: string[]): Promise<string | null> => {
    const { save } = await import("@tauri-apps/plugin-dialog");
    const r = await save({ title, defaultPath: defaultName, filters: [{ name: extensions.join(", "), extensions }] });
    return typeof r === "string" ? r : null;
  };
  readDemFile = (path: string) => this.call<DemSource>("read_dem_file", { path });
  onMapScan = (cb: (p: MapScan) => void) => this.on<MapScan>("map-scan", cb);
  readRouteFile = (path: string) => this.call<Waypoints>("read_route_file", { path });
  pickRouteFile = async (title: string): Promise<string | null> => {
    const { open } = await import("@tauri-apps/plugin-dialog");
    const r = await open({
      multiple: false,
      directory: false,
      title,
      filters: [
        { name: "Route", extensions: ["plan", "waypoints", "mission", "txt", "kml", "gpx", "csv"] },
        { name: "*", extensions: ["*"] },
      ],
    });
    return typeof r === "string" ? r : null;
  };
  onMapCopy = (cb: (p: MapCopyProgress) => void) => this.on<MapCopyProgress>("map-copy", cb);
  imageryUrl = (id: string, platform: string) => this.tileUrl(id, platform);
  basemapUrl = (platform: string) => (platform.startsWith("windows") ? "http://basemap.localhost/{z}/{x}/{y}" : "basemap://localhost/{z}/{x}/{y}");
  setupChecklist = (boardKey: string) => this.call<Setup>("setup_checklist", { boardKey });
  softwarePlan = (from: string, to: string) => this.call<SoftwarePlan>("software_plan", { from, to });
  startSoftwareCopy = (plan: SoftwarePlan, sudoPassword: string | null, useLoginPassword: boolean) => this.call<string>("start_software_copy", { plan, sudoPassword, useLoginPassword });
  flashInfo = (extra: string[]) => this.call<FlashInfo>("flash_info", { extra });
  flashPlan = (req: FlashRequest) => this.call<FlashPlan>("flash_plan", { req });
  flashRun = (req: FlashRequest) => this.call<string>("flash_run", { req });
  cameraStart = (boardKey: string, options: CameraOptions, sudoPassword: string | null, useLoginPassword: boolean) =>
    this.call<CameraReady>("camera_start", { boardKey, options, sudoPassword, useLoginPassword });
  cameraStop = (boardKey: string) => this.call<void>("camera_stop", { boardKey });
  cameraRunning = (boardKey: string) => this.call<CameraReady | null>("camera_running", { boardKey });
  cameraCall = <T,>(boardKey: string, path: string, body?: unknown) => this.call<T>("camera_call", { boardKey, path, body: body ?? null });
  cameraUrl = (boardKey: string, path: string, platform: string) => {
    const key = encodeURIComponent(boardKey);
    const p = path.replace(/^\//, "");
    return platform.startsWith("windows") ? `http://camera.localhost/${key}/${p}` : `camera://localhost/${key}/${p}`;
  };
  wizardEnv = () => this.call<WizardEnv>("wizard_env");
  kitFind = (extra: string[], carrier: CarrierId) => this.call<KitCheck[]>("kit_find", { extra, carrier });
  kitCheck = (path: string, carrier: CarrierId) => this.call<KitCheck | null>("kit_check", { path, carrier });
  kitArchives = (dir: string, carrier: CarrierId, md5: boolean) => this.call<ArchiveSet>("kit_archives", { dir, carrier, md5 });
  kitPreparePlan = (req: PrepareRequest) => this.call<PreparePlan>("kit_prepare_plan", { req });
  kitPrepareStart = (req: PrepareRequest) => this.call<string>("kit_prepare_start", { req });
  kitPrepareTerminal = (req: PrepareRequest) => this.call<string>("kit_prepare_terminal", { req });
  flashStart = (req: FlashRequest) => this.call<string>("flash_start", { req });
  rootJob = (id: string) => this.call<JobProgress | null>("root_job", { id });
  onRootJob = (cb: (p: JobProgress) => void) => this.on<JobProgress>("root-job", cb);
  recoveryDevices = () => this.call<RecoveryDevice[]>("recovery_devices");
  checkAddr = (ipCidr: string) => this.call<AddrCheck>("check_addr", { ipCidr });
  sshReady = (ip: string) => this.call<string | null>("ssh_ready", { ip });
  localArchives = (extra: string[]) => this.call<LocalArchive[]>("local_archives", { extra });
  archivePlan = (to: string, archive: string) => this.call<ArchivePlan>("archive_plan", { to, archive });
  startArchiveCopy = (plan: ArchivePlan, sudoPassword: string | null, useLoginPassword: boolean) => this.call<string>("start_archive_copy", { plan, sudoPassword, useLoginPassword });
  startDemCopy = (to: string, local: string) => this.call<{ id: string; path: string }>("start_dem_copy", { to, local });
  wizardList = () => this.call<WizardState[]>("wizard_list");
  wizardSave = (state: WizardState) => this.call<WizardState>("wizard_save", { state });
  wizardDelete = (id: string) => this.call<void>("wizard_delete", { id });
  pickFile = async (title: string, extensions?: string[]): Promise<string | null> => {
    const { open } = await import("@tauri-apps/plugin-dialog");
    const r = await open({ multiple: false, directory: false, title, filters: extensions ? [{ name: title, extensions }, { name: "*", extensions: ["*"] }] : undefined });
    return typeof r === "string" ? r : null;
  };
  planAction = (boardKey: string, action: Action) => this.call<Plan>("plan_action", { boardKey, action });
  runAction = (boardKey: string, planId: string, sudoPassword: string | null, useLoginPassword: boolean) =>
    this.call<ActionOutcome>("run_action", { boardKey, planId, sudoPassword, useLoginPassword });
  startLive = (boardKey: string) => this.call<void>("start_live", { boardKey });
  stopLive = (boardKey: string) => this.call<void>("stop_live", { boardKey });
  onLive = (cb: (k: string, v: LiveView) => void) => this.on<{ board_key: string; view: LiveView }>("board-live", (p) => cb(p.board_key, p.view));
  replayOpen = (source: ReplaySource) => this.call<ReplayInfo>("replay_open", { source });
  replayControl = (id: string, cmd: ReplayCmd) => this.call<void>("replay_control", { id, cmd });
  replayClose = (id: string) => this.call<void>("replay_close", { id });
  tileUrl = (boardKey: string, platform: string) => {
    const key = encodeURIComponent(boardKey);
    return platform.startsWith("windows") ? `http://tiles.localhost/${key}/{z}/{x}/{y}` : `tiles://localhost/${key}/{z}/{x}/{y}`;
  };
  onSnapshot = (cb: (k: string, s: Snapshot) => void) => this.on<{ board_key: string; snapshot: Snapshot }>("board-snapshot", (p) => cb(p.board_key, p.snapshot));
  onBoardEvent = (cb: (e: BoardEvent) => void) => this.on<BoardEvent>("board-event", cb);
  onScanProgress = (cb: (d: number, t: number) => void) => this.on<{ done: number; total: number }>("scan-progress", (p) => cb(p.done, p.total));
  onActionProgress = (cb: (p: { board_key: string; plan_id: string; step: number; total: number }) => void) =>
    this.on<{ board_key: string; plan_id: string; step: number; total: number }>("action-progress", cb);
}

export const isTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

/** The backend in use. Assigned by `initApi()` before the first render; modules read it when they act. */
export let api: Backend = new TauriBackend();

export async function initApi(): Promise<void> {
  if (isTauri) {
    api = new TauriBackend();
  } else {
    const m = await import("./demoBackend");
    api = new m.BrowserBackend();
  }
}
