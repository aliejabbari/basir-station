// The new-board wizard in the browser demo: a kit that is half prepared, a module that appears in
// recovery mode a few seconds after the recovery step opens, a flash that runs through its steps and
// l4t_initrd_flash.sh's own lines, a board that answers on SSH after its first boot, and the BASIR steps
// whose checks turn green as their plans "run". Nothing here touches a real board or this computer.

import type {
  Action,
  AddrCheck,
  ArchivePlan,
  ArchiveSet,
  CarrierId,
  CarrierInfo,
  FlashPlan,
  FlashRequest,
  JobProgress,
  KitCheck,
  L4tKit,
  LocalArchive,
  MapCopyProgress,
  Plan,
  PreparePlan,
  PrepareRequest,
  RecoveryDevice,
  WizardEnv,
  WizardState,
} from "./types";

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** The profile id the demo gives the board the wizard flashed (it shows the troubled demo board's data). */
export const DEMO_NEW_BOARD = "demo-new";

export const DEMO_CARRIERS: CarrierInfo[] = [
  {
    carrier: "seeed_a603",
    board_conf: "jetson-orin-nano-devkit-super",
    overlay_archive: "603_jp62.tar.gz",
    overlay_md5: "748eaf0eb15860340778b95c46151519",
    overlay_dir: "603_jp62",
    camera_dtbo: "tegra234-camera-imx296-a603-portA-pol0.dtbo",
    camera_port: "W9 (15-pin CSI)",
    usb_port: "Micro-USB",
    recovery_pins: "PIN 3 + PIN 4 of the 14-pin header",
    power_input: "DC jack (9-20 V)",
    iface: "enP8p1s0",
    tested: true,
  },
  {
    carrier: "orin_nano_devkit",
    board_conf: "jetson-orin-nano-devkit-super",
    overlay_archive: null,
    overlay_md5: null,
    overlay_dir: null,
    camera_dtbo: "tegra234-camera-imx296-devkit.dtbo",
    camera_port: "J20 / CAM0 (22-pin CSI)",
    usb_port: "USB Type-C",
    recovery_pins: "FC REC + GND (button header, pins 9-10)",
    power_input: "DC barrel jack (19 V)",
    iface: "enP8p1s0",
    tested: true,
  },
  {
    carrier: "recomputer_j401",
    board_conf: "jetson-orin-nano-devkit-super",
    overlay_archive: null,
    overlay_md5: null,
    overlay_dir: null,
    camera_dtbo: "tegra234-camera-imx296-devkit.dtbo",
    camera_port: "CSI0 (22-pin)",
    usb_port: "USB Type-C",
    recovery_pins: "FC REC + GND",
    power_input: "DC jack (12-19 V)",
    iface: "enP8p1s0",
    tested: false,
  },
];

const KIT_STEPS = [
  "Check the archives (md5) and this computer",
  "Extract the NVIDIA BSP (Jetson Linux R36.4.3)",
  "Extract the sample root filesystem as root",
  "Apply the carrier overlay",
  "Install the flashing tools on this computer",
  "Apply the NVIDIA binaries to the rootfs",
  "Verify the kit",
];

const FLASH_STEPS = [
  "Check this computer and the L4T folder",
  "Strip ACLs from the rootfs",
  "Create the user, host name and licence acceptance",
  "Disable the first-boot wizard",
  "Enable SSH at boot",
  "Add the user to the hardware groups",
  "Write the static IP (NetworkManager keyfile)",
  "Audit rootfs permissions",
  "Wait for the board in recovery mode",
  "Flash the board",
];

const FLASH_LINES: [string, string, number][] = [
  ["Create folder to store images to flash", "images", 0.03],
  ["Generate image for internal storage devices", "images", 0.08],
  ["Generate image for external storage devices", "images", 0.22],
  ["Generate images to be flashed", "images", 0.3],
  ["Create flash environment 0", "boot", 0.38],
  ["Waiting for target to boot-up...", "boot", 0.42],
  ["Device has booted into initrd. You can ssh to the target by the command:", "boot", 0.48],
  ["[ 312.6] Successfully flash the qspi", "qspi", 0.58],
  ["[ 318.2] Successfully create gpt for external device", "gpt", 0.62],
  ["Writing APP partition with system.img", "app", 0.66],
  ["[ 701.9] Successfully flash the external device", "verify", 0.95],
  ["Flash is successful", "verify", 1.0],
];

const KIT = "/data/a603_jp62/Linux_for_Tegra";

function kitOf(ready: boolean): L4tKit {
  return {
    path: KIT,
    release: "36.4.3",
    rootfs_populated: true,
    binaries_applied: ready,
    rootfs_ownership_ok: true,
    board_confs: ["jetson-orin-nano-devkit", "jetson-orin-nano-devkit-super", "jetson-orin-nano-devkit-super-nvme", "p3768-0000-p3767-0000-a0"],
    vendor_confs: [],
    camera_driver: false,
    camera_driver_evidence: null,
    missing_files: [],
    world_writable_scripts: [],
    existing_users: [],
  };
}

function load(key: string): string | null {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

function store(key: string, v: string) {
  try {
    window.localStorage.setItem(key, v);
  } catch {
    /* the demo works without it */
  }
}

export class DemoWizard {
  private jobs = new Map<string, JobProgress>();
  private jobCbs = new Set<(p: JobProgress) => void>();
  private kitReady = false;
  private recoverySince: number | null = null;
  private sshSince: number | null = null;
  /** What the demo board has been given (checks that turned green). */
  readonly done = new Set<string>();
  /** The map page looked at the demo board after the DEM arrived. */
  mapsVisited = false;

  env = async (): Promise<WizardEnv> => ({ flash_supported: true, pkexec: true, carriers: DEMO_CARRIERS, archive_dirs: ["/data/a603_jp62"], dems: ["/data/basir_sitl/abyek_dem/tehran_abyek_dem.tif"], home: "/home/jabbari" });

  private check(carrier: CarrierId): KitCheck {
    const k = kitOf(this.kitReady);
    const a603 = carrier === "seeed_a603";
    const problems = this.kitReady ? [] : [{ code: "binaries", detail: "" }];
    return {
      path: KIT,
      carrier,
      kit: k,
      release_ok: true,
      overlay: a603 ? { name: "603_jp62", matched: ["p3768-0000-p3767-0000-a0.conf", "kernel/Image"], mismatched: [], missing: [], applied: true } : null,
      board_conf: "jetson-orin-nano-devkit-super",
      board_conf_present: true,
      ready: this.kitReady,
      problems,
    };
  }

  kitFind = async (_extra: string[], carrier: CarrierId): Promise<KitCheck[]> => {
    await sleep(500);
    return [this.check(carrier)];
  };
  kitCheck = async (_path: string, carrier: CarrierId): Promise<KitCheck | null> => {
    await sleep(300);
    return this.check(carrier);
  };
  kitArchives = async (dir: string, carrier: CarrierId, md5: boolean): Promise<ArchiveSet> => {
    await sleep(md5 ? 1600 : 300);
    const a = (role: "bsp" | "rootfs" | "overlay", name: string, size: number, m: string) => ({ role, name, path: `${dir}/${name}`, size, expected_md5: m, md5: md5 ? m : null, md5_ok: md5 ? true : null });
    const archives = [a("bsp", "Jetson_Linux_R36.4.3_aarch64.tbz2", 715765074, "a6aa0a131d2fa720273a5ddb02e425ba"), a("rootfs", "Tegra_Linux_Sample-Root-Filesystem_R36.4.3_aarch64.tbz2", 1827877026, "70889e8b24ee55e1982eb95ccaf07776")];
    if (carrier === "seeed_a603") archives.push(a("overlay", "603_jp62.tar.gz", 17039917, "748eaf0eb15860340778b95c46151519"));
    return { dir, carrier, archives, complete: true, free_bytes: 212e9 };
  };
  kitPreparePlan = async (req: PrepareRequest): Promise<PreparePlan> => {
    const set = await this.kitArchives(req.archives_dir, req.carrier, true);
    return {
      request: req,
      l4t_dir: `${req.dest_dir}/Linux_for_Tegra`,
      resume: true,
      already: [false, true, true, req.carrier === "seeed_a603", false, this.kitReady, false],
      archives: set.archives,
      steps: KIT_STEPS,
      commands: [
        "tar xf Jetson_Linux_R36.4.3_aarch64.tbz2",
        "sudo tar xpf Tegra_Linux_Sample-Root-Filesystem_R36.4.3_aarch64.tbz2 -C Linux_for_Tegra/rootfs/",
        "tar zxpf 603_jp62.tar.gz",
        "sudo cp -r 603_jp62/Linux_for_Tegra/* Linux_for_Tegra/",
        "cd Linux_for_Tegra && sudo ./tools/l4t_flash_prerequisites.sh",
        "sudo ./apply_binaries.sh",
      ],
      script_name: `basir-kit-${req.carrier}.sh`,
      need_bytes: 13.4e9,
      free_bytes: 212e9,
    };
  };

  private emit(p: JobProgress) {
    this.jobs.set(p.id, p);
    const copy = { ...p, lines: [...p.lines] };
    this.jobCbs.forEach((cb) => cb(copy));
  }

  private job(kind: "kit" | "flash", total: number): JobProgress {
    return { id: `demo-job-${Date.now()}`, kind, state: "running", step: 0, total, label: "", sub: null, phase: null, lines: [], script: `/home/jabbari/.local/share/basir-station/flash/basir-${kind}.sh`, error: null, exit_code: null, started_unix: Date.now() / 1000, ended_unix: null, flash_ok: false };
  }

  private line(p: JobProgress, l: string) {
    p.lines = [...p.lines, l].slice(-60);
  }

  kitPrepareStart = async (req: PrepareRequest): Promise<string> => {
    const plan = await this.kitPreparePlan(req);
    const p = this.job("kit", KIT_STEPS.length);
    this.emit(p);
    void (async () => {
      for (let i = 0; i < KIT_STEPS.length; i++) {
        p.step = i + 1;
        p.label = KIT_STEPS[i];
        this.line(p, `== step ${i + 1}/${KIT_STEPS.length}: ${KIT_STEPS[i]}`);
        this.emit(p);
        await sleep(plan.already[i] ? 500 : 1400);
        if (plan.already[i]) this.line(p, "  already done: kept as it is");
        else if (i === 4) this.line(p, "  ok: every package of l4t_flash_prerequisites.sh is installed");
        else if (i === 5) {
          for (const l of ["Using rootfs directory of: /data/a603_jp62/Linux_for_Tegra/rootfs", "Installing extlinux.conf into /boot/extlinux in target rootfs", "Extracting the NVIDIA user space components to /data/a603_jp62/Linux_for_Tegra/rootfs", "Success!"]) {
            this.line(p, l);
            this.emit(p);
            await sleep(450);
          }
          this.line(p, "  ok: NVIDIA binaries applied");
        } else this.line(p, "  ok");
        this.emit(p);
      }
      this.line(p, "  ok: kit ready: /data/a603_jp62/Linux_for_Tegra (jetson-orin-nano-devkit-super)");
      this.line(p, "== done");
      p.state = "done";
      p.exit_code = 0;
      p.ended_unix = Date.now() / 1000;
      this.kitReady = true;
      this.emit(p);
    })();
    return p.id;
  };
  kitPrepareTerminal = async () => "/home/jabbari/.local/share/basir-station/flash/basir-kit-seeed_a603.sh";

  rootJob = async (id: string) => this.jobs.get(id) ?? null;
  onRootJob = async (cb: (p: JobProgress) => void) => {
    this.jobCbs.add(cb);
    return () => this.jobCbs.delete(cb);
  };

  recoveryDevices = async (): Promise<RecoveryDevice[]> => {
    // the module "appears" a few seconds after the recovery step started asking
    if (this.recoverySince == null) this.recoverySince = Date.now();
    if (Date.now() - this.recoverySince < 6000) return [];
    return [{ bus_path: "3-7", product_id: "7523", model: "Jetson Orin Nano 8GB (p3767-0003/0005)", orin_nano_family: true, serial: "1423125010821" }];
  };

  checkAddr = async (ipCidr: string): Promise<AddrCheck> => {
    await sleep(700);
    const ip = ipCidr.split("/")[0];
    const used = ip === "10.0.0.2" || ip === "10.0.0.10";
    return { ip, in_use: used, open_ports: used ? [22] : [], ssh_banner: used ? "SSH-2.0-OpenSSH_8.9p1 Ubuntu-3ubuntu0.13" : null, reachable_subnet: ip.startsWith("10.0.0."), is_self: ip === "10.0.0.10", known: ip === "10.0.0.2" ? ["vns-02 (1423125011012)"] : [] };
  };

  flashPlan = async (req: FlashRequest): Promise<FlashPlan> => {
    await sleep(400);
    if (!req.password) throw { code: "plan.invalid", message: "the password is empty" };
    const ip = req.ip_cidr.split("/")[0];
    return {
      l4t_release: "36.4.3",
      board_conf: req.board_conf,
      storage: req.storage,
      external_device: "nvme0n1p1",
      user: req.user,
      hostname: req.hostname,
      ip,
      warnings: [
        { code: "no_camera_driver", message: "No IMX296 driver was found in this L4T." },
        { code: "no_gateway", message: "No gateway: the board gets no default route (isolated LAN)." },
      ],
      steps: FLASH_STEPS,
      flash_command: `ADDITIONAL_DTB_OVERLAY_OPT=BootOrderNvme.dtbo ./tools/kernel_flash/l4t_initrd_flash.sh --external-device nvme0n1p1 -c tools/kernel_flash/flash_l4t_t234_nvme.xml -p "-c bootloader/generic/cfg/flash_t234_qspi.xml" --showlogs --network usb0 ${req.board_conf} internal`,
    };
  };

  flashStart = async (req: FlashRequest): Promise<string> => {
    await this.flashPlan(req);
    const p = this.job("flash", FLASH_STEPS.length);
    this.emit(p);
    void (async () => {
      for (let i = 0; i < FLASH_STEPS.length; i++) {
        p.step = i + 1;
        p.label = FLASH_STEPS[i];
        p.sub = null;
        p.phase = null;
        this.line(p, `== step ${i + 1}/${FLASH_STEPS.length}: ${FLASH_STEPS[i]}`);
        this.emit(p);
        await sleep(i < 8 ? 700 : 1000);
        this.line(p, i === 8 ? "  ok: one Orin Nano/NX in recovery mode" : "  ok");
        this.emit(p);
      }
      for (const [l, phase, f] of FLASH_LINES) {
        this.line(p, l);
        p.sub = f;
        p.phase = phase;
        if (f >= 1) p.flash_ok = true;
        this.emit(p);
        await sleep(phase === "images" ? 1300 : phase === "app" ? 3200 : 1100);
      }
      this.line(p, "  ok: flashed jetson-orin-nano-devkit-super to nvme0n1p1");
      this.line(p, `    ssh ${req.user}@${req.ip_cidr.split("/")[0]}`);
      this.line(p, "== done");
      p.state = "done";
      p.exit_code = 0;
      p.ended_unix = Date.now() / 1000;
      this.emit(p);
    })();
    return p.id;
  };

  sshReady = async (): Promise<string | null> => {
    if (this.sshSince == null) this.sshSince = Date.now();
    await sleep(400);
    return Date.now() - this.sshSince > 7000 ? "SSH-2.0-OpenSSH_8.9p1 Ubuntu-3ubuntu0.13" : null;
  };

  localArchives = async (): Promise<LocalArchive[]> => [
    {
      path: "/home/jabbari/basir_board_artifacts/vns_06314e5_full_20261017/basir_full_06314e5_20261017.tar.zst",
      name: "basir_full_06314e5_20261017.tar.zst",
      size: 5640051271,
      mtime_unix: 1760705280,
      expected_md5: "be0d317260272c6229ee5e2944188833",
      commit: "06314e5",
    },
  ];

  archivePlan = async (to: string, archive: string): Promise<ArchivePlan> => {
    await sleep(500);
    const a = (await this.localArchives()).find((x) => x.path === archive) ?? (await this.localArchives())[0];
    const remote = `/home/vns/basir_incoming/${a.name}`;
    return {
      to,
      archive: a,
      user: "vns",
      home: "/home/vns",
      remote_path: remote,
      free: 412e9,
      need: a.size * 4,
      same_l4t_hint: "36.4.3",
      commands: [
        `md5sum ${remote}  (= this computer's md5)`,
        `python3 basir_restore.py list ${remote}`,
        `python3 basir_restore.py aside ${remote} / <time>`,
        `sudo tar -I zstd -xpf ${remote} -C / --exclude=etc/systemd/system/basir-agent.service --exclude=opt/basir-agent --exclude='etc/systemd/system/*.wants/*'`,
        `python3 basir_restore.py verify ${remote} /`,
        "ln -sfn <build> ~/Desktop/moj/Basir_HIL",
        "sudo systemctl daemon-reload && sudo systemctl enable basir-bridge.service basir-hil.service && sudo sh -c '{ { timeout 5 systemctl stop basir-bridge.service || systemctl kill --signal=SIGKILL basir-bridge.service; } 2>/dev/null; systemctl start basir-bridge.service 2>/dev/null; }; systemctl restart basir-hil.service'",
      ],
    };
  };

  /** A restore through its phases, as `map-copy` progress. */
  runArchiveCopy = (plan: ArchivePlan, emit: (p: MapCopyProgress) => void): string => {
    const id = `demo-restore-${Date.now()}`;
    const base: MapCopyProgress = {
      id, state: "running", phase: "md5", files_total: 0, files_done: 0, bytes: 0, bytes_total: plan.archive.size, rate_bps: 0, eta_s: null, error: null, meta: null,
      source: plan.archive.path, target: `10.0.0.3:${plan.remote_path}`, sent: 0, verified: 0, kept: 0, rejected_source: 0, rejected_target: 0, mismatched: 0, lost: 0, vanished: 0, problems: [], verify: null,
    };
    void (async () => {
      const phases: [string, number, number, number][] = [
        ["md5", plan.archive.size, 12, 1.1e9],
        ["upload", plan.archive.size, 30, 112e6],
        ["board_md5", plan.archive.size, 8, 0],
        ["list", 0, 4, 0],
        ["extract", 15.4e9, 14, 0],
        ["verify", 0, 6, 0],
        ["configs", 0, 3, 0],
        ["enable", 0, 3, 0],
      ];
      for (const [phase, total, n, rate] of phases) {
        for (let i = 0; i <= n; i++) {
          const f = i / n;
          emit({ ...base, phase, bytes: Math.round(total * f), bytes_total: total, rate_bps: rate, eta_s: rate ? (total * (1 - f)) / rate : null, files_total: phase === "verify" ? 41872 : 0, files_done: phase === "verify" ? Math.round(41872 * f) : 0 });
          await sleep(220);
        }
      }
      this.done.add("basir");
      this.done.add("services_installed");
      emit({ ...base, state: "done", phase: "enable", bytes: 1, bytes_total: 1, meta: "Basir_HIL -> Basir_HIL_06314e5 · md5 be0d317260272c6229ee5e2944188833 · configs: serial_hil_imx_flight.cfg + serial_hil_dataset.cfg (made), 54 set aside", verified: 1, sent: 1 });
    })();
    return id;
  };

  runDemCopy = (local: string, emit: (p: MapCopyProgress) => void): { id: string; path: string } => {
    const id = `demo-dem-${Date.now()}`;
    const name = local.split("/").pop() ?? "dem.tif";
    const total = 1.83e9;
    const base: MapCopyProgress = {
      id, state: "running", phase: "copy", files_total: 1, files_done: 0, bytes: 0, bytes_total: total, rate_bps: 108e6, eta_s: null, error: null, meta: null,
      source: local, target: "board", sent: 0, verified: 0, kept: 0, rejected_source: 0, rejected_target: 0, mismatched: 0, lost: 0, vanished: 0, problems: [], verify: null,
    };
    void (async () => {
      for (let i = 0; i <= 20; i++) {
        const f = i / 20;
        emit({ ...base, bytes: Math.round(total * f), eta_s: (total * (1 - f)) / 108e6 });
        await sleep(180);
      }
      this.done.add("dem");
      emit({ ...base, state: "done", phase: "verify", files_done: 1, bytes: total, sent: 1, verified: 1, eta_s: 0 });
    })();
    return { id, path: `/home/vns/Desktop/moj/data/map/DEM/${name}` };
  };

  /** A plan for an action the demo snapshots do not hold, shaped as the core makes it. */
  plan(action: Action, hostname: string | null, serial: string | null): Plan | null {
    const mk = (steps: Plan["steps"], notes: Plan["notes"] = []): Plan => ({ id: `demo-${Date.now()}`, action, serial, hostname, needs_sudo: true, steps, notes });
    switch (action.kind) {
      case "install_camera_driver": {
        const dtbo = DEMO_CARRIERS.find((c) => c.carrier === action.carrier)?.camera_dtbo ?? "tegra234-camera-imx296-devkit.dtbo";
        return mk(
          [
            { kind: "install_file", path: "/lib/modules/5.15.148-tegra/extra/nv_imx296.ko", md5: "bae89d4d9bfcdc9e09330a7f3dab5bbc", size: 80960, mode: "0644", what: "camdrv_module" },
            { kind: "sudo", what: "depmod", command: "depmod -a 5.15.148-tegra" },
            { kind: "install_file", path: "/etc/modules-load.d/imx296.conf", md5: "8d8c7a3f6c2c2b9d4b1d9e4f3b0a7a51", size: 10, mode: "0644", what: "camdrv_autoload" },
            { kind: "install_file", path: `/boot/${dtbo}`, md5: action.carrier === "seeed_a603" ? "59e88a9a65ea02dedcb595002ae9a036" : "4de20999f2fdb7a44054530555167733", size: 4627, mode: "0644", what: "camdrv_overlay" },
            {
              kind: "sudo_edit_file",
              path: "/boot/extlinux/extlinux.conf",
              md5: "demo",
              diff: [
                { op: " ", old: 1, new: 1, text: "TIMEOUT 30" },
                { op: "-", old: 2, new: null, text: "DEFAULT primary" },
                { op: "+", old: null, new: 2, text: "DEFAULT basir-camera" },
                { op: "~", old: null, new: null, text: "" },
                { op: " ", old: 11, new: 11, text: "      APPEND ${cbootargs} root=PARTUUID=3d9d4d2e-1 rw rootwait rootfstype=ext4 console=ttyTCU0,115200" },
                { op: "+", old: null, new: 12, text: "" },
                { op: "+", old: null, new: 13, text: "LABEL basir-camera" },
                { op: "+", old: null, new: 14, text: "      MENU LABEL BASIR: primary + IMX296 camera" },
                { op: "+", old: null, new: 15, text: "      LINUX /boot/Image" },
                { op: "+", old: null, new: 16, text: "      FDT /boot/dtb/kernel_tegra234-p3768-0000+p3767-0005-nv-super.dtb" },
                { op: "+", old: null, new: 17, text: "      INITRD /boot/initrd" },
                { op: "+", old: null, new: 18, text: "      APPEND ${cbootargs} root=PARTUUID=3d9d4d2e-1 rw rootwait rootfstype=ext4 console=ttyTCU0,115200" },
                { op: "+", old: null, new: 19, text: `      OVERLAYS /boot/${dtbo}` },
              ],
            },
            { kind: "sudo", what: "reboot", command: "systemd-run --on-active=3 /bin/systemctl reboot" },
          ],
          [
            { code: "camdrv.carrier", params: { carrier: action.carrier, overlay: dtbo, port: DEMO_CARRIERS.find((c) => c.carrier === action.carrier)?.camera_port ?? "" } },
            { code: "camdrv.fallback", params: { entry: "basir-camera", fallback: "primary" } },
            { code: "camdrv.reboot", params: {} },
          ],
        );
      }
      case "enable_services":
        return mk([{ kind: "sudo", what: "enable", command: "systemctl daemon-reload && systemctl enable basir-bridge.service basir-hil.service" }]);
      case "prepare_uart":
        return mk([{ kind: "sudo", what: "uart", command: "systemctl disable --now serial-getty@ttyTHS1.service nvgetty.service 2>/dev/null; usermod -aG dialout vns" }], [{ code: "uart.relogin", params: { user: "vns" } }, { code: "uart.port", params: { port: "/dev/ttyTHS1" } }]);
      case "set_power_mode":
        return mk([{ kind: "sudo", what: "power", command: "echo NO | nvpmodel -m 2" }]);
      case "set_clock":
        return mk([{ kind: "sudo", what: "clock", command: "date -u -s @{STATION_UNIX}" }], [{ code: "clock.station_time", params: { station_unix: Math.round(Date.now() / 1000) } }]);
      default:
        return null;
    }
  }

  /** A plan ran: the matching check turns green. */
  ran(action: Action) {
    const k: Record<string, string> = { install_camera_driver: "camera_driver", enable_services: "services", prepare_uart: "uart_setup", set_power_mode: "power", set_clock: "clock", disable_legacy_agent: "legacy_agent" };
    if (k[action.kind]) this.done.add(k[action.kind]);
    if (action.kind === "set_config_values" && action.changes.some((c) => c.key === "map.dem_path")) this.done.add("dem_config");
  }

  // ── the wizard's memory, in this browser
  list = async (): Promise<WizardState[]> => {
    try {
      const v = JSON.parse(load("basir-demo-wizards") ?? "[]") as WizardState[];
      return v.sort((a, b) => b.updated_unix - a.updated_unix);
    } catch {
      return [];
    }
  };
  save = async (w: WizardState): Promise<WizardState> => {
    const all = await this.list();
    const now = Date.now() / 1000;
    const id = w.id || `wiz-${Math.random().toString(36).slice(2, 10)}`;
    const old = all.find((x) => x.id === id);
    const data = Object.fromEntries(Object.entries(w.data ?? {}).filter(([k]) => !/pass|secret|token|sudo/i.test(k)));
    const saved = { ...w, id, data, created_unix: old?.created_unix || w.created_unix || now, updated_unix: now };
    store("basir-demo-wizards", JSON.stringify([...all.filter((x) => x.id !== id), saved]));
    return saved;
  };
  remove = async (id: string) => {
    store("basir-demo-wizards", JSON.stringify((await this.list()).filter((x) => x.id !== id)));
  };
}
