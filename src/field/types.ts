// What BASIR Station HIL's core sends (station_core::field and station::field_ops, serialized as they are).

export interface ErrorInfo {
  code: string;
  message: string;
}

export interface LocalNet {
  iface: string;
  addr: string;
  prefix: number;
}

export interface NetIface {
  name: string;
  addrs: string[];
  wired: boolean;
  why_not: string | null;
}

/** This computer's wired Ethernet links on 10.0.0.0/24, and every interface judged. */
export interface BoardNet {
  links: LocalNet[];
  ifaces: NetIface[];
}

export interface Area {
  key: string;
  /** As the folders write it (Kashan). */
  en: string;
  /** Its Persian name, when the field knows it. */
  fa: string | null;
}

export interface FieldBoard {
  ip: string;
  port: number;
  hostname: string | null;
  serial: string | null;
  model: string | null;
  /** How it was opened; null: it was not. */
  auth: "agent" | "key" | "password" | null;
  error: ErrorInfo | null;
}

export type Problem =
  | "unchecked"
  | "unreadable"
  | "format"
  | "no_frames"
  | "no_images"
  | "no_track"
  | "no_map"
  | "map_partial"
  | "no_dem"
  | "dem_partial"
  | "unusual_path";

export interface Dataset {
  /** Its frame table (data.file): what a switch names. */
  id: string;
  name: string;
  kind: "data" | "config" | "logger" | "basir_run" | string;
  area: Area | null;
  data_file: string;
  images_dir: string;
  frames: number;
  images: number;
  duration_s: number | null;
  tiles_root: string | null;
  dem_path: string | null;
  map_pct: number | null;
  dem_pct: number | null;
  format: string;
  min_frame_index: string;
  serial_full_file: string | null;
  problems: Problem[];
  usable: boolean;
  /** What it is replayed despite: its track's coverage was not measured (no_track) or is short. */
  warnings: Problem[];
  current: boolean;
}

export interface Current {
  data_file: string | null;
  images_dir: string | null;
  tiles_root: string | null;
  dem_path: string | null;
  name: string | null;
  area: Area | null;
  frames: number | null;
  duration_s: number | null;
  dataset: string | null;
}

export type Mode = "serial_hil" | "flight" | "other" | "logger" | "no_basir";

export type ReadOnly = "no_basir" | "logger" | "no_hil_config" | "hil_camera_on" | "flight_active" | "other_config";

export interface FieldView {
  board: FieldBoard;
  link: "connected" | "lost" | "reconnecting";
  build: string | null;
  mode: Mode;
  read_only: ReadOnly | null;
  service_active: boolean;
  running_config: string | null;
  hil_config: string | null;
  flight_config: string | null;
  current: Current | null;
  basir_runs_it: boolean;
  frames_loaded: number | null;
  restart_pending: boolean;
  /** MOHAJER is sending to the BASIR that runs now. */
  mohajer_live: boolean;
  datasets: Dataset[];
  datasets_loading: boolean;
  datasets_error: ErrorInfo | null;
  switching: boolean;
}

export interface FieldSearch extends BoardNet {
  searched: boolean;
  hosts: string[];
  boards: FieldBoard[];
  connected: FieldView | null;
}

export interface SwitchRequest {
  data_file: string;
  tiles_root: string | null;
  dem_path: string | null;
}

export interface SwitchOutcome {
  ok: boolean;
  from: string | null;
  to: string;
  name: string;
  area: Area | null;
  backup: string | null;
  restarted: boolean;
  verified: boolean | null;
  frames_loaded: number | null;
  basir_error: string | null;
  error: ErrorInfo | null;
  view: FieldView | null;
}

export interface FieldInfo {
  product: string;
  version: string;
  probe_version: string;
  platform: string;
  hosts: string[];
  data_dir: string;
  log_dir: string;
  /** A test build: dummy passwords only, it opens no real board. */
  test_build: boolean;
}
