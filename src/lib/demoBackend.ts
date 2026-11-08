// The demo backend for UI development in a plain browser: boards whose snapshots the Rust core computed
// ahead of time (src/demo/snapshots.json, from `cargo run --example demo_snapshots`). It never ships in
// the installed app (api.ts loads it only when there is no Tauri).

import { type Backend, type BoardEvent, canonical } from "./api";
import { lineDiff, sectionsOf, setValue } from "./demoCfgEdit";
import { colsOf, compare, holesOf, rlAnd, rlSub, tile2lat, tile2lon, zoomsOf } from "./maps";
import { DEMO_NEW_BOARD, DemoWizard } from "./demoWizard";
import type {
  Action,
  ActionOutcome,
  AppInfo,
  CfgDiff,
  Compatibility,
  ConfigSettings,
  ConfigSummary,
  ConnectResult,
  CameraReady,
  FlashInfo,
  FlashPlan,
  Setup,
  SetupFix,
  SoftwarePlan,
  CopyPreset,
  Coverage,
  DemSource,
  Holes,
  ImportedArea,
  MapCopy,
  MapCopyProgress,
  MapFault,
  MapScan,
  MapSide,
  Region,
  Runs,
  SavedArea,
  Verification,
  Waypoints,
  TileIndex,
  ZoomCompare,
  ZoomIndex,
  DownloadProgress,
  ErrorInfo,
  Found,
  BoardFound,
  BoardNet,
  BoardScan,
  DirSize,
  HilPreflight,
  HilVerification,
  HilCheck,
  HilSource,
  ArchiveView,
  ConfigsView,
  PathStat,
  KeyChange,
  KnownBoard,
  LiveView,
  GroundView,
  ReplayCmd,
  ReplayInfo,
  ReplaySource,
  TrailPt,
  LocalNet,
  LogTail,
  Plan,
  Profile,
  ProfileView,
  RecordingRoot,
  Snapshot,
  ArchivePlan,
  CarrierId,
  FlashRequest,
  JobProgress,
  PrepareRequest,
  WizardState,
} from "./types";

interface DemoBoardData {
  id: string;
  name: string;
  host: string;
  snapshot: Snapshot;
  compat: Record<string, Compatibility>;
  plans: Record<string, Plan>;
  /** The settings form of every config whose text the demo has, without pending changes. */
  settings: Record<string, ConfigSettings>;
  preflights: Record<string, HilPreflight>;
  recordings_first: RecordingRoot[];
  recordings_full: RecordingRoot[];
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** The keys a serial-HIL config keeps for itself (station-core `configs::DATA_SOURCE_KEYS`). */
const DATA_SOURCE_KEYS = ["data.file", "data.images_dir", "data.format", "data.min_frame_index", "data.serial_full_file", "hil_camera_serial.enabled", "map.tiles_root", "map.dem_path"];
const HIL_HEADER = (flight: string) =>
  `# BASIR Station: serial HIL config, made from ${flight} (recorded frames instead of the live camera).\n# It differs from that config only in data.file, data.images_dir, data.format, data.min_frame_index, hil_camera_serial.enabled,\n# map.tiles_root and map.dem_path; BASIR Station writes every other key into both.\n`;
const stampNow = () => new Date().toISOString().replace(/[-:]/g, "").replace("T", "-").slice(0, 15);
interface DemoGround {
  info: ReplayInfo;
  run: NonNullable<GroundView["run"]>;
  feed: GroundView["feed"];
  marks: [number, number][];
  duration: number;
  views: { at: number; v: Record<string, unknown> }[];
}

export class BrowserBackend implements Backend {
  readonly kind = "browser" as const;
  private data: Promise<{ boards: DemoBoardData[] }> = import("../demo/snapshots.json").then((m) => m.default as unknown as { boards: DemoBoardData[] });
  private snapCbs = new Set<(k: string, s: Snapshot) => void>();
  private timers = new Map<string, number>();
  private analyzed = new Map<string, Set<string>>();
  private tick = 0;
  private wiz = new DemoWizard();
  /** The board the wizard flashed, once it was saved (it shows the troubled demo board's data). */
  private newBoard: Profile | null = null;
  private planned = new Map<string, Action>();
  private steps = new Map<string, number>();
  /** What the demo "deleted": recordings and configs disappear from its listings. */
  private gone = new Set<string>();
  /** What the demo set aside from the config folders (a clean-up), by archive path. */
  private archives = new Map<string, ArchiveView & { moved: string[] }>();
  private scanStop = false;

  private async board(key: string): Promise<DemoBoardData> {
    const id = key === DEMO_NEW_BOARD ? "demo-troubled" : key;
    const b = (await this.data).boards.find((x) => x.id === id);
    if (!b) throw { code: "session.not_connected", message: key } as ErrorInfo;
    return b;
  }

  private live(s: Snapshot): Snapshot {
    // keep the demo moving: CPU, GPU and temperature drift like a working board
    this.tick += 1;
    const t = this.tick;
    const w = (base: number | null, amp: number, period: number, lo = 0, hi = 100) =>
      base == null ? null : Math.min(hi, Math.max(lo, base + amp * Math.sin((t / period) * Math.PI * 2)));
    const h = { ...s.health };
    h.cpu_pct = w(s.health.cpu_pct, 14, 9);
    h.gpu_load_pct = w(s.health.gpu_load_pct, 18, 7);
    h.max_temp_c = w(s.health.max_temp_c, 1.6, 13, 0, 120);
    h.power_w = w(s.health.power_w, 1.1, 5, 0, 60);
    h.cpu_cores_pct = s.health.cpu_cores_pct.map((c, i) => w(c, 18, 6 + i) ?? 0);
    const report = { ...s.report };
    if (this.gone.size && report.builds) {
      const gone = (dir: string, n: string) => this.gone.has(`${dir}/config/${n}`);
      report.builds = {
        ...report.builds,
        builds: report.builds.builds.map((b) => ({
          ...b,
          configs: b.configs.filter((c) => !this.gone.has(c.path)),
          config_backups: (b.config_backups ?? []).filter((n) => !gone(b.real ?? b.path, n)),
          config_dirs: (b.config_dirs ?? []).filter((d) => !gone(b.real ?? b.path, d.name)),
        })),
      };
    }
    let configs: ConfigsView = s.configs;
    let readiness = s.readiness;
    if (configs && (this.gone.size || this.archives.size)) {
      const extras = configs.extras.filter((e) => !this.gone.has(e.path));
      configs = { ...configs, extras, tidy: extras.length > 0, archives: [...this.archives.values()].map(({ moved: _m, ...a }) => a).concat(configs.archives) };
      const here = extras.filter((e) => e.build === configs.build);
      readiness = {
        ...readiness,
        checks: readiness.checks.map((c) =>
          c.id === "configs" ? { ...c, state: here.length || !configs.flight ? "warn" : "ok", params: { ...c.params, extras: here.length, configs: here.filter((e) => e.kind === "config").length } } : c,
        ),
      };
    }
    if (report.identity) {
      report.identity = { ...report.identity, uptime_s: (report.identity.uptime_s ?? 0) + t * 3, time_unix: (report.identity.time_unix ?? 0) + t * 3 };
    }
    return { ...s, at_unix: Date.now() / 1000, health: h, report, configs, readiness };
  }

  appInfo = async (): Promise<AppInfo> => ({
    version: "0.2.0",
    probe_version: "1.1.0",
    platform: "browser",
    data_dir: "—",
    log_dir: "—",
    demo_only: true,
    demo: true,
  });

  listProfiles = async (): Promise<ProfileView[]> => [
    ...(this.newBoard ? [{ demo: true, has_password: true, profile: this.newBoard }] : []),
    ...(await this.data).boards.map((b) => ({
      demo: true,
      has_password: false,
      profile: {
        id: b.id,
        name: b.name,
        host: b.host,
        port: 22,
        user: "vns",
        auth: "password" as const,
        key_path: null,
        expected_serial: null,
        notes: "",
        created_unix: 0,
        last_serial: b.snapshot.report.identity?.serial ?? null,
        last_hostname: b.snapshot.report.identity?.hostname ?? null,
        last_seen_unix: null,
      },
    })),
  ];

  saveProfile = async (p: Profile) => {
    if (p.id && p.id !== DEMO_NEW_BOARD) return p;
    this.newBoard = { ...p, id: DEMO_NEW_BOARD, name: p.name || p.host, created_unix: Date.now() / 1000 };
    return this.newBoard;
  };
  deleteProfile = async () => {};
  knownBoards = async (): Promise<KnownBoard[]> =>
    (await this.data).boards.map((b) => ({
      serial: b.snapshot.report.identity?.serial ?? "",
      hostname: b.snapshot.report.identity?.hostname ?? null,
      model: null,
      fingerprints: ["SHA256:demo"],
      first_seen_unix: Date.now() / 1000 - 86400 * 9,
      last_seen_unix: Date.now() / 1000,
      last_address: `${b.host}:22`,
      label: null,
    }));
  localNetworks = async (): Promise<LocalNet[]> => [{ iface: "eth0", addr: "10.0.0.10", prefix: 24 }];

  private scanCbs = new Set<(d: number, t: number) => void>();
  scan = async (): Promise<Found[]> => {
    for (let i = 1; i <= 10; i++) {
      await sleep(120);
      this.scanCbs.forEach((cb) => cb(i * 25, 253));
    }
    return [
      { ip: "10.0.0.2", port: 22, banner: "SSH-2.0-OpenSSH_8.9p1 Ubuntu-3ubuntu0.13", rtt_ms: 1, via: "enp3s0" },
      { ip: "10.0.0.3", port: 22, banner: "SSH-2.0-OpenSSH_8.9p1 Ubuntu-3ubuntu0.13", rtt_ms: 1, via: "enp3s0", known_serial: "1423125011012", known_hostname: "vns" },
    ];
  };

  /** A computer wired to the boards on enp3s0 (10.0.0.10), with Wi-Fi and Docker beside it. */
  boardNet = async (): Promise<BoardNet> => ({
    links: [{ iface: "enp3s0", addr: "10.0.0.10", prefix: 24 }],
    ifaces: [
      { name: "docker0", addrs: ["172.17.0.1/16"], wired: false, why_not: "virtual" },
      { name: "enp3s0", addrs: ["10.0.0.10/24"], wired: true, why_not: null },
      { name: "wlo1", addrs: ["192.168.100.20/24"], wired: false, why_not: "wireless" },
    ],
  });

  scanBoards = async (): Promise<BoardScan> => {
    this.scanStop = false;
    for (let i = 1; i <= 10 && !this.scanStop; i++) {
      await sleep(150);
      this.scanCbs.forEach((cb) => cb(i * 25, 253));
    }
    const banner = "SSH-2.0-OpenSSH_8.9p1 Ubuntu-3ubuntu0.13";
    const base = { port: 22, banner, rtt_ms: 1, via: "enp3s0", shared_key: false };
    // the 10.0.0.3 slot holds vns now (its own host key): vns-03, saved on the same address, is not there
    const found: BoardFound[] = [
      { ...base, ip: "10.0.0.3", fingerprint: "SHA256:demo-vns", known_serial: "1423125011012", known_hostname: "vns", known_by: "host_key", profile_id: "demo-vns", identity: null, jetson: true },
      {
        ...base,
        ip: "10.0.0.7",
        fingerprint: "SHA256:demo-new",
        known_serial: "1423125019999",
        known_hostname: "vns-04",
        known_by: "login",
        profile_id: null,
        identity: { user: "vns", auth: "agent", key_path: null, hostname: "vns-04", serial: "1423125019999", model: "NVIDIA Jetson Orin Nano Engineering Reference Developer Kit Super" },
        jetson: true,
      },
      { ...base, ip: "10.0.0.20", banner: "SSH-2.0-dropbear_2020.81", fingerprint: "SHA256:other", known_serial: null, known_hostname: null, known_by: null, profile_id: null, identity: null, jetson: false },
    ];
    const net = await this.boardNet();
    const saved = (await this.listProfiles()).map((v) => {
      const here = found.find((d) => d.ip === v.profile.host);
      const mine = v.profile.last_serial;
      const state = !here ? "absent" : here.known_serial && here.known_serial === mine ? "here" : here.known_serial && mine ? "other_board" : mine ? "unknown_device" : "unconfirmed";
      const other = state !== "here" && here?.known_serial ? here : null;
      return { profile_id: v.profile.id, state, other_serial: other?.known_serial ?? null, other_hostname: other?.known_hostname ?? null, other_profile_id: other?.profile_id ?? null, seen_at: null } as BoardScan["saved"][number];
    });
    return { ...net, found, saved, searched: true };
  };
  cancelScan = async () => {
    this.scanStop = true;
  };
  recordingSizes = async (boardKey: string, paths: string[]): Promise<DirSize[]> => {
    const b = await this.board(boardKey);
    await sleep(400);
    const all = b.recordings_first.flatMap((r) => r.items).map((i) => i.entry);
    return paths.flatMap((p) => {
      const e = all.find((x) => x.path === p);
      if (!e) return [];
      const files = Object.values(e.files).reduce((a, n) => a + n, 0);
      const images = e.images + (e.ir_images ?? 0);
      return [{ path: p, exists: true, bytes: files + images * 182_000, files: Object.keys(e.files).length + images, images, newest_age_s: 86400, complete: true }];
    });
  };
  /** The plans of the power and removal actions, made here as the core makes them. */
  private async uxPlan(boardKey: string, action: Action): Promise<Plan | null> {
    const b = await this.board(boardKey);
    const id = b.snapshot.report.identity;
    const plan = (steps: Plan["steps"], notes: Plan["notes"]): Plan => ({
      id: `demo-${Date.now()}`, action, serial: id?.serial ?? null, hostname: id?.hostname ?? null, needs_sudo: steps.some((x) => x.kind === "sudo"), steps, notes,
    });
    if (action.kind === "power") {
      const units = (b.snapshot.report.services?.units ?? []).filter((u) => ["basir-hil.service", "basir-bridge.service", "camera_logger.service"].includes(u.name ?? "") && u.active === "active").map((u) => u.name ?? "");
      const stop = units.map((u) => (u === "basir-bridge.service" ? "{ timeout 5 systemctl stop basir-bridge.service || systemctl kill --signal=SIGKILL basir-bridge.service; }" : `systemctl stop ${u}`)).join("; ");
      return plan(
        [
          ...(units.length ? [{ kind: "sudo" as const, what: "stop_basir", command: stop }] : []),
          { kind: "sudo", what: action.op, command: `sync; systemd-run --on-active=3 --unit=basir-station-${action.op}-$(date +%s) systemctl ${action.op}` },
        ],
        [{ code: `power.${action.op}`, params: { units } }, { code: "power.mohajer_live", params: {} }],
      );
    }
    if (action.kind === "delete_recordings") {
      const roots = b.recordings_first;
      const sizes = await this.recordingSizes(boardKey, action.paths);
      const steps: Plan["steps"] = [];
      let bytes = 0;
      let images = 0;
      for (const p of action.paths) {
        const root = roots.find((r) => r.items.some((i) => i.entry.path === p));
        const it = root?.items.find((i) => i.entry.path === p);
        const sz = sizes.find((x) => x.path === p);
        if (!root || !it || !sz) continue;
        bytes += sz.bytes;
        images += sz.images;
        steps.push({ kind: "delete_dir", path: p, root: root.root, what: it.entry.kind, bytes: sz.bytes, files: sz.files, images: sz.images, measured: true });
      }
      if (!steps.length) throw { code: "other", message: "nothing to delete" } as ErrorInfo;
      return plan(steps, [{ code: "delete.permanent", params: { count: steps.length, bytes, images } }]);
    }
    if (action.kind === "delete_configs") {
      if (action.configs.includes(b.snapshot.active?.config_real ?? "")) throw { code: "other", message: "the running config cannot be deleted" } as ErrorInfo;
      const stamp = new Date().toISOString().replace(/[-:]/g, "").replace("T", "-").slice(0, 15);
      const dirs = new Set<string>();
      const steps: Plan["steps"] = action.configs.map((c) => {
        const dir = c.slice(0, c.lastIndexOf("/"));
        dirs.add(`${dir}/.deleted_${stamp}`);
        return { kind: "trash_file", path: c, dst: `${dir}/.deleted_${stamp}/${c.split("/").pop()}` };
      });
      return plan(steps, [{ code: "configs.trash", params: { count: steps.length, dirs: [...dirs] } }]);
    }
    return null;
  }

  connect = async (profileId: string): Promise<ConnectResult> => {
    const b = await this.board(profileId);
    await sleep(650);
    const snap = this.live(b.snapshot);
    if (!this.timers.has(profileId)) {
      const id = window.setInterval(() => {
        const s = this.live(b.snapshot);
        this.snapCbs.forEach((cb) => cb(profileId, s));
      }, 3000);
      this.timers.set(profileId, id);
    }
    return {
      board_key: profileId,
      host_key: { algorithm: "ssh-ed25519", fingerprint: "SHA256:demo", openssh: "" },
      observation: { key: { kind: "known" }, slot: { kind: "same" }, pin_mismatch: null },
      snapshot: snap,
    };
  };

  disconnect = async (boardKey: string) => {
    const id = this.timers.get(boardKey);
    if (id) window.clearInterval(id);
    this.timers.delete(boardKey);
  };

  refresh = async (boardKey: string) => {
    await sleep(300);
    return this.live((await this.board(boardKey)).snapshot);
  };

  readConfig = async (boardKey: string, path: string): Promise<ConfigSummary> => {
    const b = await this.board(boardKey);
    const r = b.snapshot.report;
    const all = [...(r.configs ?? []), ...(r.builds?.builds ?? []).flatMap((x) => x.configs)];
    const full = all.find((c) => c.path === path && c.text);
    if (full) return full;
    const summary = all.find((c) => c.path === path);
    if (summary) return { ...summary, text: null };
    throw { code: "other", message: path } as ErrorInfo;
  };

  compat = async (boardKey: string, _configPath: string, build: string): Promise<Compatibility> => {
    const b = await this.board(boardKey);
    return b.compat[build] ?? { unknown_keys: [], unknown_sections: [], defaulted_keys: [] };
  };

  diff = async (boardKey: string, a: string, b: string): Promise<CfgDiff> => {
    const ca = await this.readConfig(boardKey, a);
    const cb = await this.readConfig(boardKey, b);
    const ka = ca.kv ?? {};
    const kb = cb.kv ?? {};
    const d: CfgDiff = { changed: [], added: [], removed: [] };
    for (const [k, v] of Object.entries(ka)) {
      if (!(k in kb)) d.removed.push([k, v]);
      else if (kb[k] !== v) d.changed.push([k, v, kb[k]]);
    }
    for (const [k, v] of Object.entries(kb)) if (!(k in ka)) d.added.push([k, v]);
    return d;
  };

  configSettings = async (boardKey: string, configPath: string, changes: KeyChange[]): Promise<ConfigSettings> => {
    const b = await this.board(boardKey);
    const base = b.settings?.[configPath];
    if (!base) throw { code: "demo.plan", message: configPath } as ErrorInfo;
    // the demo cannot re-check the settings; it keeps the board's checks and lists what would change
    const values = new Map(base.groups.flatMap((g) => g.settings.map((x) => [x.key, x.value] as const)));
    const changed = changes.map((c) => ({ key: c.key, value: c.value.trim() })).filter((c) => values.get(c.key) !== c.value);
    return { ...base, changes: changed };
  };

  /** Is a path on the demo board: what its probe listed (configs' paths, tiles, DEM, datasets, recordings). */
  private known(s: Snapshot, path: string): PathStat {
    const r = s.report;
    const p = path.replace(/\/$/, "");
    const blank = { path, size: null, entries: null, mtime: null };
    for (const c of [...(r.configs ?? []), ...(r.builds?.builds ?? []).flatMap((b) => b.configs)]) {
      const x = (c.paths ?? []).find((q) => q.path.replace(/\/$/, "") === p);
      if (x) return { ...blank, exists: x.exists, kind: x.key === "data.file" || x.key === "map.dem_path" ? "file" : "dir" };
    }
    const t = r.data?.tiles.find((x) => x.root.replace(/\/$/, "") === p);
    if (t) return { ...blank, exists: t.exists, kind: "dir" };
    const d = r.data?.dem.find((x) => x.path === p);
    if (d) return { ...blank, exists: d.exists, kind: "file" };
    for (const root of r.runs ?? []) {
      for (const e of root.runs) {
        if (e.path === p) return { ...blank, exists: true, kind: "dir" };
        if (p.startsWith(`${e.path}/`) && Object.keys(e.files).includes(p.slice(e.path.length + 1))) return { ...blank, exists: true, kind: "file" };
      }
    }
    return { ...blank, exists: false, kind: null };
  }

  serialHilCheck = async (boardKey: string, source: HilSource): Promise<HilCheck> => {
    const b = await this.board(boardKey);
    await sleep(400);
    const s = b.snapshot;
    const cur = s.configs.hil ?? s.configs.flight;
    const rec = source.recording ?? null;
    const file = rec ? null : (source.data_file ?? cur?.data_file ?? null);
    const images = rec ? null : (source.images_dir ?? cur?.images_dir ?? null);
    const tiles = source.tiles_root ?? cur?.tiles_root ?? null;
    const dem = source.dem_path ?? cur?.dem_path ?? null;
    const stats = [file, images, tiles, dem].filter((x): x is string => !!x).map((p) => this.known(s, p));
    const target = rec ?? file;
    const coverage = (s.report.coverage ?? []).find((c) => c.path === target) ?? null;
    return { stats, coverage };
  };

  /** The demo's plans of the two configs: a clean-up, an archive brought back, the serial-HIL config made. */
  private async configsPlan(boardKey: string, action: Action): Promise<Plan | null> {
    const b = await this.board(boardKey);
    const s = this.live(b.snapshot);
    const id = s.report.identity;
    const plan = (steps: Plan["steps"], notes: Plan["notes"]): Plan => ({ id: `demo-${Date.now()}`, action, serial: id?.serial ?? null, hostname: id?.hostname ?? null, needs_sudo: steps.some((x) => x.kind === "sudo"), steps, notes });
    const moj = (build: string) => {
      const bd = s.report.builds?.builds.find((x) => x.name === build);
      const dir = bd?.real ?? bd?.path ?? "";
      return dir.slice(0, dir.lastIndexOf("/"));
    };
    if (action.kind === "tidy_configs") {
      const extras = s.configs.extras.filter((e) => !action.builds.length || action.builds.includes(e.build) || action.builds.some((w) => s.report.builds?.builds.find((x) => x.name === w)?.alias_of === e.build));
      if (!extras.length) throw { code: "other", message: "every config folder holds only its two configs" } as ErrorInfo;
      const stamp = stampNow();
      const dirs = [...new Set(extras.map((e) => `${moj(e.build)}/.config_archive/${e.build}_${stamp}`))];
      const steps: Plan["steps"] = extras.map((e) => ({ kind: "archive_move", path: e.path, dst: `${moj(e.build)}/.config_archive/${e.build}_${stamp}/${e.name}`, what: e.kind }));
      const kept = [...new Set(extras.map((e) => e.build))].map((bn) => ({
        code: "configs.kept",
        params: { build: bn, configs: (s.report.builds?.builds.find((x) => x.name === bn)?.configs ?? []).filter((c) => !extras.some((e) => e.path === c.path)).map((c) => c.name) },
      }));
      return plan(steps, [{ code: "configs.archive", params: { count: steps.length, configs: extras.filter((e) => e.kind === "config").length, dirs } }, ...kept]);
    }
    if (action.kind === "restore_configs") {
      const a = this.archives.get(action.archive);
      if (!a || !a.build) throw { code: "demo.plan", message: action.archive } as ErrorInfo;
      const dir = s.report.builds?.builds.find((x) => x.name === a.build);
      const cdir = `${dir?.real ?? dir?.path}/config`;
      const steps: Plan["steps"] = a.moved.map((p) => ({ kind: "archive_move", path: `${a.path}/${p.split("/").pop()}`, dst: `${cdir}/${p.split("/").pop()}`, what: p.endsWith(".cfg") ? "config" : (p.split("/").pop() ?? "").startsWith(".deleted_") ? "folder" : "backup" }));
      steps.push({ kind: "remove_empty_dir", path: a.path });
      return plan(steps, [{ code: "configs.restore", params: { count: a.moved.length, build: a.build, archive: a.name } }]);
    }
    if (action.kind === "make_serial_hil") {
      const f = s.configs.flight;
      if (!f) throw { code: "other", message: "no flight config" } as ErrorInfo;
      const flight = await this.readConfig(boardKey, f.path);
      const h = s.configs.hil;
      const old = h ? await this.readConfig(boardKey, h.path) : null;
      const kvOf = (c: ConfigSummary | null) => c?.kv ?? {};
      const cur = h ? kvOf(old) : kvOf(flight);
      let file = cur["data.file"] ?? "";
      let images = cur["data.images_dir"] ?? "";
      const extra: [string, string, string][] = [];
      const steps: Plan["steps"] = [];
      if (action.recording) {
        const entry = (s.report.runs ?? []).flatMap((r) => r.runs).find((e) => e.path === action.recording);
        if (!entry) throw { code: "other", message: action.recording } as ErrorInfo;
        if (entry.kind === "logger") {
          file = `${entry.path}/timestamps.txt`;
          images = entry.path;
        } else {
          file = `${entry.path}/timestamps_hil.txt`;
          images = `${entry.path}/frames`;
          steps.push({ kind: "make_dataset", run: entry.path, dst: file });
        }
        extra.push(["data", "format", "new"], ["data", "min_frame_index", "0"]);
      } else {
        file = action.data_file ?? file;
        images = action.images_dir ?? images;
      }
      const tiles = action.tiles_root ?? cur["map.tiles_root"] ?? "";
      const dem = action.dem_path ?? cur["map.dem_path"] ?? "";
      let text = flight.text ?? "";
      for (const [sec, key, val] of [["data", "file", file], ["data", "images_dir", images], ["hil_camera_serial", "enabled", "false"], ["map", "tiles_root", tiles], ["map", "dem_path", dem], ...extra] as [string, string, string][]) {
        text = setValue(text, sec, key, val);
      }
      text = HIL_HEADER(f.name) + text;
      const path = h?.path ?? `${f.path.slice(0, f.path.lastIndexOf("/"))}/serial_hil_dataset.cfg`;
      if (old?.text === text) throw { code: "other", message: `${h?.name ?? "serial_hil_dataset.cfg"} is in step with ${f.name} already` } as ErrorInfo;
      steps.push(old?.text ? { kind: "edit_file", path, md5: "demo", diff: lineDiff(old.text, text) } : { kind: "create_file", path, preview: lineDiff("", text, 0).slice(0, 40) });
      const chose = !!(action.recording || action.data_file || action.images_dir || action.tiles_root || action.dem_path);
      const notes: Plan["notes"] = [{ code: h ? (chose ? "hil.remade" : "hil.resync") : "hil.made", params: { flight: f.name, config: path.split("/").pop(), data_file: file, images_dir: images, tiles_root: tiles, dem_path: dem, keys: s.configs.sync?.differ.length ?? 0 } }];
      if (action.activate) {
        steps.push({ kind: "sudo", what: "restart", command: "systemctl restart basir-hil.service" });
        notes.push({ code: "hil.activated", params: { flight: f.name } });
      }
      return plan(steps, notes);
    }
    return null;
  }

  /** A plan for a config edit, made here as the core would make it (the demo holds no such plans). */
  private async configPlan(boardKey: string, action: Extract<Action, { kind: "set_config_values" }>): Promise<Plan> {
    const b = await this.board(boardKey);
    const c = await this.readConfig(boardKey, action.config);
    if (!c.text) throw { code: "demo.plan", message: action.config } as ErrorInfo;
    let text = c.text;
    const notes: Plan["notes"] = [];
    for (const ch of action.changes) {
      const dot = ch.key.lastIndexOf(".");
      const section = ch.key.slice(0, dot);
      const key = ch.key.slice(dot + 1);
      if (!(ch.key in (c.kv ?? {}))) notes.push({ code: sectionsOf(text).has(section) ? "config.new_key" : "config.new_section", params: { key: ch.key, section } });
      text = setValue(text, section, key, ch.value.trim());
    }
    const active = b.snapshot.active?.config_real === action.config;
    const steps: Plan["steps"] = [{ kind: "edit_file", path: action.config, md5: "demo", diff: lineDiff(c.text, text) }];
    // the board's flight config: the same keys go into its serial-HIL config, all but the data source
    const hil = b.snapshot.configs?.hil;
    if (action.sync !== false && hil && b.snapshot.configs.flight?.path === action.config) {
      const same = action.changes.filter((ch) => !DATA_SOURCE_KEYS.includes(ch.key));
      const h = await this.readConfig(boardKey, hil.path);
      if (same.length && h.text) {
        let ht = h.text;
        for (const ch of same) {
          const dot = ch.key.lastIndexOf(".");
          ht = setValue(ht, ch.key.slice(0, dot), ch.key.slice(dot + 1), ch.value.trim());
        }
        steps.push({ kind: "edit_file", path: hil.path, md5: "demo", diff: lineDiff(h.text, ht) });
        notes.push({ code: "sync.mirrored", params: { config: hil.name, keys: same.map((x) => x.key) } });
      }
      const own = action.changes.filter((ch) => DATA_SOURCE_KEYS.includes(ch.key));
      if (own.length) notes.push({ code: "sync.data_source_kept", params: { config: hil.name, keys: own.map((x) => x.key) } });
    }
    if (active && action.restart === false) notes.push({ code: "config.restart_later", params: {} });
    else if (active) steps.push({ kind: "sudo", what: "restart", command: "systemctl restart basir-hil.service" });
    const id = b.snapshot.report.identity;
    return { id: `demo-${Date.now()}`, action, serial: id?.serial ?? null, hostname: id?.hostname ?? null, needs_sudo: steps.some((x) => x.kind === "sudo"), steps, notes };
  }

  tailLog = async (boardKey: string, path: string): Promise<LogTail> => {
    const b = await this.board(boardKey);
    const l = b.snapshot.report.logs?.find((x) => x.path === path) ?? b.snapshot.report.logs?.[0];
    return l ?? { path, size: 0, lines: [], error: null };
  };

  // ── recordings: listed unread, then read one by one, as on a real board
  private merged(b: DemoBoardData): RecordingRoot[] {
    const done = this.analyzed.get(b.id) ?? new Set<string>();
    const full = new Map(b.recordings_full.flatMap((r) => r.items.map((i) => [i.entry.path, i] as const)));
    const recPath = b.recordings_full.flatMap((r) => r.items).find((i) => i.recommended)?.entry.path;
    return b.recordings_first.map((root) => ({
      ...root,
      items: root.items.filter((it) => !this.gone.has(it.entry.path)).map((it) => {
        const f = done.has(it.entry.path) ? full.get(it.entry.path) : null;
        return f ? { ...f, recommended: f.entry.path === recPath } : it;
      }),
    }));
  }
  listRecordings = async (boardKey: string) => this.merged(await this.board(boardKey));
  analyzeRecording = async (boardKey: string, path: string) => {
    const b = await this.board(boardKey);
    await sleep(700 + Math.random() * 500);
    const set = this.analyzed.get(b.id) ?? new Set<string>();
    set.add(path);
    this.analyzed.set(b.id, set);
    return this.merged(b);
  };
  hilPreflight = async (boardKey: string, recording: string): Promise<HilPreflight> => {
    const b = await this.board(boardKey);
    await sleep(500);
    const p = b.preflights?.[recording];
    if (p) return p;
    throw { code: "not_found", message: recording } as ErrorInfo;
  };
  verifyHil = async (): Promise<HilVerification> => {
    await sleep(2200);
    const c = (id: string, state: "ok" | "warn", params: Record<string, unknown> = {}) => ({ id, state, params });
    return {
      ok: true,
      checks: [c("service_running", "ok"), c("config_loaded", "ok"), c("dataset_loaded", "ok", { frames: 79860 }), c("no_errors", "ok"), c("mohajer_waiting", "warn", { packets: 0 })],
    };
  };

  acceptHostKey = async () => {};
  // ── ground control: a recorded board run (src/demo/ground.json, written by the real core:
  // `cargo run -p station-core --example demo_ground`), played as the board's live view and as a replay
  private liveCbs = new Set<(k: string, v: LiveView) => void>();
  private liveTimers = new Map<string, number>();
  private groundData: Promise<DemoGround> = import("../demo/ground.json").then((m) => m.default as unknown as DemoGround);
  private replays = new Map<string, { t: number; playing: boolean; speed: number; last: number; cursor: number; timer: number; marksSent: boolean }>();
  private replaySeq = 0;

  /** The view of the demo run at `t` seconds into it; `from` is the view index already sent (its trail points too). */
  private groundAt(d: DemoGround, t: number, from: number): { view: LiveView; cursor: number } {
    let k = from;
    const trail: TrailPt[] = [];
    while (k + 1 < d.views.length && d.views[k + 1].at <= t) {
      k++;
      trail.push(...((d.views[k].v.trail as TrailPt[] | undefined) ?? []));
    }
    const base = d.views[Math.max(0, k)];
    const dt = Math.max(0, t - base.at);
    const g = { ...(base.v as unknown as GroundView), run: d.run, feed: d.feed, trail, reset: from < 0 };
    if (g.frame) g.frame = { ...g.frame, age_s: g.frame.age_s + dt };
    if (g.sent) g.sent = { ...g.sent, age_s: g.sent.age_s + dt };
    const view: LiveView = {
      streaming: true, since_unix: null, status: null, telemetry: null, status_age_s: null, telemetry_age_s: null, mohajer_hz: null,
      serial_kbps: null, invalid_per_s: null, telemetry_hz: null, match_ratio: null, phases: {}, messages: 0, error: null, ground: g,
    };
    return { view, cursor: k };
  }

  startLive = async (boardKey: string) => {
    if (this.liveTimers.has(boardKey)) return;
    const d = await this.groundData;
    let start = Date.now() / 1000;
    let cursor = -1;
    const id = window.setInterval(() => {
      let t = Date.now() / 1000 - start;
      if (t > d.duration) {
        start = Date.now() / 1000;
        t = 0;
        cursor = -1;
      }
      const r = this.groundAt(d, t, cursor);
      cursor = r.cursor;
      if (r.view.ground) r.view.ground = { ...r.view.ground, run: { ...d.run, alive: true }, feed: { ...d.feed, connected: true } };
      this.liveCbs.forEach((cb) => cb(boardKey, r.view));
    }, 100);
    this.liveTimers.set(boardKey, id);
  };
  stopLive = async (boardKey: string) => {
    const id = this.liveTimers.get(boardKey);
    if (id) window.clearInterval(id);
    this.liveTimers.delete(boardKey);
  };
  onLive = async (cb: (k: string, v: LiveView) => void) => {
    this.liveCbs.add(cb);
    return () => this.liveCbs.delete(cb);
  };
  replayOpen = async (source: ReplaySource): Promise<ReplayInfo> => {
    const d = await this.groundData;
    await sleep(400);
    const id = `demo-${++this.replaySeq}`;
    const st = { t: 0, playing: true, speed: 1, last: Date.now() / 1000, cursor: -1, timer: 0, marksSent: false };
    const key = `replay:${id}`;
    st.timer = window.setInterval(() => {
      const now = Date.now() / 1000;
      if (st.playing) st.t = Math.min(d.duration, st.t + (now - st.last) * st.speed);
      st.last = now;
      if (st.t >= d.duration) st.playing = false;
      const r = this.groundAt(d, st.t, st.cursor);
      st.cursor = r.cursor;
      const g = r.view.ground!;
      g.replay = { t: d.info.t0 + st.t, t0: d.info.t0, t1: d.info.t0 + d.duration, playing: st.playing, speed: st.speed, frames: d.views.length, marks: st.marksSent ? [] : d.marks };
      st.marksSent = true;
      this.liveCbs.forEach((cb) => cb(key, r.view));
    }, 100);
    this.replays.set(id, st);
    const name = source.kind === "local" ? source.path.split("/").pop() || d.info.name : source.dir.split("/").pop() || d.info.name;
    return { ...d.info, id, name, dir: source.kind === "local" ? source.path : source.dir, t1: d.info.t0 + d.duration };
  };
  replayControl = async (id: string, cmd: ReplayCmd) => {
    const st = this.replays.get(id);
    const d = await this.groundData;
    if (!st) throw { code: "not_found", message: id } as ErrorInfo;
    if (cmd.op === "play") {
      if (st.t >= d.duration) {
        st.t = 0;
        st.cursor = -1;
        st.marksSent = false;
      }
      st.playing = true;
    } else if (cmd.op === "pause") st.playing = false;
    else if (cmd.op === "speed") st.speed = cmd.x;
    else if (cmd.op === "seek") {
      // rebuilt from the start: the trail up to that moment comes in one view
      st.t = Math.max(0, Math.min(d.duration, cmd.t - d.info.t0));
      st.cursor = -1;
      st.marksSent = false;
    }
  };
  replayClose = async (id: string) => {
    const st = this.replays.get(id);
    if (st) window.clearInterval(st.timer);
    this.replays.delete(id);
  };
  tileUrl = () => null;

  // ── a copy that behaves like a real one: listing, copying, verifying, done
  private dlCbs = new Set<(p: DownloadProgress) => void>();
  startDownload = async (_b: string, sources: string[], dest: string, preset: CopyPreset): Promise<string> => {
    const id = `demo-dl-${Date.now()}`;
    const imgs = preset === "all" ? 64800 : 0;
    const files = (preset === "mohajer" ? 5 : 5) + imgs;
    const bytesTotal = preset === "mohajer" ? 198_000_000 : preset === "no_images" ? 224_000_000 : 21_400_000_000;
    const base: DownloadProgress = {
      id, state: "listing", files_total: 0, files_done: 0, files_skipped: 0, bytes_total: 0, bytes_done: 0, current: null,
      rate_bps: 0, eta_s: null, dest: `${dest}/${sources[0]?.split("/").pop() ?? ""}`, error: null, verify_done: 0, verify_total: 0, verified: null, mismatches: [],
    };
    const emit = (p: Partial<DownloadProgress>) => this.dlCbs.forEach((cb) => cb({ ...base, ...p }));
    emit({});
    void (async () => {
      await sleep(900);
      const rate = 62_000_000;
      const steps = 40;
      for (let i = 1; i <= steps; i++) {
        await sleep(120);
        const f = i / steps;
        emit({ state: "copying", files_total: files, files_done: Math.round(files * f), bytes_total: bytesTotal, bytes_done: Math.round(bytesTotal * f), rate_bps: rate, eta_s: (bytesTotal * (1 - f)) / rate, current: sources[0] });
      }
      const vt = 5;
      for (let i = 0; i <= vt; i++) {
        await sleep(300);
        emit({ state: "verifying", files_total: files, files_done: files, bytes_total: bytesTotal, bytes_done: bytesTotal, verify_total: vt, verify_done: i });
      }
      emit({ state: "done", files_total: files, files_done: files, bytes_total: bytesTotal, bytes_done: bytesTotal, rate_bps: rate, eta_s: 0, verify_total: vt, verify_done: vt, verified: true });
    })();
    return id;
  };
  cancelDownload = async () => {};
  defaultDownloadDir = async () => "~/BASIR_logs/vns-03_1423125010459";
  pickFolder = async () => "/media/jabbari/Zagros_Basir/map";
  openPath = async () => {};
  onDownload = async (cb: (p: DownloadProgress) => void) => {
    this.dlCbs.add(cb);
    return () => this.dlCbs.delete(cb);
  };

  // ── maps: the real Isfahan index of a PC folder (an external disk, here with z17 too); the board
  // carries its z18 minus a strip in the south-east and a DEM of the north only. A copy really fills
  // the demo board, so the page's re-check shows the result.
  private maps: Promise<{ pc: { root: string; zoom: ZoomIndex; meta: Record<string, unknown>; dem: { name: string; bbox: [number, number, number, number]; size: number }[] } }> = import("../demo/maps.json").then(
    (m) => m.default as never,
  );
  /** Tiles a demo copy put on the board, per zoom. */
  private boardExtra: Record<string, Record<string, Runs>> = {};
  private boardMeta: { minzoom: number; maxzoom: number } | null = null;
  private areas: SavedArea[] = [];
  private mapScanCbs = new Set<(p: MapScan) => void>();
  private z17: ZoomIndex | null = null;

  private static union(a: Runs, b: Runs): Runs {
    const rs = [...a, ...b].map((r) => [r[0], r[1]] as [number, number]).sort((p, q) => p[0] - q[0]);
    const out: Runs = [];
    for (const r of rs) {
      const l = out[out.length - 1];
      if (l && r[0] <= l[1] + 1) l[1] = Math.max(l[1], r[1]);
      else out.push(r);
    }
    return out;
  }

  private static withCols(zi: ZoomIndex, cols: Record<string, Runs>): ZoomIndex {
    const xs = Object.keys(cols).map(Number).filter((x) => cols[String(x)].length).sort((p, q) => p - q);
    let n = 0;
    let y0 = Infinity;
    let y1 = -Infinity;
    for (const x of xs) {
      const rs = cols[String(x)];
      n += rs.reduce((acc, r) => acc + r[1] - r[0] + 1, 0);
      y0 = Math.min(y0, rs[0][0]);
      y1 = Math.max(y1, rs[rs.length - 1][1]);
    }
    const per = zi.n ? zi.bytes / zi.n : 16000;
    return { ...zi, cols, colb: {}, n, bytes: Math.round(per * n), x0: xs[0] ?? 0, x1: xs[xs.length - 1] ?? 0, y0: Number.isFinite(y0) ? y0 : 0, y1: Number.isFinite(y1) ? y1 : 0 };
  }

  /** z17 of the disk, made from its z18 (every z17 tile over z18 tiles). */
  private async diskZ17(): Promise<ZoomIndex> {
    if (this.z17) return this.z17;
    const z18 = (await this.maps).pc.zoom;
    const cols: Record<string, Runs> = {};
    for (const [x, rs] of Object.entries(z18.cols)) {
      const k = String(Number(x) >> 1);
      cols[k] = BrowserBackend.union(cols[k] ?? [], rs.map((r) => [r[0] >> 1, r[1] >> 1] as [number, number]));
    }
    this.z17 = BrowserBackend.withCols({ ...z18, bytes: z18.bytes, n: z18.n }, cols);
    return this.z17;
  }

  private async demoCopy(side: MapSide): Promise<MapCopy> {
    const d = (await this.maps).pc;
    const local = side.kind === "local";
    const zooms: Record<string, ZoomIndex> = {};
    if (local) {
      zooms["17"] = await this.diskZ17();
      zooms["18"] = d.zoom;
    } else {
      // a hole the size of an unfinished download
      const zi = d.zoom;
      const cut = Math.round(zi.x0 + (zi.x1 - zi.x0) * 0.62);
      const cols: Record<string, Runs> = {};
      for (const [x, rs] of Object.entries(zi.cols)) {
        const runs = Number(x) > cut ? rlSub(rs, [[zi.y0 + Math.round((zi.y1 - zi.y0) * 0.55), zi.y1]]) : rs;
        if (runs.length) cols[x] = runs;
      }
      zooms["18"] = BrowserBackend.withCols(zi, cols);
      for (const [z, extra] of Object.entries(this.boardExtra)) {
        const base = zooms[z]?.cols ?? {};
        const merged: Record<string, Runs> = { ...base };
        for (const [x, rs] of Object.entries(extra)) merged[x] = BrowserBackend.union(merged[x] ?? [], rs);
        zooms[z] = BrowserBackend.withCols(zooms[z] ?? { ...d.zoom }, merged);
      }
    }
    const n = Object.values(zooms).reduce((acc, zi) => acc + zi.n, 0);
    const bytes = Object.values(zooms).reduce((acc, zi) => acc + zi.bytes, 0);
    const meta = local ? { ...d.meta, minzoom: 17, maxzoom: 18 } : { ...d.meta, ...(this.boardMeta ?? { minzoom: 16, maxzoom: 19 }) };
    const index: TileIndex = { root: local ? d.root : "/home/vns/Desktop/moj/data/map/Sattlite/merged_all", ok: true, error: "", zooms, n, bytes, meta, meta_error: "", meta_raw: JSON.stringify(meta), free: { total: 470e9, free: local ? 812e9 : 38e9 } };
    const levels = Object.keys(zooms).map(Number);
    const ghost = [...Array(meta.maxzoom - meta.minzoom + 1).keys()].map((i) => i + meta.minzoom).filter((q) => !levels.includes(q));
    const faults = ghost.length ? [{ code: "ghost", z: ghost.join(",") }] : [];
    const [w, s2, e, n2] = d.dem[0].bbox;
    const midLat = tile2lat(d.zoom.y0 + (d.zoom.y1 - d.zoom.y0) * 0.45, 18);
    const dem = local
      ? d.dem.map((x) => ({ path: `/media/jabbari/Zagros_Basir/map/DEM/${x.name}`, name: x.name, ok: true, error: "", size: x.size, width: 10800, height: 21600, epsg: 4326, bbox: x.bbox }))
      : [{ path: "/home/vns/Desktop/moj/data/map/DEM/esfahan_north.tif", name: "esfahan_north.tif", ok: true, error: "", size: 61_234_567, width: 10800, height: 5400, epsg: 4326, bbox: [w, midLat, e, n2] as [number, number, number, number] }];
    void s2;
    const picked = local && side.path !== d.root ? side.path : null;
    const cfgPath = local ? null : ((await this.data).boards.find((b) => b.id === (side.key === DEMO_NEW_BOARD ? "demo-troubled" : side.key))?.snapshot.active?.config_real ?? null);
    return {
      id: local ? "local-demo" : side.key,
      side,
      tiles_root: index.root,
      dem_dir: local ? "/media/jabbari/Zagros_Basir/map/DEM" : "/home/vns/Desktop/moj/data/map/DEM",
      dem_path: local ? null : this.demPath,
      min_zoom: local ? null : 18,
      max_zoom: local ? null : 18,
      default_zoom: local ? null : 18,
      classical_enabled: local ? null : true,
      mosaic_source: local ? null : "tiles",
      config_path: cfgPath,
      picked,
      cached: false,
      inventory: { format: 1, index, meta_faults: faults, derived_meta: null, dem },
      config_faults: [],
      scan_ms: local ? 1300 : 900,
      error: null,
    };
  }
  private demPath = "/home/vns/Desktop/moj/data/map/DEM/esfahan_north.tif";
  mapCopy = async (side: MapSide): Promise<MapCopy> => {
    if (side.kind === "board" && side.key === DEMO_NEW_BOARD && this.wiz.done.has("dem")) this.wiz.mapsVisited = true;
    if (side.kind === "local") {
      const total = 1152 + 576;
      for (let i = 0; i <= 8; i++) {
        this.mapScanCbs.forEach((cb) => cb({ path: side.path, done: Math.round((total * i) / 8), total }));
        await sleep(150);
      }
    } else await sleep(700);
    return this.demoCopy(side);
  };
  onMapScan = async (cb: (p: MapScan) => void) => {
    this.mapScanCbs.add(cb);
    return () => this.mapScanCbs.delete(cb);
  };
  mapCompare = async (source: MapSide, target: MapSide | null, region: Region): Promise<ZoomCompare[]> => {
    const s = await this.demoCopy(source);
    const t = target ? await this.demoCopy(target) : null;
    return compare(s.inventory.index, t?.inventory.index ?? null, region);
  };
  mapRoute = async (_b: string, recording: string): Promise<Coverage> => {
    await sleep(900);
    const z = (await this.maps).pc.zoom;
    const lat = (y: number) => tile2lat(y, 18);
    const lon = (x: number) => tile2lon(x, 18);
    const track: [number, number][] = [];
    for (let i = 0; i <= 120; i++) {
      const f = i / 120;
      track.push([lat(z.y0 + (z.y1 - z.y0) * (0.2 + 0.6 * f)), lon(z.x0 + (z.x1 - z.x0) * (0.3 + 0.5 * f + 0.06 * Math.sin(f * 9)))]);
    }
    return { path: recording, tiles_root: "", zoom: 18, has_position: true, points: 400, under: 371, ring_samples: 100, ring_complete: 88, ring_worst_pct: 41, dem_path: "esfahan.tif", dem_points: 100, dem_valid: 100, dem_box: null, track, error: null };
  };
  mapHoles = async (source: MapSide | null, target: MapSide, region: Region, z: number): Promise<Holes> => {
    const t = await this.demoCopy(target);
    const s = source ? await this.demoCopy(source) : null;
    const h = holesOf(region, z, [t.inventory.index, s?.inventory.index]);
    const cols: Record<string, Runs> = {};
    let n = 0;
    for (const [x, rs] of h ?? []) {
      cols[String(x)] = rs;
      n += rs.reduce((acc, r) => acc + r[1] - r[0] + 1, 0);
    }
    return { z, n, cols };
  };
  exportHoles = async (_path: string, source: MapSide | null, target: MapSide, region: Region, z: number) => (await this.mapHoles(source, target, region, z)).n;
  /** `maps::zoom_plan_faults`, for the demo. */
  private static zoomPlan(chosen: number[], targetLevels: number[], cfg: { min: number; max: number; def: number; classical: boolean }, metaOnly: boolean, z18: boolean): MapFault[] {
    const out: MapFault[] = [];
    const ch = [...new Set(chosen)].sort((p, q) => p - q);
    if (!ch.length) return out;
    const [clo, chi] = [ch[0], ch[ch.length - 1]];
    const gaps = [...Array(chi - clo + 1).keys()].map((i) => i + clo).filter((q) => !ch.includes(q));
    if (gaps.length) out.push({ code: "gap", z: gaps.join(",") });
    const after = [...new Set([...targetLevels, ...ch])].sort((p, q) => p - q);
    const [mlo, mhi] = metaOnly ? [clo, chi] : [after[0], after[after.length - 1]];
    if (metaOnly) {
      const hidden = targetLevels.filter((q) => q < clo || q > chi);
      if (hidden.length) out.push({ code: "hidden", z: hidden.join(","), text: `${clo}-${chi}` });
    }
    const outside = ch.filter((q) => q < cfg.min || q > cfg.max);
    if (outside.length) out.push({ code: "cfg_outside", z: outside.join(","), text: `${cfg.min}-${cfg.max}` });
    let [lo, hi] = [Math.max(cfg.min, mlo), Math.min(cfg.max, mhi)];
    if (lo > hi) [lo, hi] = [mlo, mhi];
    if (cfg.def < lo || cfg.def > hi) out.push({ code: "cfg_default", z: String(cfg.def), text: `${lo}-${hi}` });
    if (cfg.classical) {
      if (lo > 18 || hi < 18) out.push({ code: "classical_off", text: `${lo}-${hi}` });
      else if (!z18) out.push({ code: "classical_no_z18" });
    }
    return out;
  }
  private demoCfg = { min: 18, max: 18, def: 18, classical: true };
  mapZoomPlan = async (source: MapSide, target: MapSide, region: Region, zooms: number[], metaOnly: boolean): Promise<MapFault[]> => {
    const t = await this.demoCopy(target);
    const s = await this.demoCopy(source);
    const levels = zoomsOf(t.inventory.index);
    const has18 = (i: TileIndex) => compare(i, null, region).some((c) => c.z === 18 && c.source > 0);
    const c = t.min_zoom != null ? { min: t.min_zoom, max: t.max_zoom ?? 23, def: t.default_zoom ?? 20, classical: !!t.classical_enabled && t.mosaic_source === "tiles" } : this.demoCfg;
    return BrowserBackend.zoomPlan(zooms, levels, c, metaOnly, has18(t.inventory.index) || (zooms.includes(18) && has18(s.inventory.index)));
  };
  private mapCbs = new Set<(p: MapCopyProgress) => void>();
  startMapCopy = async (from: MapSide, to: MapSide, region: Region, zooms: number[], _dem: boolean, metaOnly: boolean): Promise<string> => {
    const rows = (await this.mapCompare(from, to, region)).filter((x) => zooms.includes(x.z));
    const missing = rows.reduce((acc, c) => acc + c.missing, 0);
    const bytes = rows.reduce((acc, c) => acc + c.missing_bytes, 0);
    if (!missing && !metaOnly) throw { code: "other", message: "nothing_missing" } as ErrorInfo;
    const src = await this.demoCopy(from);
    const dst = await this.demoCopy(to);
    const id = `demo-map-${Date.now()}`;
    void (async () => {
      const total = missing;
      const steps = 30;
      for (let i = 0; i <= steps; i++) {
        await sleep(150);
        const fr = i / steps;
        const done = Math.round(total * fr);
        const last = i === steps;
        let verify: Verification | null = null;
        if (last && to.kind === "board") {
          // the copy lands on the demo board: the region's tiles of the source it lacked
          for (const z of zooms) {
            const zs = String(z);
            const reg = holesOf(region, z, [dst.inventory.index]);
            const srcCols = colsOf(src.inventory.index.zooms[zs]);
            const extra = this.boardExtra[zs] ?? {};
            for (const [x, rs] of srcCols) {
              const keep = reg ? rlAnd(rs, reg.get(x) ?? []) : rs;
              if (keep.length) extra[String(x)] = BrowserBackend.union(extra[String(x)] ?? [], keep);
            }
            this.boardExtra[zs] = extra;
          }
          const after = await this.demoCopy(to);
          const levels = zoomsOf(after.inventory.index);
          this.boardMeta = metaOnly ? { minzoom: Math.min(...zooms), maxzoom: Math.max(...zooms) } : { minzoom: levels[0], maxzoom: levels[levels.length - 1] };
          verify = await this.mapVerify(from, to, region, zooms, metaOnly);
          verify.missing_bad_source = total > 2 ? 2 : 0;
          if (verify.missing_bad_source) verify.warnings = [...verify.warnings, { code: "bad_source", text: "2" }];
        }
        const bad = last && total > 2 ? 2 : 0;
        this.mapCbs.forEach((cb) =>
          cb({
            id,
            state: last ? "done" : "running",
            phase: last ? "verify" : "copy",
            files_total: total,
            files_done: done,
            bytes: Math.round(bytes * fr),
            bytes_total: bytes,
            rate_bps: 48e6,
            eta_s: (bytes * (1 - fr)) / 48e6,
            error: null,
            meta: last ? `metadata.json: minzoom=${this.boardMeta?.minzoom ?? 18} maxzoom=${this.boardMeta?.maxzoom ?? 18}` : null,
            source: "pc",
            target: "board",
            sent: done - bad,
            verified: done - bad,
            kept: 0,
            rejected_source: bad,
            rejected_target: 0,
            mismatched: 0,
            lost: 0,
            vanished: 0,
            problems: bad
              ? [
                  { rel: "18/167655/105601.png", side: "source", reason: "html" },
                  { rel: "18/167660/105640.png", side: "source", reason: "truncated" },
                ]
              : [],
            verify,
          }),
        );
      }
    })();
    return id;
  };
  cancelMapCopy = async () => {};
  fixMapMeta = async (_side: MapSide, only?: number[] | null) => {
    const b = await this.demoCopy({ kind: "board", key: "x" });
    const levels = zoomsOf(b.inventory.index);
    this.boardMeta = only?.length ? { minzoom: Math.min(...only), maxzoom: Math.max(...only) } : { minzoom: levels[0], maxzoom: levels[levels.length - 1] };
    return `metadata.json: minzoom=${this.boardMeta.minzoom} maxzoom=${this.boardMeta.maxzoom} (demo)`;
  };
  mapVerify = async (source: MapSide, target: MapSide, region: Region, zooms: number[], metaOnly: boolean): Promise<Verification> => {
    await sleep(400);
    const rows = (await this.mapCompare(source, target, region)).filter((x) => zooms.includes(x.z));
    const t = await this.demoCopy(target);
    const levels = zoomsOf(t.inventory.index);
    const meta = (t.inventory.index.meta ?? {}) as { minzoom: number; maxzoom: number };
    const want = metaOnly ? [Math.min(...zooms), Math.max(...zooms)] : [levels[0], levels[levels.length - 1]];
    const v: Verification = { ok: true, problems: [], warnings: [], zooms: levels, meta_minzoom: meta.minzoom, meta_maxzoom: meta.maxzoom, meta_tilesize: 256, basir_zoom: null, basir_default: null, wanted: 0, present: 0, missing: 0, missing_bad_source: 0 };
    v.wanted = rows.reduce((acc, c) => acc + c.source, 0);
    v.present = rows.reduce((acc, c) => acc + c.both, 0);
    v.missing = rows.reduce((acc, c) => acc + c.missing, 0);
    if (meta.minzoom !== want[0]) v.problems.push({ code: "meta_range", text: `minzoom: ${meta.minzoom} / ${want[0]}` });
    if (meta.maxzoom !== want[1]) v.problems.push({ code: "meta_range", text: `maxzoom: ${meta.maxzoom} / ${want[1]}` });
    if (v.missing) v.problems.push({ code: "incomplete", text: String(v.missing) });
    const ghost = [...Array(Math.max(0, meta.maxzoom - meta.minzoom + 1)).keys()].map((i) => i + meta.minzoom).filter((q) => !levels.includes(q));
    if (ghost.length) v.warnings.push({ code: metaOnly ? "gap" : "ghost", z: ghost.join(",") });
    if (metaOnly) {
      const hidden = levels.filter((q) => q < meta.minzoom || q > meta.maxzoom);
      if (hidden.length) v.warnings.push({ code: "hidden", z: hidden.join(","), text: `${meta.minzoom}-${meta.maxzoom}` });
    }
    if (t.min_zoom != null) {
      let [lo, hi] = [Math.max(t.min_zoom, meta.minzoom), Math.min(t.max_zoom ?? 23, meta.maxzoom)];
      if (lo > hi) {
        v.problems.push({ code: "cfg_meta_disjoint", z: `${meta.minzoom}-${meta.maxzoom}` });
        [lo, hi] = [meta.minzoom, meta.maxzoom];
      }
      v.basir_zoom = [lo, hi];
      v.basir_default = Math.min(hi, Math.max(lo, t.default_zoom ?? 20));
      const ignored = zooms.filter((q) => q < lo || q > hi);
      if (ignored.length) v.problems.push({ code: "basir_ignores", z: ignored.join(","), text: `${lo}-${hi}` });
      if (t.classical_enabled && t.mosaic_source === "tiles" && (lo > 18 || hi < 18)) v.warnings.push({ code: "classical_off", text: `${lo}-${hi}` });
    }
    v.ok = v.problems.length === 0;
    return v;
  };
  // ── areas: kept in this browser for the demo
  private areaStore(): SavedArea[] {
    if (!this.areas.length) {
      try {
        this.areas = JSON.parse(localStorage.getItem("basir.demo.areas") ?? "[]") as SavedArea[];
      } catch {
        this.areas = [];
      }
    }
    return this.areas;
  }
  private keepAreas() {
    try {
      localStorage.setItem("basir.demo.areas", JSON.stringify(this.areas));
    } catch {
      /* demo only */
    }
  }
  areasList = async () => [...this.areaStore()].sort((p, q) => p.name.localeCompare(q.name));
  areaSave = async (a: SavedArea): Promise<SavedArea> => {
    if (!a.name.trim()) throw { code: "other", message: "area_name" } as ErrorInfo;
    if (!a.shapes.length) throw { code: "other", message: "area_empty" } as ErrorInfo;
    const list = this.areaStore();
    const old = list.find((x) => x.id === a.id || x.name === a.name.trim());
    const now = Date.now() / 1000;
    const saved: SavedArea = { ...a, name: a.name.trim(), id: old?.id ?? `area-${Date.now()}`, created_unix: old?.created_unix ?? now, updated_unix: now };
    this.areas = [...list.filter((x) => x.id !== saved.id && x.name !== saved.name), saved];
    this.keepAreas();
    return saved;
  };
  areaDelete = async (id: string) => {
    this.areas = this.areaStore().filter((x) => x.id !== id);
    this.keepAreas();
  };
  pickAreaFile = async () => "/home/jabbari/Documents/isfahan_areas.kml";
  pickSavePath = async (_title: string, defaultName: string) => `/home/jabbari/Documents/${defaultName}`;
  areaImport = async (path: string, corridorKm: number): Promise<ImportedArea> => {
    await sleep(300);
    const z = (await this.maps).pc.zoom;
    const at = (fx: number, fy: number): [number, number] => [tile2lat(z.y0 + (z.y1 - z.y0) * fy, 18), tile2lon(z.x0 + (z.x1 - z.x0) * fx, 18)];
    // an outline that reaches past the disk's edge (holes to download), with a hole of its own
    const outline = [at(0.5, 0.35), at(1.12, 0.38), at(1.1, 0.8), at(0.82, 0.62), at(0.55, 0.85)];
    const hole = [at(0.66, 0.48), at(0.74, 0.48), at(0.72, 0.56)];
    const route = [at(0.1, 0.15), at(0.3, 0.3), at(0.5, 0.35)];
    return {
      format: "kml",
      name: path.split("/").pop() ?? path,
      shapes: [
        { kind: "polygon", id: "i0", name: "isfahan_areas", rings: [outline, hole], buffer_km: 0 },
        { kind: "corridor", id: "i1", name: "isfahan_areas 2", points: route, km: corridorKm },
      ],
      skipped: 1,
      notes: [],
    };
  };
  areaExport = async () => {};
  readDemFile = async (path: string): Promise<DemSource> => {
    const d = (await this.maps).pc.dem[0];
    return { path, name: path.split("/").pop() ?? path, ok: true, error: "", size: 412_000_000, width: 7200, height: 7200, epsg: 4326, bbox: d.bbox };
  };
  pickRouteFile = async () => "/home/jabbari/Documents/isfahan_survey.plan";
  readRouteFile = async (path: string): Promise<Waypoints> => {
    await sleep(300);
    const z = (await this.maps).pc.zoom;
    const at = (fx: number, fy: number): [number, number] => [tile2lat(z.y0 + (z.y1 - z.y0) * fy, 18), tile2lon(z.x0 + (z.x1 - z.x0) * fx, 18)];
    const points = [at(0.15, 0.2), at(0.35, 0.3), at(0.5, 0.25), at(0.62, 0.55), at(0.8, 0.7), at(0.7, 0.9)];
    const lats = points.map((p) => p[0]);
    const lons = points.map((p) => p[1]);
    return { format: "plan", name: path.split("/").pop() ?? path, points, skipped: 3, length_km: 61.4, longest_leg_km: 18.2, bbox: [Math.min(...lons), Math.min(...lats), Math.max(...lons), Math.max(...lats)], notes: ["home"] };
  };
  onMapCopy = async (cb: (p: MapCopyProgress) => void) => {
    this.mapCbs.add(cb);
    return () => this.mapCbs.delete(cb);
  };
  imageryUrl = () => null;
  basemapUrl = () => "https://mt{s}.google.com/vt/lyrs=s&x={x}&y={y}&z={z}";

  // ── setting up: the demo shows a half-done board; flashing needs Ubuntu and a real board
  setupChecklist = async (boardKey?: string): Promise<Setup> => {
    await sleep(300);
    const c = (id: string, state: Setup["items"][number]["state"], params: Record<string, unknown>, fix: SetupFix | null) => ({ id, state, params, fix });
    if (boardKey === DEMO_NEW_BOARD) {
      const d = this.wiz.done;
      const mapsOk = d.has("dem") && this.wiz.mapsVisited;
      const items = [
        c("l4t", "ok", { l4t: "36.4.3", model: "NVIDIA Jetson Orin Nano Engineering Reference Developer Kit Super" }, null),
        d.has("camera_driver") ? c("camera_driver", "ok", { video: ["/dev/video0 vi-output, imx296 2-001a"] }, null) : c("camera_driver", "fail", { video: [] }, { kind: "wizard" }),
        d.has("basir") ? c("basir", "ok", { build: "Basir_HIL_06314e5", commit: "06314e5", engines: 1, runtime_libs: true, libs_missing: false }, null) : c("basir", "fail", { build: null, runtime_libs: false, engines: 0 }, { kind: "software" }),
        d.has("services")
          ? c("services", "ok", { basir_hil: "enabled", basir_bridge: "enabled", active: true }, null)
          : d.has("services_installed")
            ? c("services", "warn", { basir_hil: "disabled", basir_bridge: "disabled", active: true }, { kind: "action", action: { kind: "enable_services" } })
            : c("services", "fail", {}, { kind: "software" }),
        d.has("uart_setup") ? c("uart_setup", "ok", { port: "/dev/ttyTHS1", exists: true, dialout: true, getty: null }, null) : c("uart_setup", "warn", { port: "/dev/ttyTHS1", exists: true, getty: "serial-getty@ttyTHS1.service", dialout: false }, { kind: "action", action: { kind: "prepare_uart" } }),
        d.has("power") ? c("power", "ok", { mode: "MAXN_SUPER", best: "MAXN_SUPER" }, null) : c("power", "warn", { mode: "15W", best: "MAXN_SUPER" }, { kind: "action", action: { kind: "set_power_mode", mode: "MAXN_SUPER" } }),
        d.has("clock") ? c("clock", "ok", { skew_s: 0 }, null) : c("clock", "warn", { skew_s: 412 }, { kind: "action", action: { kind: "set_clock" } }),
        mapsOk ? c("maps", "ok", { zoom18_columns: 4211, dem: true }, null) : c("maps", "fail", { zoom18_columns: this.wiz.mapsVisited ? 4211 : 0, dem: d.has("dem") }, { kind: "page", page: "map" }),
        d.has("calibration") ? c("calibration", "ok", { label: "TAKI_2026-11-07_HADI1" }, null) : c("calibration", "warn", { label: null }, { kind: "page", page: "camera" }),
        c("legacy_agent", "ok", {}, null),
      ];
      return { done: items.filter((i) => i.state === "ok").length, items } as Setup;
    }
    const items = [
      c("l4t", "ok", { l4t: "36.4.3", model: "Jetson Orin Nano Super" }, null),
      c("camera_driver", "fail", { video: [] }, { kind: "wizard" }),
      c("basir", "fail", { build: null, runtime_libs: false, engines: 0 }, { kind: "software" }),
      c("services", "fail", {}, { kind: "software" }),
      c("uart_setup", "warn", { port: "/dev/ttyTHS1", exists: true, getty: true, dialout: false }, { kind: "action", action: { kind: "prepare_uart" } }),
      c("power", "warn", { mode: "25W", best: "MAXN_SUPER" }, { kind: "action", action: { kind: "set_power_mode", mode: "MAXN_SUPER" } }),
      c("clock", "ok", { skew_s: 1 }, null),
      c("maps", "fail", { zoom18_columns: 0 }, { kind: "page", page: "map" }),
      c("calibration", "warn", { label: null }, { kind: "page", page: "camera" }),
      c("legacy_agent", "ok", {}, null),
    ];
    return { done: items.filter((i) => i.state === "ok").length, items } as Setup;
  };
  softwarePlan = async (): Promise<SoftwarePlan> => {
    throw { code: "other", message: "demo" } as ErrorInfo;
  };
  startSoftwareCopy = async (): Promise<string> => {
    throw { code: "other", message: "demo" } as ErrorInfo;
  };
  flashInfo = async (): Promise<FlashInfo> => ({ supported: false, devices: [], kits: [] });
  flashPlan = async (req: FlashRequest): Promise<FlashPlan> => this.wiz.flashPlan(req);
  flashRun = async (): Promise<string> => {
    throw { code: "flash.unsupported", message: "demo" } as ErrorInfo;
  };

  // ── the camera needs a real board
  cameraStart = async (): Promise<CameraReady> => {
    await sleep(500);
    throw { code: "other", message: "demo" } as ErrorInfo;
  };
  cameraStop = async () => {};
  cameraRunning = async () => null;
  cameraCall = async <T,>(): Promise<T> => {
    throw { code: "other", message: "demo" } as ErrorInfo;
  };
  cameraUrl = () => "";

  // ── the new-board wizard, simulated end to end (demoWizard.ts)
  wizardEnv = () => this.wiz.env();
  kitFind = (extra: string[], carrier: CarrierId) => this.wiz.kitFind(extra, carrier);
  kitCheck = (path: string, carrier: CarrierId) => this.wiz.kitCheck(path, carrier);
  kitArchives = (dir: string, carrier: CarrierId, md5: boolean) => this.wiz.kitArchives(dir, carrier, md5);
  kitPreparePlan = (req: PrepareRequest) => this.wiz.kitPreparePlan(req);
  kitPrepareStart = (req: PrepareRequest) => this.wiz.kitPrepareStart(req);
  kitPrepareTerminal = () => this.wiz.kitPrepareTerminal();
  flashStart = (req: FlashRequest) => this.wiz.flashStart(req);
  rootJob = (id: string) => this.wiz.rootJob(id);
  onRootJob = (cb: (p: JobProgress) => void) => this.wiz.onRootJob(cb);
  recoveryDevices = () => this.wiz.recoveryDevices();
  checkAddr = (ipCidr: string) => this.wiz.checkAddr(ipCidr);
  sshReady = () => this.wiz.sshReady();
  localArchives = () => this.wiz.localArchives();
  archivePlan = (to: string, archive: string) => this.wiz.archivePlan(to, archive);
  startArchiveCopy = async (plan: ArchivePlan): Promise<string> => this.wiz.runArchiveCopy(plan, (p) => this.mapCbs.forEach((cb) => cb(p)));
  startDemCopy = async (_to: string, local: string) => this.wiz.runDemCopy(local, (p) => this.mapCbs.forEach((cb) => cb(p)));
  wizardList = () => this.wiz.list();
  wizardSave = (w: WizardState) => this.wiz.save(w);
  wizardDelete = (id: string) => this.wiz.remove(id);
  pickFile = async (_title: string, extensions?: string[]) => (extensions?.includes("tif") ? "/data/basir_sitl/abyek_dem/tehran_abyek_dem.tif" : "/home/jabbari/basir_board_artifacts/vns_06314e5_full_20261017/basir_full_06314e5_20261017.tar.zst");

  planAction = async (boardKey: string, action: Action): Promise<Plan> => {
    const b = await this.board(boardKey);
    await sleep(350);
    if (boardKey === DEMO_NEW_BOARD || action.kind === "install_camera_driver") {
      const id = b.snapshot.report.identity;
      const made = this.wiz.plan(action, boardKey === DEMO_NEW_BOARD ? "vns-new" : id?.hostname ?? null, id?.serial ?? null);
      if (made) {
        this.planned.set(made.id, action);
        return made;
      }
    }
    const cp2 = await this.configsPlan(boardKey, action);
    if (cp2) {
      this.planned.set(cp2.id, action);
      this.steps.set(cp2.id, cp2.steps.length);
      return cp2;
    }
    const ux = await this.uxPlan(boardKey, action);
    if (ux) {
      this.planned.set(ux.id, action);
      this.steps.set(ux.id, ux.steps.length);
      return ux;
    }
    if (action.kind === "set_config_values") {
      const cp = await this.configPlan(boardKey, action);
      this.planned.set(cp.id, action);
      return cp;
    }
    if (action.kind === "prepare_hil") {
      // the demo holds one plan per recording, made with a placeholder name
      const key = canonical({ ...action, name: "HIL_demo_name", base_config: null });
      const p = b.plans?.[key];
      if (p) return JSON.parse(JSON.stringify(p).split("HIL_demo_name").join(action.name)) as Plan;
    }
    const p = b.plans?.[canonical(action)];
    if (!p) throw { code: "demo.plan", message: canonical(action) } as ErrorInfo;
    this.planned.set(p.id, action);
    return p;
  };
  private progressCbs = new Set<(p: { board_key: string; plan_id: string; step: number; total: number }) => void>();
  onActionProgress = async (cb: (p: { board_key: string; plan_id: string; step: number; total: number }) => void) => {
    this.progressCbs.add(cb);
    return () => this.progressCbs.delete(cb);
  };
  runAction = async (boardKey: string, planId: string): Promise<ActionOutcome> => {
    // step by step, as the board runs it
    const total = this.steps.get(planId) ?? 1;
    for (let step = 0; step < total; step++) {
      this.progressCbs.forEach((cb) => cb({ board_key: boardKey, plan_id: planId, step, total }));
      await sleep(Math.round(900 / total));
    }
    const a = this.planned.get(planId);
    if (a) this.wiz.ran(a);
    if (a?.kind === "delete_recordings") a.paths.forEach((p) => this.gone.add(p));
    if (a?.kind === "delete_configs") a.configs.forEach((p) => this.gone.add(p));
    if (a?.kind === "tidy_configs") {
      const b = await this.board(boardKey);
      const s = this.live(b.snapshot);
      const stamp = stampNow();
      const extras = s.configs.extras.filter((e) => !a.builds.length || a.builds.includes(e.build) || a.builds.some((w) => s.report.builds?.builds.find((x) => x.name === w)?.alias_of === e.build));
      for (const bn of new Set(extras.map((e) => e.build))) {
        const bd = s.report.builds?.builds.find((x) => x.name === bn);
        const dir = bd?.real ?? bd?.path ?? "";
        const moved = extras.filter((e) => e.build === bn).map((e) => e.path);
        const path = `${dir.slice(0, dir.lastIndexOf("/"))}/.config_archive/${bn}_${stamp}`;
        this.archives.set(path, { path, name: `${bn}_${stamp}`, build: bn, kind: "set_aside", count: moved.length, configs: moved.filter((m) => m.endsWith(".cfg")).length, entries: moved.map((m) => m.split("/").pop() ?? m), mtime: Date.now() / 1000, moved });
        moved.forEach((m) => this.gone.add(m));
      }
    }
    if (a?.kind === "restore_configs") {
      const ar = this.archives.get(a.archive);
      ar?.moved.forEach((m) => this.gone.delete(m));
      this.archives.delete(a.archive);
    }
    // as on a board, the station looks again once a plan ran
    if (a && boardKey !== DEMO_NEW_BOARD) {
      const b = await this.board(boardKey);
      const snap = this.live(b.snapshot);
      this.snapCbs.forEach((cb) => cb(boardKey, snap));
    }
    return { ok: true, results: [], error: null } as unknown as ActionOutcome;
  };
  openLogDir = async () => {};
  pickKeyFile = async () => null;
  onSnapshot = async (cb: (k: string, s: Snapshot) => void) => {
    this.snapCbs.add(cb);
    return () => this.snapCbs.delete(cb);
  };
  onBoardEvent = async (_cb: (e: BoardEvent) => void) => () => {};
  onScanProgress = async (cb: (d: number, t: number) => void) => {
    this.scanCbs.add(cb);
    return () => this.scanCbs.delete(cb);
  };
}
