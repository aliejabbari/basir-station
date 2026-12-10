// BASIR Station HIL's backend: its eight commands in the desktop app, or a demo board in a plain browser (UI work,
// screenshots, tests). Nothing here can call any other command of the station.

import { invoke } from "@tauri-apps/api/core";

import type { BoardNet, ErrorInfo, FieldInfo, FieldSearch, FieldView, SwitchOutcome, SwitchRequest } from "./types";

export interface RecordedFrame { source: string; cursor: string; jpeg: string | null }

export interface FieldBackend {
  readonly kind: "tauri" | "demo";
  info(): Promise<FieldInfo>;
  net(): Promise<BoardNet>;
  /** Look for the board on 10.0.0.2–4; `auto`: connect when exactly one lets the station in. */
  search(auto: boolean): Promise<FieldSearch>;
  connect(ip: string, password?: string): Promise<FieldView>;
  state(): Promise<FieldView | null>;
  refresh(): Promise<FieldView>;
  /** The one function: the serial-HIL config onto this dataset, then BASIR restarted. */
  switchTo(req: SwitchRequest): Promise<SwitchOutcome>;
  frame?(previous: string): Promise<RecordedFrame | null>;
  disconnect(): Promise<void>;
}

class TauriField implements FieldBackend {
  readonly kind = "tauri" as const;
  info() {
    return invoke<FieldInfo>("field_info");
  }
  net() {
    return invoke<BoardNet>("field_net");
  }
  search(auto: boolean) {
    return invoke<FieldSearch>("field_search", { auto });
  }
  connect(ip: string, password?: string) {
    return invoke<FieldView>("field_connect", { ip, password });
  }
  state() {
    return invoke<FieldView | null>("field_state");
  }
  refresh() {
    return invoke<FieldView>("field_refresh");
  }
  switchTo(request: SwitchRequest) {
    return invoke<SwitchOutcome>("field_switch", { request });
  }
  frame(previous: string) {
    return invoke<RecordedFrame | null>("field_frame", { previous });
  }
  disconnect() {
    return invoke<void>("field_disconnect");
  }
}

export const isTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

/** The backend in use: set by `initField()` before the first render (tests set their own). */
export let field: FieldBackend = new TauriField();

export async function initField(): Promise<void> {
  if (isTauri) {
    field = new TauriField();
  } else {
    const m = await import("./demo");
    field = new m.DemoField(m.scenarioFromHash());
  }
}

export function setFieldBackend(b: FieldBackend) {
  field = b;
}

/** A command's failure as the core sends it (`{code, message}`), whatever was thrown. */
export function asError(e: unknown): ErrorInfo {
  if (e && typeof e === "object" && "code" in e && "message" in e) return e as ErrorInfo;
  return { code: "other", message: e instanceof Error ? e.message : String(e) };
}
