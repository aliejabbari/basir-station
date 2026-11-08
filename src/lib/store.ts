// App state: settings (kept per computer), saved boards, connected boards and their
// snapshots, the current page and toasts. Board data arrives from the backend's events.

import { create } from "zustand";
import { persist } from "zustand/middleware";

import { en } from "../i18n/en";
import { fa } from "../i18n/fa";
import { api, asError } from "./api";
import type { Lang } from "./format";
import type { Action, ActionOutcome, AppInfo, BoardScan, ConnState, ConnectResult, DownloadProgress, ErrorInfo, LiveView, Observation, Profile, ProfileView, Snapshot, TrackPoint } from "./types";

/** The places of the app: is the board ready, what it recorded, its map, its camera, the live view, what runs on it. */
export type Page = "status" | "recordings" | "map" | "camera" | "live" | "software";
export type Theme = "dark" | "light" | "system";

/** The dialog about boards that is open, if any (add or edit, find, password, a changed host key). */
export type BoardUi =
  | { kind: "edit"; profile: Profile }
  | { kind: "scan" }
  | { kind: "password"; view: ProfileView }
  | { kind: "security"; result: ConnectResult; previous: string }
  | { kind: "about" };

export interface HistPoint {
  t: number;
  cpu: number | null;
  gpu: number | null;
  mem: number | null;
  temp: number | null;
  power: number | null;
}

export interface BoardRuntime {
  key: string;
  profileId: string;
  state: ConnState;
  snapshot: Snapshot | null;
  history: HistPoint[];
  error: ErrorInfo | null;
  observation: Observation | null;
  fingerprint: string | null;
  lastUpdate: number | null;
  step: "tcp" | "auth" | "probe" | null;
}

export interface LivePoint {
  t: number;
  hz: number | null;
  tel: number | null;
  match: number | null;
}

export interface LiveState {
  view: LiveView | null;
  track: TrackPoint[];
  history: LivePoint[];
}

export interface Toast {
  id: number;
  kind: "success" | "error" | "info" | "warn";
  title: string;
  body?: string;
  ttl: number;
}

interface State {
  // settings
  lang: Lang;
  theme: Theme;
  // session
  page: Page;
  selected: string | null;
  appInfo: AppInfo | null;
  profiles: ProfileView[];
  boards: Record<string, BoardRuntime>;
  live: Record<string, LiveState>;
  downloads: Record<string, DownloadProgress & { label: string; board: string }>;
  boardUi: BoardUi | null;
  actionRequest: { boardKey: string; action: Action; onDone?: (out: ActionOutcome) => void } | null;
  toasts: Toast[];
  /** The new-board wizard: open (full screen), minimized while a page is used for one of its steps, or closed. */
  wizard: { id: string | null; minimized: boolean } | null;
  /** The new board's password, kept in this window's memory only (never saved by the wizard). */
  wizardSecret: string;
  /** Boards shut down or restarted from here, by profile: shown as such, never as a connection error. */
  power: Record<string, { op: "poweroff" | "reboot"; at: number }>;
  markPower(key: string, op: "poweroff" | "reboot"): void;
  /** The last board search (the dialog's or the one that runs by itself): who answers where. */
  lastScan: BoardScan | null;
  setLastScan(s: BoardScan): void;
  // actions
  setLang(l: Lang): void;
  setTheme(t: Theme): void;
  go(p: Page): void;
  setBoardUi(ui: BoardUi | null): void;
  select(key: string | null): void;
  init(): Promise<void>;
  loadProfiles(): Promise<void>;
  connect(profileId: string, password?: string | null): Promise<ConnectResult | null>;
  disconnect(key: string): Promise<void>;
  refresh(key: string, full?: boolean): Promise<void>;
  applySnapshot(key: string, snap: Snapshot): void;
  applyLive(key: string, view: LiveView): void;
  clearLive(key: string): void;
  trackDownload(id: string, label: string, board: string): void;
  requestAction(boardKey: string, action: Action, onDone?: (out: ActionOutcome) => void): void;
  closeAction(): void;
  applyDownload(p: DownloadProgress): void;
  dismissDownload(id: string): void;
  toast(t: Omit<Toast, "id" | "ttl"> & { ttl?: number }): void;
  dismiss(id: number): void;
  openWizard(id?: string | null): void;
  minimizeWizard(): void;
  restoreWizard(): void;
  closeWizard(): void;
  setWizardSecret(s: string): void;
}

const HISTORY = 120;
let toastId = 0;

function point(s: Snapshot): HistPoint {
  return {
    t: s.at_unix,
    cpu: s.health.cpu_pct,
    gpu: s.health.gpu_load_pct,
    mem: s.health.mem_used_pct,
    temp: s.health.max_temp_c,
    power: s.health.power_w,
  };
}

export const useStore = create<State>()(
  persist(
    (set, get) => ({
      lang: "fa",
      theme: "dark",
      page: "status",
      selected: null,
      appInfo: null,
      profiles: [],
      boards: {},
      live: {},
      downloads: {},
      boardUi: null,
      actionRequest: null,
      toasts: [],
      wizard: null,
      wizardSecret: "",
      power: {},
      lastScan: null,
      setLastScan(lastScan) {
        set({ lastScan });
      },
      markPower(key, op) {
        set({ power: { ...get().power, [key]: { op, at: Date.now() / 1000 } } });
      },

      setLang: (lang) => set({ lang }),
      setTheme: (theme) => set({ theme }),
      go: (page) => set({ page }),
      setBoardUi: (boardUi) => set({ boardUi }),
      select: (selected) => set({ selected }),

      async init() {
        try {
          const appInfo = await api.appInfo();
          set({ appInfo });
        } catch {
          /* the shell still works without it */
        }
        await get().loadProfiles();
        await api.onSnapshot((key, snap) => get().applySnapshot(key, snap));
        await api.onLive((key, view) => get().applyLive(key, view));
        await api.onDownload((p) => get().applyDownload(p));
        await api.onBoardEvent((e) => {
          const b = get().boards[e.board_key];
          if (!b) return;
          if (e.state === "closed") {
            const boards = { ...get().boards };
            delete boards[e.board_key];
            set({ boards, selected: get().selected === e.board_key ? null : get().selected });
            return;
          }
          set({ boards: { ...get().boards, [e.board_key]: { ...b, state: e.state, error: e.error ?? null } } });
        });
      },

      async loadProfiles() {
        try {
          set({ profiles: await api.listProfiles() });
        } catch (e) {
          get().toast({ kind: "error", title: asError(e).message });
        }
      },

      async connect(profileId, password) {
        const key = profileId;
        const prev = get().boards[key];
        set({
          boards: {
            ...get().boards,
            [key]: {
              key,
              profileId,
              state: "connecting",
              snapshot: prev?.snapshot ?? null,
              history: prev?.history ?? [],
              error: null,
              observation: null,
              fingerprint: null,
              lastUpdate: prev?.lastUpdate ?? null,
              step: "tcp",
            },
          },
        });
        try {
          const r = await api.connect(profileId, password);
          const b = get().boards[key];
          set({
            boards: {
              ...get().boards,
              [r.board_key]: {
                ...b,
                key: r.board_key,
                state: "connected",
                snapshot: r.snapshot,
                history: [...(b?.history ?? []), point(r.snapshot)].slice(-HISTORY),
                observation: r.observation,
                fingerprint: r.host_key?.fingerprint ?? null,
                lastUpdate: Date.now() / 1000,
                step: null,
                error: null,
              },
            },
            selected: r.board_key,
          });
          if (get().power[key]) {
            const power = { ...get().power };
            delete power[key];
            set({ power });
          }
          await get().loadProfiles();
          return r;
        } catch (e) {
          const err = asError(e);
          const b = get().boards[key];
          set({ boards: { ...get().boards, [key]: { ...b, state: "error", error: err, step: null } } });
          return null;
        }
      },

      async disconnect(key) {
        try {
          await api.disconnect(key);
        } finally {
          const boards = { ...get().boards };
          delete boards[key];
          set({ boards, selected: get().selected === key ? null : get().selected });
        }
      },

      async refresh(key, full = false) {
        const b = get().boards[key];
        if (!b) return;
        set({ boards: { ...get().boards, [key]: { ...b, state: "refreshing" } } });
        try {
          const snap = await api.refresh(key, full);
          get().applySnapshot(key, snap);
        } catch (e) {
          const cur = get().boards[key];
          if (cur) set({ boards: { ...get().boards, [key]: { ...cur, state: "error", error: asError(e) } } });
        }
      },

      applySnapshot(key, snap) {
        const b = get().boards[key];
        if (!b) return;
        const pw = get().power[key];
        if (pw?.op === "reboot" && Date.now() / 1000 - pw.at > 20) {
          const power = { ...get().power };
          delete power[key];
          set({ power });
          get().toast({ kind: "success", title: (get().lang === "fa" ? fa : en).ux.power.back });
        }
        set({
          boards: {
            ...get().boards,
            [key]: {
              ...b,
              state: "connected",
              snapshot: snap,
              error: null,
              history: [...b.history, point(snap)].slice(-HISTORY),
              lastUpdate: Date.now() / 1000,
            },
          },
        });
      },

      applyLive(key, view) {
        const cur = get().live[key] ?? { view: null, track: [], history: [] };
        const track = view.new_points.length ? [...cur.track, ...view.new_points].slice(-6000) : cur.track;
        const history = [...cur.history, { t: Date.now() / 1000, hz: view.mohajer_hz, tel: view.telemetry_hz, match: view.match_ratio }].slice(-1200);
        set({ live: { ...get().live, [key]: { view, track, history } } });
      },
      requestAction(boardKey, action, onDone) {
        set({ actionRequest: { boardKey, action, onDone } });
      },
      closeAction() {
        set({ actionRequest: null });
      },
      trackDownload(id, label, board) {
        const empty: DownloadProgress = {
          id, state: "listing", files_total: 0, files_done: 0, files_skipped: 0, bytes_total: 0, bytes_done: 0,
          current: null, rate_bps: 0, eta_s: null, dest: "", error: null, verify_done: 0, verify_total: 0, verified: null, mismatches: [],
        };
        set({ downloads: { ...get().downloads, [id]: { ...empty, ...get().downloads[id], label, board } } });
      },
      applyDownload(p) {
        const cur = get().downloads[p.id];
        set({ downloads: { ...get().downloads, [p.id]: { label: cur?.label ?? p.id, board: cur?.board ?? "", ...p } } });
      },
      dismissDownload(id) {
        const d = { ...get().downloads };
        delete d[id];
        set({ downloads: d });
      },
      clearLive(key) {
        const live = { ...get().live };
        delete live[key];
        set({ live });
      },

      toast(t) {
        const id = ++toastId;
        const ttl = t.ttl ?? (t.kind === "error" ? 9000 : 4500);
        set({ toasts: [...get().toasts, { ...t, id, ttl }] });
        window.setTimeout(() => get().dismiss(id), ttl);
      },
      dismiss(id) {
        set({ toasts: get().toasts.filter((x) => x.id !== id) });
      },
      openWizard(id = null) {
        set({ wizard: { id, minimized: false } });
      },
      minimizeWizard() {
        const w = get().wizard;
        if (w) set({ wizard: { ...w, minimized: true } });
      },
      restoreWizard() {
        const w = get().wizard;
        if (w) set({ wizard: { ...w, minimized: false } });
      },
      closeWizard() {
        set({ wizard: null });
      },
      setWizardSecret(wizardSecret) {
        set({ wizardSecret });
      },
    }),
    {
      name: "basir-station-settings",
      partialize: (s) => ({ lang: s.lang, theme: s.theme }),
    },
  ),
);

export function useBoard(): BoardRuntime | null {
  return useStore((s) => (s.selected ? s.boards[s.selected] ?? null : null));
}
