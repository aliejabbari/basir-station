// The new-board wizard's set-up commands: the Rust core through Tauri (`prov_*` commands), or, in a plain
// browser, the demo in demoProvision.ts (loaded only there). Jobs report as `root-job` events, like the flash.

import { isTauri, type Unlisten } from "./api";
import type {
  BoardJob,
  BuildPlan,
  CameraPlan,
  CameraSoftware,
  Capture,
  CleanupOutcome,
  CleanupPlan,
  FinalCheck,
  NotOwned,
  PathsView,
  RepoInfo,
  SwitchPlan,
  ToolFile,
} from "./provisionTypes";

export interface ProvBackend {
  boardTools(): Promise<ToolFile[]>;
  importTool(path: string): Promise<ToolFile>;
  downloadTools(names: string[]): Promise<ToolFile[]>;
  releaseNames(l4t: string | null): Promise<string[]>;
  cameraSoftware(key: string): Promise<CameraSoftware>;
  cameraPlan(key: string): Promise<CameraPlan>;
  cameraStart(key: string, planId: string, sudoPassword: string | null, useLoginPassword: boolean): Promise<string>;
  capture(key: string, sudoPassword: string | null, useLoginPassword: boolean): Promise<Capture>;
  codeInfo(repo: string | null): Promise<RepoInfo>;
  buildPlan(key: string, repo: string | null, rev: string | null, switchAfter: boolean): Promise<BuildPlan>;
  buildStart(key: string, planId: string, sudoPassword: string | null, useLoginPassword: boolean): Promise<string>;
  /** CMake from the board tools into ~/tools on the board (no build). */
  cmakeInstall(key: string): Promise<{ path: string; version: string }>;
  switchPlan(key: string, toBuild: string): Promise<SwitchPlan>;
  switchStart(key: string, planId: string, sudoPassword: string | null, useLoginPassword: boolean): Promise<string>;
  restart(key: string, sudoPassword: string | null, useLoginPassword: boolean): Promise<string>;
  cleanupPlan(key: string): Promise<CleanupPlan>;
  cleanupRun(key: string, planId: string, only: string[] | null, sudoPassword: string | null, useLoginPassword: boolean): Promise<CleanupOutcome>;
  owners(key: string): Promise<NotOwned[]>;
  ownersFix(key: string, paths: string[], sudoPassword: string | null, useLoginPassword: boolean): Promise<NotOwned[]>;
  configPaths(key: string): Promise<PathsView>;
  finalCheck(key: string, expect: string | null): Promise<FinalCheck>;
  job(id: string): Promise<BoardJob | null>;
  onJob(cb: (p: BoardJob) => void): Promise<Unlisten>;
}

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  const { invoke } = await import("@tauri-apps/api/core");
  try {
    return await invoke<T>(cmd, args);
  } catch (e) {
    if (e && typeof e === "object" && "code" in e) throw e;
    throw { code: "other", message: String(e) };
  }
}

class TauriProv implements ProvBackend {
  boardTools = () => call<ToolFile[]>("prov_board_tools");
  importTool = (path: string) => call<ToolFile>("prov_board_tools_import", { path });
  downloadTools = (names: string[]) => call<ToolFile[]>("prov_board_tools_download", { names });
  releaseNames = (l4t: string | null) => call<string[]>("prov_board_tools_release", { l4t });
  cameraSoftware = (boardKey: string) => call<CameraSoftware>("prov_camera_software", { boardKey });
  cameraPlan = (boardKey: string) => call<CameraPlan>("prov_camera_plan", { boardKey });
  cameraStart = (boardKey: string, planId: string, sudoPassword: string | null, useLoginPassword: boolean) => call<string>("prov_camera_start", { boardKey, planId, sudoPassword, useLoginPassword });
  capture = (boardKey: string, sudoPassword: string | null, useLoginPassword: boolean) => call<Capture>("prov_capture", { boardKey, sudoPassword, useLoginPassword });
  codeInfo = (repo: string | null) => call<RepoInfo>("prov_code_info", { repo });
  buildPlan = (boardKey: string, repo: string | null, rev: string | null, switchAfter: boolean) => call<BuildPlan>("prov_build_plan", { boardKey, repo, rev, switchAfter });
  buildStart = (boardKey: string, planId: string, sudoPassword: string | null, useLoginPassword: boolean) => call<string>("prov_build_start", { boardKey, planId, sudoPassword, useLoginPassword });
  cmakeInstall = (boardKey: string) => call<{ path: string; version: string }>("prov_cmake_install", { boardKey });
  switchPlan = (boardKey: string, toBuild: string) => call<SwitchPlan>("prov_switch_plan", { boardKey, toBuild });
  switchStart = (boardKey: string, planId: string, sudoPassword: string | null, useLoginPassword: boolean) => call<string>("prov_switch_start", { boardKey, planId, sudoPassword, useLoginPassword });
  restart = (boardKey: string, sudoPassword: string | null, useLoginPassword: boolean) => call<string>("prov_restart", { boardKey, sudoPassword, useLoginPassword });
  cleanupPlan = (boardKey: string) => call<CleanupPlan>("prov_cleanup_plan", { boardKey });
  cleanupRun = (boardKey: string, planId: string, only: string[] | null, sudoPassword: string | null, useLoginPassword: boolean) =>
    call<CleanupOutcome>("prov_cleanup_run", { boardKey, planId, only, sudoPassword, useLoginPassword });
  owners = (boardKey: string) => call<NotOwned[]>("prov_owners", { boardKey });
  ownersFix = (boardKey: string, paths: string[], sudoPassword: string | null, useLoginPassword: boolean) => call<NotOwned[]>("prov_owners_fix", { boardKey, paths, sudoPassword, useLoginPassword });
  configPaths = (boardKey: string) => call<PathsView>("prov_config_paths", { boardKey });
  finalCheck = (boardKey: string, expect: string | null) => call<FinalCheck>("prov_final_check", { boardKey, expect });
  job = (id: string) => call<BoardJob | null>("root_job", { id });
  onJob = async (cb: (p: BoardJob) => void): Promise<Unlisten> => {
    const { listen } = await import("@tauri-apps/api/event");
    return listen<BoardJob>("root-job", (e) => cb(e.payload));
  };
}

let backend: ProvBackend | null = isTauri ? new TauriProv() : null;

/** The backend in use (the demo is loaded on first use in a browser). */
export async function prov(): Promise<ProvBackend> {
  if (!backend) {
    const m = await import("./demoProvision");
    backend = new m.DemoProv();
  }
  return backend as ProvBackend;
}
