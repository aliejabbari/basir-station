// A demo board for BASIR Station HIL in a plain browser (UI work, screenshots, the UI tests): it answers the eight
// commands as the core would, from made-up data. The desktop app never loads this file. Choose a case with the URL
// hash: #many (two boards answer), #nonet (no wired 10.0.0.x port), #flight (the board runs its flight config),
// #refused (no password opens it), #sudo (sudo refuses the password).

import type { FieldBackend } from "./api";
import type { BoardNet, Dataset, ErrorInfo, FieldBoard, FieldInfo, FieldSearch, FieldView, SwitchOutcome, SwitchRequest } from "./types";

export type Scenario = "one" | "many" | "nonet" | "flight" | "refused" | "sudo";

export function scenarioFromHash(): Scenario {
  const h = typeof location !== "undefined" ? location.hash.replace("#", "") : "";
  return (["one", "many", "nonet", "flight", "refused", "sudo"] as const).find((s) => s === h) ?? "one";
}

const M = "/home/vns/Desktop/moj";
const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));

function ds(name: string, area: [string, string] | null, over: Partial<Dataset> = {}): Dataset {
  const dir = name.startsWith("15_") ? `/home/vns/Camera_logger/${name}` : `${M}/data/${name}`;
  return {
    id: `${dir}/timestamps.txt`,
    name,
    kind: name.startsWith("15_") ? "logger" : "data",
    area: area ? { key: area[0].toLowerCase(), en: area[0], fa: area[1] } : null,
    data_file: `${dir}/timestamps.txt`,
    images_dir: dir,
    frames: 12_480,
    images: 12_480,
    duration_s: 1_248,
    tiles_root: `${M}/data/map/Sattlite/merged_all`,
    dem_path: `${M}/data/map/DEM/esfahan.tif`,
    map_pct: 100,
    dem_pct: 100,
    format: "new",
    min_frame_index: "0",
    serial_full_file: null,
    problems: [],
    usable: true,
    warnings: [],
    current: false,
    ...over,
  };
}

function datasets(): Dataset[] {
  return [
    ds("Kashan_2", ["Kashan", "کاشان"], { frames: 14_212, images: 14_212, duration_s: 1_421, tiles_root: `${M}/data/map/kashan` }),
    ds("Abyek_1", ["Abyek", "آبیک"], { frames: 9_876, images: 9_876, duration_s: 987, dem_path: `${M}/data/map/DEM/tehran_abyek_dem.tif` }),
    ds("15_2023-11-21_20-57-20", null, { frames: 31_340, images: 31_312, duration_s: 3_134, dem_path: `${M}/data/map/DEM/tehran_abyek_dem.tif`, serial_full_file: "/home/vns/Camera_logger/15_2023-11-21_20-57-20/serial_full.txt" }),
    ds("Varamin_3", ["Varamin", "ورامین"], { dem_pct: null, warnings: ["no_dem"] }),
    ds("Hadi_1", ["Hadi", "هادی"], { map_pct: null, dem_pct: null, warnings: ["no_track"] }),
    ds("mostafalogger_rgb_full", null, { images: 0, problems: ["no_images"], usable: false }),
  ];
}

function err(code: string, message: string): ErrorInfo {
  return { code, message };
}

export class DemoField implements FieldBackend {
  readonly kind = "demo" as const;
  private connected: FieldBoard | null = null;
  private current = `${M}/data/Kashan_2/timestamps.txt`;
  private loadedAt = 0;
  private switching = false;
  private tries = 0;
  /** Milliseconds each answer waits (0 in tests). */
  constructor(
    private scenario: Scenario = "one",
    private delay = 600,
  ) {}

  private boards(): FieldBoard[] {
    const b = (ip: string, hostname: string, serial: string, auth: FieldBoard["auth"], error: ErrorInfo | null = null): FieldBoard => ({ ip, port: 22, hostname: auth ? hostname : null, serial: auth ? serial : null, model: auth ? "NVIDIA Jetson Orin Nano Engineering Reference Developer Kit Super" : null, auth, error });
    if (this.scenario === "refused") return [b("10.0.0.3", "", "", null, err("field.login_refused", "10.0.0.3: neither this computer's SSH keys nor any of the 2 candidate passwords open it as vns"))];
    if (this.scenario === "many") return [b("10.0.0.2", "vns-02", "1423125010459", "password"), b("10.0.0.3", "vns-04", "1423125014304", "password")];
    return [b("10.0.0.3", "vns-04", "1423125014304", "password")];
  }

  private view(): FieldView {
    const list = datasets().map((d) => ({ ...d, current: d.id === this.current }));
    const cur = list.find((d) => d.current) ?? null;
    const flight = this.scenario === "flight";
    const loading = Date.now() - this.loadedAt < 1500 && this.delay > 0;
    return {
      board: this.connected!,
      link: "connected",
      build: "Basir_HIL_06314e5",
      mode: flight ? "flight" : "serial_hil",
      read_only: flight ? "flight_active" : null,
      service_active: true,
      running_config: flight ? "serial_hil_imx_flight.cfg" : "serial_hil_dataset.cfg",
      hil_config: `${M}/Basir_HIL_06314e5/config/serial_hil_dataset.cfg`,
      flight_config: `${M}/Basir_HIL_06314e5/config/serial_hil_imx_flight.cfg`,
      current: cur && {
        data_file: cur.data_file,
        images_dir: cur.images_dir,
        tiles_root: cur.tiles_root,
        dem_path: cur.dem_path,
        name: cur.name,
        area: cur.area,
        frames: cur.frames,
        duration_s: cur.duration_s,
        dataset: cur.id,
      },
      basir_runs_it: !flight && !this.switching,
      frames_loaded: !flight && !this.switching ? cur?.images ?? null : null,
      restart_pending: false,
      mohajer_live: !flight && !this.switching,
      datasets: loading ? [] : list,
      datasets_loading: loading,
      datasets_error: null,
      switching: this.switching,
    };
  }

  async info(): Promise<FieldInfo> {
    return { product: "BASIR Station HIL", version: "0.7.0", probe_version: "1.2.0", platform: "linux x86_64", hosts: ["10.0.0.2", "10.0.0.3", "10.0.0.4"], data_dir: "~/.local/share/ir.basir.station.hil", log_dir: "~/.local/share/ir.basir.station.hil/logs", test_build: false };
  }

  async net(): Promise<BoardNet> {
    if (this.scenario === "nonet") {
      return { links: [], ifaces: [{ name: "wlo1", addrs: ["192.168.100.20/24"], wired: false, why_not: "wireless" }, { name: "enp0s31f6", addrs: [], wired: true, why_not: null }] };
    }
    return { links: [{ iface: "enp0s31f6", addr: "10.0.0.1", prefix: 24 }], ifaces: [{ name: "enp0s31f6", addrs: ["10.0.0.1/24"], wired: true, why_not: null }] };
  }

  async search(auto: boolean): Promise<FieldSearch> {
    const net = await this.net();
    const hosts = ["10.0.0.2", "10.0.0.3", "10.0.0.4"];
    if (this.connected) return { ...net, searched: false, hosts, boards: [this.connected], connected: this.view() };
    if (!net.links.length) return { ...net, searched: false, hosts, boards: [], connected: null };
    await wait(this.delay);
    // the board answers from the second search on: the operator sees the search first
    this.tries += 1;
    if (this.tries < 2 && this.delay > 0) return { ...net, searched: true, hosts, boards: [], connected: null };
    const boards = this.boards();
    const open = boards.filter((b) => b.auth);
    if (auto && open.length === 1) {
      this.connected = open[0];
      this.loadedAt = Date.now();
      return { ...net, searched: true, hosts, boards, connected: this.view() };
    }
    return { ...net, searched: true, hosts, boards, connected: null };
  }

  async connect(ip: string): Promise<FieldView> {
    await wait(this.delay);
    const b = this.boards().find((x) => x.ip === ip && x.auth);
    if (!b) throw err("field.login_refused", `${ip}: no key or password opens it`);
    this.connected = b;
    this.loadedAt = Date.now();
    return this.view();
  }

  async state(): Promise<FieldView | null> {
    return this.connected ? this.view() : null;
  }

  async refresh(): Promise<FieldView> {
    if (!this.connected) throw err("session.not_connected", "not connected to field");
    this.loadedAt = Date.now();
    return this.view();
  }

  async switchTo(req: SwitchRequest): Promise<SwitchOutcome> {
    if (!this.connected) throw err("session.not_connected", "not connected to field");
    if (this.scenario === "flight") throw err("field.read_only", "the board is read-only here (flight_active)");
    const d = datasets().find((x) => x.id === req.data_file);
    if (!d) throw err("field.dataset_unknown", `${req.data_file} is not a dataset the board listed`);
    if (!d.usable) throw err("field.dataset_unusable", `${d.name}: ${d.problems.join(", ")}`);
    if (d.id === this.current) throw err("field.already", `${d.name} is the dataset the serial-HIL config names already`);
    this.switching = true;
    await wait(this.delay * 4);
    this.switching = false;
    if (this.scenario === "sudo") throw err("sudo.rejected", "sudo did not accept the password");
    const from = this.current;
    this.current = d.id;
    return { ok: true, from, to: d.id, name: d.name, area: d.area, backup: `${M}/.config_archive/Basir_HIL_06314e5_backups/serial_hil_dataset.cfg.20261108-101500.station.bak`, restarted: true, verified: true, frames_loaded: d.images, basir_error: null, error: null, view: this.view() };
  }

  async disconnect(): Promise<void> {
    this.connected = null;
    this.tries = 0;
  }
}
