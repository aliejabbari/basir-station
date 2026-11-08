// What the new-board wizard's set-up commands return (crates/station-core/src/{board_tools,gitsrc,provision,
// provisioner}.rs and station/provision_ops.rs). Kept apart from types.ts so the wizard's work stays in its own files.

import type { Action, DiffLine, JobProgress } from "./types";

export type CheckState = "ok" | "unknown" | "warn" | "fail";

export interface ProvNote {
  code: string;
  params: Record<string, unknown>;
}

/** A set-up job on a board: the same progress as the flash, with its own kinds. */
export type BoardJob = Omit<JobProgress, "kind"> & { kind: string };

export interface ToolFile {
  name: string;
  path: string;
  size: number;
  sha256: string;
  kind: "gstreamer" | "cmake";
  l4t: string | null;
  verified: boolean;
  source: "cache" | "bundled" | "local";
}

export interface NoMatch {
  kind: "gstreamer" | "cmake";
  want: string | null;
  have: string[];
}

export interface CameraFacts {
  l4t: string | null;
  arch: string | null;
  gst_inspect: boolean;
  plugin_version: string | null;
  core_version: string | null;
  camera_version: string | null;
  elements: Record<string, boolean>;
  plugin_files: Record<string, boolean>;
  nvargus_active: string | null;
  nvargus_enabled: string | null;
  nvargus_installed: boolean;
  video: string[];
  sensor: string | null;
}

export interface CameraSoftware {
  facts: CameraFacts;
  ok: boolean;
  deb: ToolFile | null;
  no_deb: NoMatch | null;
}

export interface DepCheck {
  text: string;
  ok: boolean;
  have: string | null;
  field: string;
}

export interface DebCheck {
  ok: boolean;
  error: string | null;
  package: string | null;
  version: string | null;
  arch: string | null;
  board_arch: string | null;
  arch_ok: boolean;
  installed: string | null;
  depends: DepCheck[];
  missing: string[];
}

export interface CameraPlan {
  id: string;
  key: string;
  facts: CameraFacts;
  deb: ToolFile;
  remote: string;
  check: DebCheck;
  installed: boolean;
  restart_hil: boolean;
  steps: string[];
  commands: string[];
  notes: ProvNote[];
  problems: ProvNote[];
}

export interface Capture {
  ok: boolean;
  error: string | null;
  bytes: number;
  width: number | null;
  height: number | null;
  jpeg_b64: string | null;
  stopped: string[];
}

export interface CommitInfo {
  commit: string;
  short: string;
  date_unix: number;
  subject: string;
  refs: string[];
}

export interface RepoInfo {
  path: string;
  subdir: string;
  ok: boolean;
  error: string | null;
  branches: CommitInfo[];
  recent: CommitInfo[];
  default: CommitInfo | null;
}

export interface OldBuild {
  name: string;
  dir: string;
  commit: string | null;
  ld_paths: string[];
}

export interface KeyDiff {
  key: string;
  board: string | null;
  git: string | null;
}

export interface CacheValue {
  key: string;
  value: string | null;
  ty: string | null;
  from_old: boolean;
  exists: boolean | null;
  replaced: string | null;
}

export interface SwitchPreview {
  moj: string;
  link: string;
  from: string | null;
  to: string;
  units: string[];
  logs: string[];
}

export interface BuildPlan {
  id: string;
  key: string;
  repo: string;
  commit: CommitInfo;
  build: string;
  new_dir: string;
  moj: string;
  old: OldBuild | null;
  old_known: boolean;
  newer: boolean | null;
  state: "build" | "built" | "current";
  replaces_partial: boolean;
  carry: { rel: string; rewrite: boolean }[];
  merges: { rel: string; appended: string[]; differing: KeyDiff[]; diff: DiffLine[] }[];
  keep_board: { rel: string; git_diff: DiffLine[] }[];
  regenerated: string[];
  git_changed: number;
  git_changed_examples: string[];
  cache: CacheValue[];
  cmake_args: string[];
  cuda_bin: string | null;
  cmake: string | null;
  cmake_upload: ToolFile | null;
  clock_skew_s: number | null;
  free: number | null;
  need: number;
  jobs: number;
  selftests: string[];
  switch: SwitchPreview | null;
  steps: string[];
  commands: string[];
  notes: ProvNote[];
  problems: ProvNote[];
  /** What the new build's config folder ends with: its flight config, the serial-HIL config made from it. */
  configs?: { keep: string[]; flight: string | null; hil: string | null; hil_why: string | null; archive: string; archived: string[] } | null;
}

export interface SwitchPlan {
  id: string;
  key: string;
  moj: string;
  from: string | null;
  to: string;
  to_dir: string;
  units: string[];
  logs: string[];
  commands: string[];
  notes: ProvNote[];
  problems: ProvNote[];
}

export interface Leftover {
  path: string;
  kind: "folder" | "file" | "unit_copy";
  bytes: number;
  entries: number;
  partial: boolean;
}

export interface CleanupPlan {
  id: string;
  key: string;
  items: Leftover[];
  total: number;
  commands: string[];
}

export interface CleanupOutcome {
  removed: string[];
  failed: [string, string][];
  freed: number;
}

export interface NotOwned {
  path: string;
  owner_uid: number;
  others: number;
  example: string | null;
}

export interface PathState {
  key: string;
  value: string;
  path: string;
  exists: boolean;
}

export interface RestartLoop {
  restarts: number;
  active: string | null;
  sub: string | null;
  missing: PathState[];
  binary_missing: boolean;
  config_missing: boolean;
}

export interface PathsView {
  config: string | null;
  tiles_root: PathState | null;
  dem: PathState | null;
  models: PathState[];
  other_missing: PathState[];
  tile_candidates: string[];
  dem_candidates: string[];
  restart_loop: RestartLoop | null;
}

export type ReadyFix =
  | { kind: "action"; action: Action }
  | { kind: "step"; step: string }
  | { kind: "restart" }
  | { kind: "ownership"; paths: string[] };

export interface ReadyItem {
  id: string;
  state: CheckState;
  params: Record<string, unknown>;
  fix: ReadyFix | null;
}

export interface FinalCheck {
  items: ReadyItem[];
  ready: boolean;
  camera: CameraFacts | null;
  restart_loop: RestartLoop | null;
  not_owned: NotOwned[];
}
