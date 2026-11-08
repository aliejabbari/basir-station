// The new-board wizard's set-up steps in the browser demo: a board restored from basir_full_06314e5 without
// NVIDIA's GStreamer plugins, cmake or a map, with ~/hil_bench left root's; the plugins install, main builds and
// the switch runs through their real step names and lines. Nothing here touches a board.

import { api, type Unlisten } from "./api";
import type {
  BoardJob,
  BuildPlan,
  CameraFacts,
  CameraPlan,
  CameraSoftware,
  Capture,
  CleanupOutcome,
  CleanupPlan,
  CommitInfo,
  FinalCheck,
  NotOwned,
  PathsView,
  ReadyItem,
  RepoInfo,
  SwitchPlan,
  ToolFile,
} from "./provisionTypes";
import type { ProvBackend } from "./provisionApi";

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
const HOME = "/home/vns";
const MOJ = `${HOME}/Desktop/moj`;
const OLD = "Basir_HIL_06314e5";

const now = () => Date.now() / 1000;

/** What the demo board has installed (the sample rootfs of L4T R36.4.3). */
const HAVE: Record<string, string> = {
  "nvidia-l4t-core": "36.4.3-20250107174145",
  "nvidia-l4t-camera": "36.4.3-20250107174145",
  "libgstreamer1.0-0": "1.20.3-0ubuntu1.1",
  "libgstreamer-plugins-base1.0-0": "1.20.1-1ubuntu0.4",
  libegl1: "1.4.0-1",
  libc6: "2.35-0ubuntu3.8",
};

const COMMITS: CommitInfo[] = [
  { commit: "4b72589a3c1f0e2d9b8a7c6d5e4f30211a2b3c4d", short: "4b72589", date_unix: 1762497000, subject: "Flight config gets the frame-log keys the binary reads; build refuses a binary without DEM", refs: ["main", "origin/main"] },
  { commit: "7948b22c0ffee0ddba11ab1e5eed5ca1ab1e0001", short: "7948b22", date_unix: 1762310000, subject: "[poori] option, calibrated Quality", refs: ["feature/poori"] },
  { commit: "53cbbc6aa1b2c3d4e5f60718293a4b5c6d7e8f90", short: "53cbbc6", date_unix: 1761900000, subject: "LoMa TensorRT: README with the weights' release", refs: [] },
  { commit: "06314e5be0d317260272c6229ee5e2944188833a", short: "06314e5", date_unix: 1760700000, subject: "Tile mode: the atlas is cleared on the classical stream", refs: [] },
];

const TOOLS: ToolFile[] = [
  { name: "nvidia-l4t-gstreamer_36.4.3-20250107174145_arm64.deb", path: "/home/jabbari/.local/share/ir.basir.station/board-tools/nvidia-l4t-gstreamer_36.4.3-20250107174145_arm64.deb", size: 1413356, sha256: "93dbd3dc122b7181ab0a2573024dac972dd53c185830fcf1559b4d2b21870cb0", kind: "gstreamer", l4t: "36.4.3", verified: true, source: "bundled" },
  { name: "cmake-3.28.6-linux-aarch64.tar.gz", path: "/home/jabbari/.local/share/ir.basir.station/board-tools/cmake-3.28.6-linux-aarch64.tar.gz", size: 53907530, sha256: "7909cc2128ce9442c63ce674a0bfb0e4f4ce04cef667d887e15ad5670d594ba7", kind: "cmake", l4t: null, verified: true, source: "bundled" },
];

interface DemoWizView {
  done?: Set<string>;
  mapsVisited?: boolean;
}

/** What the main demo already did on the board (DEM copied, power mode, UART...). */
function wizDone(): Set<string> {
  const w = (api as unknown as { wiz?: DemoWizView }).wiz;
  const d = new Set(w?.done ?? []);
  if (w?.mapsVisited) d.add("maps_visited");
  return d;
}

export class DemoProv implements ProvBackend {
  private plugin = false;
  private cmake = false;
  private running = OLD;
  private built = new Set<string>([OLD]);
  private prev: string | null = null;
  private owned = false;
  private leftovers = [
    { path: `${MOJ}/runtime_libs.prev_1762574400`, kind: "folder" as const, bytes: 3.9e9, entries: 2140, partial: false },
    { path: `${MOJ}/${OLD}.prev_1762574400`, kind: "folder" as const, bytes: 1.21e9, entries: 5821, partial: false },
    { path: `${HOME}/hil_bench.prev_1762574400`, kind: "folder" as const, bytes: 2.6e9, entries: 812, partial: false },
    { path: "/etc/systemd/system/basir-hil.service.basir-1762574400", kind: "unit_copy" as const, bytes: 512, entries: 1, partial: false },
  ];
  private jobs = new Map<string, BoardJob>();
  private cbs = new Set<(p: BoardJob) => void>();

  private emit(p: BoardJob) {
    const c = { ...p, lines: [...p.lines] };
    this.jobs.set(p.id, c);
    this.cbs.forEach((cb) => cb(c));
  }

  private newJob(kind: string, total: number): BoardJob {
    return { id: `demo-prov-${Math.random().toString(36).slice(2, 9)}`, kind, state: "running", step: 0, total, label: "", sub: null, phase: null, lines: [], script: "", error: null, exit_code: null, started_unix: now(), ended_unix: null, flash_ok: false };
  }

  /** Walk a job through its steps, each with its lines and a pause. */
  private run(p: BoardJob, steps: [string, string[], number][], end?: () => void) {
    void (async () => {
      this.emit(p);
      for (let i = 0; i < steps.length; i++) {
        const [code, lines, ms] = steps[i];
        p.step = i + 1;
        p.label = code;
        p.sub = null;
        p.lines = [...p.lines, `== step ${i + 1}/${steps.length}: ${code}`].slice(-60);
        this.emit(p);
        const n = Math.max(1, lines.length);
        for (const l of lines) {
          await sleep(ms / n);
          const m = /^\[\s*(\d+)%\]/.exec(l);
          if (m && code === "compile") p.sub = Number(m[1]) / 100;
          p.lines = [...p.lines, l].slice(-60);
          this.emit(p);
        }
        if (!lines.length) await sleep(ms);
      }
      end?.();
      p.lines = [...p.lines, "== done"];
      p.state = "done";
      p.sub = null;
      p.ended_unix = now();
      this.emit(p);
    })();
  }

  boardTools = async () => TOOLS;
  importTool = async (path: string): Promise<ToolFile> => {
    await sleep(500);
    const name = path.split("/").pop() ?? path;
    return { ...TOOLS[0], name, path, source: "cache", verified: TOOLS.some((t) => t.name === name) };
  };
  downloadTools = async (names: string[]) => {
    await sleep(1500);
    return TOOLS.filter((t) => names.includes(t.name)).map((t) => ({ ...t, source: "cache" as const }));
  };
  releaseNames = async () => TOOLS.map((t) => t.name);

  private facts(): CameraFacts {
    return {
      l4t: "36.4.3", arch: "arm64", gst_inspect: true, plugin_version: this.plugin ? "36.4.3-20250107174145" : null, core_version: "36.4.3-20250107174145", camera_version: "36.4.3-20250107174145",
      elements: { nvarguscamerasrc: this.plugin, nvvidconv: this.plugin }, plugin_files: { nvarguscamerasrc: this.plugin, nvvidconv: this.plugin },
      nvargus_active: "active", nvargus_enabled: "enabled", nvargus_installed: true, video: ["/dev/video0"], sensor: "vi-output, imx296 2-001a",
    };
  }

  cameraSoftware = async (): Promise<CameraSoftware> => {
    await sleep(700);
    return { facts: this.facts(), ok: this.plugin, deb: TOOLS[0], no_deb: null };
  };
  cameraPlan = async (key: string): Promise<CameraPlan> => {
    await sleep(1100);
    const deps = ["nvidia-l4t-core (>> 36.4-0)", "nvidia-l4t-core (<< 36.5-0)", "nvidia-l4t-camera (>> 36.4-0)", "libgstreamer1.0-0 (>= 1.20)", "libgstreamer-plugins-base1.0-0 (>= 1.20)", "libegl1", "libc6 (>= 2.34)"];
    return {
      id: `demo-cam-${Date.now()}`, key, facts: this.facts(), deb: TOOLS[0], remote: `${HOME}/.basir_station/tools/${TOOLS[0].name}`,
      check: {
        ok: true, error: null, package: "nvidia-l4t-gstreamer", version: "36.4.3-20250107174145", arch: "arm64", board_arch: "arm64", arch_ok: true, installed: this.plugin ? "36.4.3-20250107174145" : null,
        depends: deps.map((d) => ({ text: d, ok: true, have: `${d.split(" ")[0]} ${HAVE[d.split(" ")[0]] ?? "1.0"}`, field: "Depends" })), missing: [],
      },
      installed: this.plugin, restart_hil: true, steps: ["install", "elements", "nvargus", "restart_basir", "verify"],
      commands: [`sudo dpkg -i ${HOME}/.basir_station/tools/${TOOLS[0].name}`, "gst-inspect-1.0 nvarguscamerasrc && gst-inspect-1.0 nvvidconv", "sudo systemctl restart nvargus-daemon", "sudo systemctl restart basir-hil"],
      notes: [{ code: "camsw.match", params: { l4t: "36.4.3", version: "36.4.3-20250107174145", deps: deps.length } }], problems: [],
    };
  };
  cameraStart = async (): Promise<string> => {
    const p = this.newJob("camera_software", 5);
    this.run(p, [
      ["install", ["Selecting previously unselected package nvidia-l4t-gstreamer.", "Unpacking nvidia-l4t-gstreamer (36.4.3-20250107174145) ...", "Setting up nvidia-l4t-gstreamer (36.4.3-20250107174145) ..."], 2400],
      ["elements", ["  gst-inspect-1.0 nvarguscamerasrc: found", "  gst-inspect-1.0 nvvidconv: found"], 1400],
      ["nvargus", ["  nvargus-daemon restarted"], 900],
      ["restart_basir", ["  basir-hil restarted (it reads the GStreamer plugins only when it starts)"], 700],
      ["verify", ["  nvargus-daemon: active"], 600],
    ], () => (this.plugin = true));
    return p.id;
  };
  capture = async (): Promise<Capture> => {
    await sleep(2600);
    if (!this.plugin) return { ok: false, error: 'GStreamer parse error: no element "nvarguscamerasrc"', bytes: 0, width: null, height: null, jpeg_b64: null, stopped: ["basir-hil.service"] };
    // a small grey gradient stands in for the frame
    const c = document.createElement("canvas");
    c.width = 728;
    c.height = 544;
    const g = c.getContext("2d");
    if (g) {
      const grd = g.createLinearGradient(0, 0, 728, 544);
      grd.addColorStop(0, "#5b6b4f");
      grd.addColorStop(1, "#c9b98f");
      g.fillStyle = grd;
      g.fillRect(0, 0, 728, 544);
      g.fillStyle = "rgba(255,255,255,0.7)";
      g.font = "20px monospace";
      g.fillText("IMX296 1456x1088 · nvarguscamerasrc", 24, 40);
    }
    const b64 = c.toDataURL("image/jpeg", 0.8).split(",")[1] ?? null;
    return { ok: true, error: null, bytes: 182344, width: 1456, height: 1088, jpeg_b64: b64, stopped: ["basir-hil.service"] };
  };

  codeInfo = async (repo: string | null): Promise<RepoInfo> => {
    await sleep(300);
    return { path: repo || "/home/jabbari/BASIR_HIL", subdir: "moj/Basir_HIL", ok: true, error: null, branches: COMMITS.filter((c) => c.refs.length), recent: COMMITS, default: COMMITS[0] };
  };

  buildPlan = async (key: string, repo: string | null, rev: string | null, switchAfter: boolean): Promise<BuildPlan> => {
    await sleep(1400);
    const c = COMMITS.find((x) => x.short === rev || x.commit === rev || x.refs.includes(rev ?? "")) ?? COMMITS[0];
    const build = `Basir_HIL_${c.short}`;
    const state = this.running === build ? "current" : this.built.has(build) ? "built" : "build";
    const steps = state === "build" ? ["clock", "cmake", "upload", "prepare", "source", "carry", "configure", "check", "compile", "selftest", "binary", ...(switchAfter ? ["link", "restart", "verify"] : [])] : state === "built" ? ["link", "restart", "verify"] : [];
    const cache = [
      ["OpenCV_DIR", `${MOJ}/libs/opencv-4.8.0/lib/cmake/opencv4`, "PATH"], ["ONNXRUNTIME_INCLUDE_DIR", `${MOJ}/libs/onnxruntime/include`, "PATH"], ["ONNXRUNTIME_LIBRARY", `${MOJ}/libs/onnxruntime/lib/libonnxruntime.so`, "FILEPATH"],
      ["GDAL_INCLUDE_DIR", `${MOJ}/gdal_dev/include/gdal`, "PATH"], ["GDAL_LIBRARY", `${MOJ}/gdal_dev/lib/libgdal.so`, "FILEPATH"],
      ["BASIR_ENABLE_DEM", "ON", "BOOL"], ["BASIR_ENABLE_CLASSICAL", "ON", "BOOL"], ["BASIR_ENABLE_EDM", "OFF", "BOOL"], ["BASIR_ENABLE_LIGHTGLUE", "ON", "BOOL"], ["BASIR_ENABLE_REDI", "ON", "BOOL"],
      ["CMAKE_CUDA_COMPILER", `${HOME}/hil_bench/trt/cuda-12.6/bin/nvcc`, "FILEPATH"], ["CUDAToolkit_ROOT", `${HOME}/hil_bench/trt/cuda-12.6`, "PATH"], ["CMAKE_CUDA_ARCHITECTURES", "87", "STRING"],
      ["REDI_TRT_ROOT", `${HOME}/hil_bench/trt/TensorRT-10.3`, "PATH"], ["CMAKE_BUILD_TYPE", "Release", "STRING"],
    ].map(([key, value, ty]) => ({ key, value, ty, from_old: true, exists: ty === "PATH" || ty === "FILEPATH" ? true : null, replaced: null }));
    return {
      id: `demo-build-${Date.now()}`, key, repo: repo || "/home/jabbari/BASIR_HIL", commit: c, build, new_dir: `${MOJ}/${build}`, moj: MOJ,
      old: { name: this.running, dir: `${MOJ}/${this.running}`, commit: this.running.slice(10), ld_paths: [`${MOJ}/runtime_libs`] }, old_known: true, newer: c.short !== "06314e5",
      state, replaces_partial: false,
      carry: [{ rel: "config/serial_hil_python_like.cfg", rewrite: false }, { rel: "run_basir_hil.sh", rewrite: true }],
      merges: [{
        rel: "config/serial_hil_imx_flight.cfg", appended: ["poori"],
        differing: [{ key: "map.lens_cx", board: "745.52", git: "713.6" }, { key: "map.lens_cy", board: "579.31", git: "589.8" }, { key: "matcher.2.enabled", board: "false", git: "true" }, { key: "matcher.4.type", board: "loma_trt", git: null }],
        diff: [
          { op: " ", old: 118, new: 118, text: "[classical]" }, { op: " ", old: 119, new: 119, text: "enabled = true" }, { op: "+", old: null, new: 120, text: "" },
          { op: "+", old: null, new: 121, text: `# [poori] added from git ${c.short} by BASIR Station (the board's other sections are its own)` }, { op: "+", old: null, new: 122, text: "[poori]" },
          { op: "+", old: null, new: 123, text: "enabled = false" }, { op: "+", old: null, new: 124, text: "port = /dev/ttyTHS1" }, { op: "+", old: null, new: 125, text: "baud = 115200" },
        ],
      }],
      keep_board: [], regenerated: ["CMakeLists.txt"], git_changed: 4, git_changed_examples: ["config/serial_hil_imx_flight.cfg", "src/app/main.cpp", "src/poori/protocol.cpp", "tools/poori_tool.cpp"],
      cache, cmake_args: cache.map((x) => `-D${x.key}:${x.ty}=${x.value}`), cuda_bin: `${HOME}/hil_bench/trt/cuda-12.6/bin`,
      cmake: `${HOME}/tools/cmake-3.28.6-linux-aarch64/bin/cmake`, cmake_upload: this.cmake ? null : TOOLS[1], clock_skew_s: -2, free: 412e9, need: 4 * 2 ** 30, jobs: 5, selftests: ["basir_poori_tool --selftest"],
      switch: switchAfter || state === "built" ? { moj: MOJ, link: "Basir_HIL", from: this.running, to: build, units: ["basir-bridge.service", "basir-hil.service"], logs: ["run_outputs/service_logs/basir_service.log", "run_outputs/service_logs/masih_bridge.log"] } : null,
      steps,
      commands: state !== "build" ? [] : [
        `git -C /home/jabbari/BASIR_HIL archive --prefix=${build}/ ${c.short}:moj/Basir_HIL | zstd > ${build}.tar.zst  (this computer)`,
        "tar -xzf cmake-3.28.6-linux-aarch64.tar.gz -C ~/tools",
        `rsync -a --exclude=/build --exclude=/build_try --exclude=/run_outputs ${MOJ}/${this.running}/ ${MOJ}/${build}/`,
        `tar -xf ~/basir_incoming/${build}.tar.zst -C ${MOJ}`,
        "cp deploy/CMakeLists.jetson.txt CMakeLists.txt; echo <commit> > DEPLOYED_COMMIT",
        `PATH=${HOME}/hil_bench/trt/cuda-12.6/bin:$PATH ~/tools/cmake-3.28.6-linux-aarch64/bin/cmake -S . -B build ...`,
        "grep -- -DBASIR_HAS_GDAL=1 build/CMakeFiles/basir_lib.dir/flags.make",
        "nohup make -C build -j5 > ~/.basir_station/jobs/<job>.log &",
        "build/basir_poori_tool --selftest",
      ],
      notes: state === "build" ? [{ code: "build.config_moved", params: { file: "run_basir_hil.sh", from: this.running, to: build } }, ...(c.short === "7948b22" ? [] : [{ code: "build.bridge_slow_stop", params: { build } }])] : [], problems: [],
      // the new build's config folder: its flight config, the serial HIL config made from it, its run config
      configs: state !== "build" ? null : {
        keep: ["serial_hil_dataset.cfg", "serial_hil_imx_flight.cfg", "serial_hil_python_like.cfg"], flight: "serial_hil_imx_flight.cfg", hil: "serial_hil_dataset.cfg", hil_why: null,
        archive: `${MOJ}/.config_archive/${build}_${new Date().toISOString().replace(/[-:]/g, "").replace("T", "-").slice(0, 15)}`,
        archived: ["abyek_loma_nano.cfg", "abyek_rgb_full.cfg", "hil_camera_serial.cfg", "kashan2_gps_north.cfg", "kashan_loma_nano.cfg", "kashan_rgb_full.cfg", "mostafalogger_rgb.cfg", "python_like_raymon2.cfg", "serial_hil_imx_camera.cfg", "varamin_minima_lg_512_fp16.cfg"],
      },
    };
  };

  private switchSteps(from: string, to: string): [string, string[], number][] {
    return [
      ["link", ["  run_outputs/service_logs/basir_service.log made as vns", "  run_outputs/service_logs/masih_bridge.log made as vns", `  Basir_HIL: ${from} -> ${to}`], 1100],
      ["restart", ["  basir-bridge stopped (6 s; after 5 s it is killed) and started again", "  systemctl restart basir-bridge.service basir-hil.service", "  basir-bridge: active (running), basir-hil: activating (start) · 2 s", "  basir-bridge: active (running), basir-hil: active (running) after 4 s"], 3800],
      ["verify", [`  basir runs ${MOJ}/${to}/build/basir`], 1800],
    ];
  }

  buildStart = async (_key: string, planId: string): Promise<string> => {
    const plan = await this.buildPlan("", null, null, true);
    void planId;
    const b = plan.build;
    const p = this.newJob("board_build", plan.steps.length);
    const make: string[] = [];
    for (let i = 1; i <= 100; i += 7) make.push(`[${String(i).padStart(3)}%] Building CXX object src/CMakeFiles/basir_lib.dir/part_${i}.cpp.o`);
    make.push("[100%] Linking CXX executable basir", "  compiled in 118 s");
    const from = this.running;
    const steps: [string, string[], number][] = [
      ["clock", ["  the board's clock is right (-2 s)"], 500],
      ["cmake", [this.cmake ? "  ~/tools/cmake-3.28.6-linux-aarch64/bin/cmake is on the board" : "  cmake-3.28.6-linux-aarch64.tar.gz in ~/tools (cmake version 3.28.6)"], this.cmake ? 400 : 2200],
      ["upload", [`  ${b}.tar.zst (96.4 MB) from /home/jabbari/BASIR_HIL`, "  sent and checked (SHA-256)"], 2600],
      ["prepare", [`  ${from} copied without build/, build_try/, run_outputs/ (rsync)`], 1400],
      ["source", [], 800],
      ["carry", ["  config/serial_hil_python_like.cfg kept from " + from, `  run_basir_hil.sh kept from ${from} (CONFIG= now in the new build)`, "  config/serial_hil_imx_flight.cfg: the board's file with [poori] from git", "  config/serial_hil_dataset.cfg made from the flight config (the recording's frames, the live camera off)", `  config/: serial_hil_dataset.cfg, serial_hil_imx_flight.cfg, serial_hil_python_like.cfg; 52 set aside in ${plan.configs?.archive ?? ""}`, "  deploy/CMakeLists.jetson.txt -> CMakeLists.txt", `  DEPLOYED_COMMIT ${plan.commit.commit}`], 1200],
      ["configure", ["  -- The CXX compiler identification is GNU 11.4.0", "  -- Found CUDAToolkit: /home/vns/hil_bench/trt/cuda-12.6/include (found version \"12.6.68\")", "  -- Found OpenCV: /home/vns/Desktop/moj/libs/opencv-4.8.0 (found version \"4.8.0\")", "  -- GDAL 3.4.1: DEM support on", "  -- Configuring done (6.2s)", "  -- Generating done (0.3s)"], 2600],
      ["check", ["  flags: BASIR_HAS_CLASSICAL BASIR_HAS_DEM BASIR_HAS_GDAL BASIR_HAS_LOMA BASIR_HAS_REDI"], 700],
      ["compile", make, 6500],
      ["selftest", ["  poori selftest: 14 frames round-trip, CRC ok", "  basir_poori_tool --selftest: ok"], 900],
      ["binary", ["  build/basir 18734112 bytes"], 400],
      ...this.switchSteps(from, b),
    ];
    this.run(p, steps, () => {
      this.cmake = true;
      this.built.add(b);
      this.prev = from;
      this.running = b;
    });
    return p.id;
  };

  cmakeInstall = async () => {
    await sleep(2500);
    this.cmake = true;
    return { path: `${HOME}/tools/cmake-3.28.6-linux-aarch64/bin/cmake`, version: "cmake version 3.28.6" };
  };

  switchPlan = async (key: string, toBuild: string): Promise<SwitchPlan> => {
    await sleep(400);
    return {
      id: `demo-sw-${Date.now()}`, key, moj: MOJ, from: this.running, to: toBuild, to_dir: `${MOJ}/${toBuild}`, units: ["basir-bridge.service", "basir-hil.service"],
      logs: ["run_outputs/service_logs/basir_service.log", "run_outputs/service_logs/masih_bridge.log"],
      commands: [`touch ${toBuild}/run_outputs/service_logs/basir_service.log ...`, `ln -s ${toBuild} Basir_HIL.station-new && mv -T Basir_HIL.station-new Basir_HIL`, "sudo sh -c 'timeout 5 systemctl stop basir-bridge.service || systemctl kill --signal=SIGKILL basir-bridge.service; systemctl start --no-block basir-bridge.service; systemctl restart basir-hil.service'"],
      notes: [{ code: "build.bridge_slow_stop", params: { build: toBuild } }],
      problems: this.running === toBuild ? [{ code: "switch.already", params: { build: toBuild } }] : [],
    };
  };
  switchStart = async (_key: string, planId: string): Promise<string> => {
    void planId;
    const to = this.prev ?? OLD;
    const from = this.running;
    const p = this.newJob("board_switch", 3);
    this.run(p, this.switchSteps(from, to), () => {
      this.prev = from;
      this.running = to;
    });
    return p.id;
  };
  restart = async (): Promise<string> => {
    const p = this.newJob("services_restart", 2);
    this.run(p, [this.switchSteps(this.running, this.running)[1], ["verify", [`  basir runs ${MOJ}/${this.running}/build/basir`], 1200]]);
    return p.id;
  };

  cleanupPlan = async (key: string): Promise<CleanupPlan> => {
    await sleep(900);
    return { id: `demo-clean-${Date.now()}`, key, items: this.leftovers, total: this.leftovers.reduce((a, b) => a + b.bytes, 0), commands: this.leftovers.map((i) => `sudo rm -rf ${i.path}`) };
  };
  cleanupRun = async (_key: string, _planId: string, only: string[] | null): Promise<CleanupOutcome> => {
    await sleep(1600);
    const gone = this.leftovers.filter((l) => !only || only.includes(l.path));
    this.leftovers = this.leftovers.filter((l) => !gone.includes(l));
    return { removed: gone.map((g) => g.path), failed: [], freed: gone.reduce((a, b) => a + b.bytes, 0) };
  };
  owners = async (): Promise<NotOwned[]> => {
    await sleep(500);
    return this.owned ? [] : [{ path: `${HOME}/hil_bench`, owner_uid: 0, others: 812, example: `${HOME}/hil_bench/trt` }, { path: `${MOJ}/libs`, owner_uid: 0, others: 214, example: `${MOJ}/libs/opencv-4.8.0` }];
  };
  ownersFix = async (): Promise<NotOwned[]> => {
    await sleep(1200);
    this.owned = true;
    return [];
  };

  configPaths = async (): Promise<PathsView> => {
    await sleep(400);
    const d = wizDone();
    const mapOk = d.has("maps_visited");
    const demOk = d.has("dem") || d.has("dem_config");
    const tiles = { key: "map.tiles_root", value: `${MOJ}/data/map/Sattlite/merged_all`, path: `${MOJ}/data/map/Sattlite/merged_all`, exists: mapOk };
    const dem = { key: "map.dem_path", value: `${MOJ}/data/map/DEM/esfahan.tif`, path: `${MOJ}/data/map/DEM/esfahan.tif`, exists: demOk };
    const missing = [tiles, dem].filter((x) => !x.exists);
    return {
      config: `${MOJ}/${this.running}/config/serial_hil_imx_flight.cfg`, tiles_root: tiles, dem,
      models: [{ key: "matcher.4.loma_engine_path", value: `${MOJ}/LoMa/engines/loma_e2e_416_1200_m16_typed.engine`, path: `${MOJ}/LoMa/engines/loma_e2e_416_1200_m16_typed.engine`, exists: true }],
      other_missing: [], tile_candidates: mapOk ? [tiles.path] : [], dem_candidates: demOk ? [dem.path] : ["/home/vns/Desktop/moj/data/map/DEM/tehran_abyek_dem.tif"],
      restart_loop: missing.length ? { restarts: 200, active: "activating", sub: "auto-restart", missing, binary_missing: false, config_missing: false } : null,
    };
  };

  finalCheck = async (_key: string, expect: string | null): Promise<FinalCheck> => {
    await sleep(1200);
    const d = wizDone();
    const paths = await this.configPaths();
    const loop = paths.restart_loop;
    const st = (ok: boolean, warn = false) => (ok ? "ok" : warn ? "warn" : "fail") as ReadyItem["state"];
    const runningCommit = this.running.slice(10);
    const items: ReadyItem[] = [
      { id: "services", state: st(!loop), params: { basir_hil: loop ? "auto-restart" : "running", basir_bridge: "running", restarts: loop ? 200 : 0, looping: !!loop, missing: loop?.missing.map((m) => m.path) ?? [] }, fix: loop ? { kind: "step", step: "maps" } : null },
      { id: "build", state: st(!expect || expect.startsWith(runningCommit)), params: { build: this.running, running: this.running, commit: runningCommit, expect, exe: `${MOJ}/${this.running}/build/basir`, deleted: false }, fix: { kind: "step", step: "software" } },
      { id: "camera_plugin", state: st(this.plugin), params: { elements: { nvarguscamerasrc: this.plugin, nvvidconv: this.plugin }, version: this.plugin ? "36.4.3-20250107174145" : null, l4t: "36.4.3" }, fix: { kind: "step", step: "camera_driver" } },
      { id: "camera_sensor", state: st(d.has("camera_driver") || true), params: { video: ["/dev/video0"] }, fix: null },
      { id: "map", state: st(!!paths.tiles_root?.exists), params: { path: paths.tiles_root?.path, zoom18_columns: paths.tiles_root?.exists ? 4211 : null }, fix: { kind: "step", step: "maps" } },
      { id: "dem", state: st(!!paths.dem?.exists), params: { path: paths.dem?.path }, fix: { kind: "step", step: "dem" } },
      { id: "models", state: "ok", params: { count: 1, missing: [] }, fix: null },
      { id: "uart", state: st(d.has("uart_setup")), params: { port: "/dev/ttyTHS1", getty: d.has("uart_setup") ? null : "serial-getty@ttyTHS1.service", dialout: d.has("uart_setup") }, fix: { kind: "action", action: { kind: "prepare_uart" } } },
      { id: "power", state: st(d.has("power"), true), params: { mode: d.has("power") ? "MAXN_SUPER" : "15W", best: "MAXN_SUPER" }, fix: { kind: "action", action: { kind: "set_power_mode", mode: "MAXN_SUPER" } } },
      { id: "clock", state: st(true), params: { skew_s: 1 }, fix: null },
      { id: "folders", state: st(this.owned), params: { paths: this.owned ? [] : [`${HOME}/hil_bench`, `${MOJ}/libs`], count: this.owned ? 0 : 1026 }, fix: { kind: "ownership", paths: [`${HOME}/hil_bench`, `${MOJ}/libs`] } },
    ].map((i) => (i.state === "ok" ? { ...i, fix: null } : i)) as ReadyItem[];
    return { items, ready: items.every((i) => i.state !== "fail"), camera: this.facts(), restart_loop: loop, not_owned: await this.owners() };
  };

  job = async (id: string) => this.jobs.get(id) ?? null;
  onJob = async (cb: (p: BoardJob) => void): Promise<Unlisten> => {
    this.cbs.add(cb);
    return () => this.cbs.delete(cb);
  };
}
