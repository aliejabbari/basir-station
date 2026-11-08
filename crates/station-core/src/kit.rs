//! The flash kit for a new board: which carrier it is, and a `Linux_for_Tegra` that is ready to
//! flash it — found on this computer, or prepared here from NVIDIA's and the carrier vendor's
//! archives exactly as the vendor's procedure says.
//!
//! For the Seeed reComputer A603 that procedure is (wiki.seeedstudio.com/reComputer_A603_Flash_System):
//! extract the L4T R36.4.3 BSP, extract the sample root filesystem into it as root, extract Seeed's
//! `603_jp62.tar.gz` and copy its `Linux_for_Tegra` over the BSP, run
//! `tools/l4t_flash_prerequisites.sh` and `apply_binaries.sh`, then flash with
//! `jetson-orin-nano-devkit-super` to NVMe. `prepare_plan` turns that into one bash script that
//! checks the archives' md5 first and prints `== step N/M: label` lines, which the Station follows
//! (`flash::parse_progress`). Nothing here runs the script: the Station runs it as root through
//! `rootjob` after the operator confirmed it.
//!
//! `check` reads a `Linux_for_Tegra` and answers "is it ready for this carrier": L4T R36.4.3, the
//! rootfs extracted as root, NVIDIA's binaries applied, and the carrier's overlay applied (its
//! files compared by md5 with Seeed's archive).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::flash::{self, sh_quote, L4tDir};

/// The L4T release the fleet runs, and the one BASIR's libraries and engines were built on.
pub const L4T_RELEASE: &str = "36.4.3";

/// The board config the A603 and the Orin Nano devkit are flashed with (Seeed uses NVIDIA's name).
pub const BOARD_CONF: &str = "jetson-orin-nano-devkit-super";

// ------------------------------------------------------------------------------------------------
// Carriers
// ------------------------------------------------------------------------------------------------

/// The carrier boards the wizard knows. The module on them is always an Orin Nano or Orin NX.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Carrier {
    /// Seeed reComputer A603 (the fleet's carrier).
    SeeedA603,
    /// NVIDIA Jetson Orin Nano Developer Kit (p3768).
    OrinNanoDevkit,
    /// Seeed reComputer J401 (devkit-compatible carrier).
    RecomputerJ401,
}

/// A file of a carrier overlay with its md5, relative to `Linux_for_Tegra`.
#[derive(Debug, Clone, Copy)]
pub struct OverlayFile {
    pub rel: &'static str,
    pub md5: &'static str,
}

/// What the wizard needs to know about a carrier.
#[derive(Debug, Clone, Serialize)]
pub struct CarrierInfo {
    pub carrier: Carrier,
    /// Board config to flash with (without `.conf`).
    pub board_conf: &'static str,
    /// The vendor's overlay archive (file name), copied over the BSP after the rootfs.
    pub overlay_archive: Option<&'static str>,
    pub overlay_md5: Option<&'static str>,
    /// The folder the overlay archive extracts to (holds a `Linux_for_Tegra`).
    pub overlay_dir: Option<&'static str>,
    /// The IMX296 device-tree overlay for this carrier's CSI connector (`assets/imx296`).
    pub camera_dtbo: &'static str,
    /// Where the camera plugs in, for the instructions.
    pub camera_port: &'static str,
    /// The USB port that connects to this computer for flashing.
    pub usb_port: &'static str,
    /// The pins jumpered for recovery mode.
    pub recovery_pins: &'static str,
    /// Where the power goes in (recovery mode starts when power is applied with the jumper on).
    pub power_input: &'static str,
    /// The wired NIC name the static IP is bound to.
    pub iface: &'static str,
    /// The fleet runs this carrier (tested end to end); the others are supported but untested here.
    pub tested: bool,
    #[serde(skip)]
    pub overlay_files: &'static [OverlayFile],
}

/// Seeed's `603_jp62` overlay for R36.4.3: the files that make the A603 boot and talk (md5 of the
/// archive with md5 748eaf0eb15860340778b95c46151519).
pub const A603_OVERLAY_FILES: &[OverlayFile] = &[
    OverlayFile { rel: "p3768-0000-p3767-0000-a0.conf", md5: "6a5149ec28c0fcfe50bcf43dbc05ffe8" },
    OverlayFile { rel: "kernel/Image", md5: "d304d03493e1314d6c8132a0fbdf9b65" },
    OverlayFile { rel: "bootloader/tegra234-mb1-bct-gpio-p3767-dp-a03.dtsi", md5: "f7b4e99f567295c05ac2473c34ebdb50" },
    OverlayFile { rel: "bootloader/generic/BCT/tegra234-mb1-bct-pinmux-p3767-dp-a03.dtsi", md5: "d161f5904031b443266178e083cdeb44" },
    OverlayFile { rel: "kernel/dtb/tegra234-p3768-0000+p3767-0005-nv-super.dtb", md5: "c8da27d58ddd4e37607ff7276c1b0a2c" },
    OverlayFile { rel: "kernel/dtb/tegra234-p3768-0000+p3767-0003-nv-super.dtb", md5: "f04c112dd6daa7c68ace0bda0c74012f" },
    OverlayFile { rel: "kernel/dtb/tegra234-p3768-0000+p3767-0004-nv-super.dtb", md5: "3b3e00e35279ab4e4c4136f373ffdcf2" },
    OverlayFile { rel: "kernel/dtb/tegra234-p3768-0000+p3767-0000-nv-super.dtb", md5: "2694a2ab33d64b49d17e9fa25cc0d0f2" },
    OverlayFile { rel: "kernel/dtb/tegra234-p3768-0000+p3767-0001-nv-super.dtb", md5: "b441d3eb2dda7a89399fbc4071a909f0" },
];

impl Carrier {
    pub const ALL: [Carrier; 3] = [Carrier::SeeedA603, Carrier::OrinNanoDevkit, Carrier::RecomputerJ401];

    pub fn info(self) -> CarrierInfo {
        match self {
            Carrier::SeeedA603 => CarrierInfo {
                carrier: self,
                board_conf: BOARD_CONF,
                overlay_archive: Some("603_jp62.tar.gz"),
                overlay_md5: Some("748eaf0eb15860340778b95c46151519"),
                overlay_dir: Some("603_jp62"),
                camera_dtbo: "tegra234-camera-imx296-a603-portA-pol0.dtbo",
                camera_port: "W9 (15-pin CSI)",
                usb_port: "Micro-USB",
                recovery_pins: "PIN 3 + PIN 4 of the 14-pin header",
                power_input: "DC jack (9-20 V)",
                iface: flash::DEFAULT_IFACE,
                tested: true,
                overlay_files: A603_OVERLAY_FILES,
            },
            Carrier::OrinNanoDevkit => CarrierInfo {
                carrier: self,
                board_conf: BOARD_CONF,
                overlay_archive: None,
                overlay_md5: None,
                overlay_dir: None,
                camera_dtbo: "tegra234-camera-imx296-devkit.dtbo",
                camera_port: "J20 / CAM0 (22-pin CSI)",
                usb_port: "USB Type-C",
                recovery_pins: "FC REC + GND (button header, pins 9-10)",
                power_input: "DC barrel jack (19 V)",
                iface: flash::DEFAULT_IFACE,
                tested: true,
                overlay_files: &[],
            },
            Carrier::RecomputerJ401 => CarrierInfo {
                carrier: self,
                board_conf: BOARD_CONF,
                overlay_archive: None,
                overlay_md5: None,
                overlay_dir: None,
                camera_dtbo: "tegra234-camera-imx296-devkit.dtbo",
                camera_port: "CSI0 (22-pin)",
                usb_port: "USB Type-C",
                recovery_pins: "FC REC + GND",
                power_input: "DC jack (12-19 V)",
                iface: flash::DEFAULT_IFACE,
                tested: false,
                overlay_files: &[],
            },
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Carrier::SeeedA603 => "seeed_a603",
            Carrier::OrinNanoDevkit => "orin_nano_devkit",
            Carrier::RecomputerJ401 => "recomputer_j401",
        }
    }

    pub fn parse(s: &str) -> Option<Carrier> {
        Carrier::ALL.into_iter().find(|c| c.id() == s)
    }
}

// ------------------------------------------------------------------------------------------------
// Archives
// ------------------------------------------------------------------------------------------------

/// The NVIDIA archives for R36.4.3, by file name, with their published md5.
pub const BSP_ARCHIVE: (&str, &str) = ("Jetson_Linux_R36.4.3_aarch64.tbz2", "a6aa0a131d2fa720273a5ddb02e425ba");
pub const ROOTFS_ARCHIVE: (&str, &str) = ("Tegra_Linux_Sample-Root-Filesystem_R36.4.3_aarch64.tbz2", "70889e8b24ee55e1982eb95ccaf07776");

/// One archive the kit is made from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Archive {
    /// `bsp`, `rootfs` or `overlay`.
    pub role: String,
    pub name: String,
    pub path: Option<PathBuf>,
    pub size: Option<u64>,
    pub expected_md5: String,
    /// Computed only when asked (`check_md5`), then cached by path, size and time.
    pub md5: Option<String>,
    /// `Some(true)` when the computed md5 is the expected one.
    pub md5_ok: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveSet {
    pub dir: PathBuf,
    pub carrier: Carrier,
    pub archives: Vec<Archive>,
    /// Every archive is present (and, when checked, has the right md5).
    pub complete: bool,
    pub free_bytes: Option<u64>,
}

fn md5_cache() -> &'static Mutex<HashMap<(PathBuf, u64, u64), String>> {
    static C: std::sync::OnceLock<Mutex<HashMap<(PathBuf, u64, u64), String>>> = std::sync::OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The md5 of a file, read in 1 MiB blocks; cached by path, size and modification time.
pub fn file_md5(p: &Path) -> std::io::Result<String> {
    use std::io::Read;
    let md = std::fs::metadata(p)?;
    let mtime = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
    let key = (p.to_path_buf(), md.len(), mtime);
    if let Some(v) = md5_cache().lock().ok().and_then(|c| c.get(&key).cloned()) {
        return Ok(v);
    }
    let mut f = std::fs::File::open(p)?;
    let mut ctx = md5::Context::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        ctx.consume(&buf[..n]);
    }
    let v = format!("{:x}", ctx.compute());
    if let Ok(mut c) = md5_cache().lock() {
        c.insert(key, v.clone());
    }
    Ok(v)
}

/// The archives a carrier's kit is made from, looked for in `dir`. With `check_md5` every present
/// archive is read once (about 2.5 GB for the A603: a few seconds).
pub fn find_archives(dir: &Path, carrier: Carrier, check_md5: bool) -> ArchiveSet {
    let info = carrier.info();
    let mut want: Vec<(&str, &str, &str)> = vec![("bsp", BSP_ARCHIVE.0, BSP_ARCHIVE.1), ("rootfs", ROOTFS_ARCHIVE.0, ROOTFS_ARCHIVE.1)];
    if let (Some(n), Some(m)) = (info.overlay_archive, info.overlay_md5) {
        want.push(("overlay", n, m));
    }
    let archives: Vec<Archive> = want
        .into_iter()
        .map(|(role, name, md5)| {
            let p = dir.join(name);
            let size = std::fs::metadata(&p).ok().filter(|m| m.is_file()).map(|m| m.len());
            let got = if check_md5 && size.is_some() { file_md5(&p).ok() } else { None };
            Archive {
                role: role.into(),
                name: name.into(),
                path: size.map(|_| p),
                size,
                expected_md5: md5.into(),
                md5_ok: got.as_ref().map(|g| g == md5),
                md5: got,
            }
        })
        .collect();
    let complete = archives.iter().all(|a| a.size.is_some() && a.md5_ok != Some(false));
    ArchiveSet { dir: dir.to_path_buf(), carrier, archives, complete, free_bytes: free_space(dir) }
}

/// Free bytes on the file system holding `p` (Unix `df`; `None` elsewhere or if it fails).
pub fn free_space(p: &Path) -> Option<u64> {
    if !cfg!(unix) {
        return None;
    }
    let out = std::process::Command::new("df").arg("-Pk").arg(p).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let kb: u64 = text.lines().nth(1)?.split_whitespace().nth(3)?.parse().ok()?;
    Some(kb * 1024)
}

// ------------------------------------------------------------------------------------------------
// Is a Linux_for_Tegra ready for this carrier?
// ------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverlayCheck {
    pub name: String,
    pub matched: Vec<String>,
    pub mismatched: Vec<String>,
    pub missing: Vec<String>,
    /// Every file of the overlay is in the kit, byte for byte.
    pub applied: bool,
}

/// Compare a kit's files with a carrier overlay's md5 list.
pub fn check_overlay(l4t: &Path, name: &str, files: &[OverlayFile]) -> OverlayCheck {
    let mut o = OverlayCheck { name: name.into(), matched: vec![], mismatched: vec![], missing: vec![], applied: false };
    for f in files {
        let p = l4t.join(f.rel);
        match file_md5(&p) {
            Ok(m) if m == f.md5 => o.matched.push(f.rel.into()),
            Ok(_) => o.mismatched.push(f.rel.into()),
            Err(_) => o.missing.push(f.rel.into()),
        }
    }
    o.applied = !files.is_empty() && o.mismatched.is_empty() && o.missing.is_empty();
    o
}

/// What a kit is short of, as codes the UI translates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KitProblem {
    pub code: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KitCheck {
    pub path: PathBuf,
    pub carrier: Carrier,
    pub kit: L4tDir,
    pub release_ok: bool,
    pub overlay: Option<OverlayCheck>,
    pub board_conf: String,
    pub board_conf_present: bool,
    /// Nothing blocks a flash with this kit.
    pub ready: bool,
    pub problems: Vec<KitProblem>,
}

fn problem(code: &str, detail: impl Into<String>) -> KitProblem {
    KitProblem { code: code.into(), detail: detail.into() }
}

/// Check a `Linux_for_Tegra` (or a folder holding one) for `carrier`. `None` if it is not an L4T BSP.
pub fn check(path: &Path, carrier: Carrier) -> Option<KitCheck> {
    let path = if path.join("flash.sh").is_file() { path.to_path_buf() } else { path.join("Linux_for_Tegra") };
    let kit = flash::inspect_l4t(&path)?;
    Some(evaluate(kit, carrier))
}

/// The checks on an inspected kit (separate so tests can set what a fake tree cannot, like root ownership).
pub fn evaluate(kit: L4tDir, carrier: Carrier) -> KitCheck {
    let info = carrier.info();
    let path = kit.path.clone();
    let mut problems = Vec::new();
    let release_ok = kit.release.as_deref() == Some(L4T_RELEASE);
    // an unknown release before apply_binaries.sh is that step's problem, said once below
    if !release_ok && (kit.release.is_some() || kit.binaries_applied) {
        problems.push(problem("release", kit.release.clone().unwrap_or_else(|| "?".into())));
    }
    if !kit.missing_files.is_empty() {
        problems.push(problem("missing_files", kit.missing_files.join(", ")));
    }
    if !kit.rootfs_populated {
        problems.push(problem("rootfs_empty", ""));
    } else {
        if kit.rootfs_ownership_ok == Some(false) {
            problems.push(problem("rootfs_owner", ""));
        }
        if !kit.binaries_applied {
            problems.push(problem("binaries", ""));
        }
    }
    let board_conf_present = path.join(format!("{}.conf", info.board_conf)).is_file();
    if !board_conf_present {
        problems.push(problem("board_conf", info.board_conf));
    }
    let overlay = info.overlay_dir.map(|name| check_overlay(&path, name, info.overlay_files));
    if let Some(o) = &overlay {
        if !o.applied {
            let mut v = o.mismatched.clone();
            v.extend(o.missing.iter().cloned());
            problems.push(problem("overlay", v.join(", ")));
        }
    }
    if !kit.world_writable_scripts.is_empty() {
        problems.push(problem("world_writable", kit.world_writable_scripts.join(", ")));
    }
    let ready = problems.iter().all(|p| p.code == "world_writable");
    KitCheck { path, carrier, kit, release_ok, overlay, board_conf: info.board_conf.into(), board_conf_present, ready, problems }
}

// ------------------------------------------------------------------------------------------------
// Preparing a kit from the archives
// ------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrepareRequest {
    /// The folder with the archives.
    pub archives_dir: PathBuf,
    /// The folder the new `Linux_for_Tegra` is made in (it must not hold one yet).
    pub dest_dir: PathBuf,
    pub carrier: Carrier,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreparePlan {
    pub request: PrepareRequest,
    /// `<dest>/Linux_for_Tegra`, the kit the script makes.
    pub l4t_dir: PathBuf,
    /// A kit is already there, part-made: the script carries on from where it stopped.
    pub resume: bool,
    /// Per step: already done in the kit that is there (the script skips it and says so).
    pub already: Vec<bool>,
    pub archives: Vec<Archive>,
    pub steps: Vec<String>,
    /// The commands in the vendor's words, for the plan the operator reads.
    pub commands: Vec<String>,
    pub script_name: String,
    pub script: String,
    /// Bytes the kit needs (archives unpacked plus the flash images).
    pub need_bytes: u64,
    pub free_bytes: Option<u64>,
}

const PREP_STEPS: &[&str] = &[
    "Check the archives (md5) and this computer",
    "Extract the NVIDIA BSP (Jetson Linux R36.4.3)",
    "Extract the sample root filesystem as root",
    "Apply the carrier overlay",
    "Install the flashing tools on this computer",
    "Apply the NVIDIA binaries to the rootfs",
    "Verify the kit",
];

/// About 25 GB: the BSP and rootfs unpacked (~8 GB) and the flash images made from them.
pub const PREP_NEED_BYTES: u64 = 25 << 30;

/// Check a preparation request and make its script. All problems at once, one per line.
pub fn prepare_plan(req: &PrepareRequest, archives: &ArchiveSet) -> Result<PreparePlan, String> {
    let mut errs = Vec::new();
    let info = req.carrier.info();
    if archives.carrier != req.carrier || archives.dir != req.archives_dir {
        errs.push("the archives were looked up for another carrier or folder".to_string());
    }
    let dest = req.dest_dir.to_string_lossy().to_string();
    let src = req.archives_dir.to_string_lossy().to_string();
    for (what, p) in [("destination", &dest), ("archive folder", &src)] {
        if p.contains(['\n', '\r']) {
            errs.push(format!("the {what} path contains a line break"));
        }
        if !Path::new(p).is_absolute() {
            errs.push(format!("the {what} {p} is not an absolute path"));
        }
    }
    if !req.dest_dir.is_dir() {
        errs.push(format!("{} does not exist", req.dest_dir.display()));
    }
    let l4t_dir = req.dest_dir.join("Linux_for_Tegra");
    let mut already = vec![false; PREP_STEPS.len()];
    let resume = l4t_dir.exists();
    if resume {
        // a kit that is there is carried on, never extracted again: the 1.8 GB rootfs stays
        match flash::inspect_l4t(&l4t_dir) {
            None => errs.push(format!("{} exists but is not an L4T BSP: choose another folder (the Station never deletes a kit)", l4t_dir.display())),
            Some(k) => {
                let bsp = std::fs::read_to_string(l4t_dir.join("nv_tegra/bsp_version")).ok().and_then(|t| flash::parse_bsp_version(&t));
                if bsp.as_deref().is_some_and(|b| b != L4T_RELEASE) {
                    errs.push(format!("{} holds L4T R{}, not R{L4T_RELEASE}: choose another folder", l4t_dir.display(), bsp.unwrap_or_default()));
                }
                if k.rootfs_populated && k.rootfs_ownership_ok == Some(false) {
                    errs.push(format!(
                        "the rootfs in {} was extracted without root (usr/bin/sudo is not root-owned and setuid); it cannot be fixed in place: prepare a new kit in another folder",
                        l4t_dir.display()
                    ));
                }
                already[0] = false;
                already[1] = true;
                already[2] = k.rootfs_populated && k.rootfs_ownership_ok != Some(false);
                already[3] = info.overlay_dir.is_none() || check_overlay(&l4t_dir, info.overlay_dir.unwrap_or(""), info.overlay_files).applied;
                already[5] = k.binaries_applied && l4t_dir.join("rootfs/etc/nv_tegra_release").is_file();
            }
        }
    }
    // only the archives a step still to run needs: a resumed kit never extracts again
    let needed = |role: &str| match role {
        "bsp" => !already[1],
        "rootfs" => !already[2],
        "overlay" => !already[3],
        _ => true,
    };
    for a in archives.archives.iter().filter(|a| needed(&a.role)) {
        if a.size.is_none() {
            errs.push(format!("{} is not in {}", a.name, req.archives_dir.display()));
        } else if a.md5_ok == Some(false) {
            errs.push(format!("{} has md5 {}, expected {}: download it again", a.name, a.md5.clone().unwrap_or_default(), a.expected_md5));
        }
    }
    if !errs.is_empty() {
        return Err(errs.join("\n"));
    }
    let free_bytes = free_space(&req.dest_dir);
    // a part-made kit has most of its bytes already; the flash images still need room
    let need = if resume { PREP_NEED_BYTES / 2 } else { PREP_NEED_BYTES };
    if let Some(free) = free_bytes {
        if free < need {
            return Err(format!("only {} GiB free in {}; the kit needs about {} GiB", free >> 30, req.dest_dir.display(), need >> 30));
        }
    }
    let mut commands = vec![
        format!("tar xf {}", BSP_ARCHIVE.0),
        format!("sudo tar xpf {} -C Linux_for_Tegra/rootfs/", ROOTFS_ARCHIVE.0),
    ];
    if let (Some(a), Some(d)) = (info.overlay_archive, info.overlay_dir) {
        commands.push(format!("tar zxpf {a}"));
        commands.push(format!("sudo cp -r {d}/Linux_for_Tegra/* Linux_for_Tegra/"));
    }
    commands.push("cd Linux_for_Tegra && sudo ./tools/l4t_flash_prerequisites.sh".into());
    commands.push("sudo ./apply_binaries.sh".into());
    let script = render_prepare(req, &archives.archives);
    Ok(PreparePlan {
        request: req.clone(),
        l4t_dir,
        resume,
        already,
        archives: archives.archives.clone(),
        steps: PREP_STEPS.iter().map(|s| s.to_string()).collect(),
        commands,
        script_name: format!("basir-kit-{}.sh", req.carrier.id()),
        script,
        need_bytes: need,
        free_bytes,
    })
}

/// The packages NVIDIA's `tools/l4t_flash_prerequisites.sh` installs (R36.4.3, Ubuntu 20.04+).
pub const PREREQ_PACKAGES: &[&str] = &[
    "abootimg", "binfmt-support", "binutils", "cpio", "cpp", "device-tree-compiler", "dosfstools", "iproute2", "iputils-ping",
    "lbzip2", "libxml2-utils", "netcat-openbsd", "nfs-kernel-server", "openssl", "python3-yaml", "qemu-user-static", "rsync",
    "sshpass", "udev", "uuid-runtime", "whois", "xmlstarlet", "zstd", "lz4",
];

fn render_prepare(req: &PrepareRequest, archives: &[Archive]) -> String {
    let info = req.carrier.info();
    let total = PREP_STEPS.len();
    let mut s = String::new();
    let mut put = |line: &str| {
        s.push_str(line);
        s.push('\n');
    };
    let step = |n: usize| format!("step {n} {}", sh_quote(PREP_STEPS[n - 1]));
    // the archives were found by name; the script checks their md5 itself, as root, before using them
    let _ = archives;

    put("#!/usr/bin/env bash");
    put("# BASIR Station: prepare a Jetson flash kit (L4T R36.4.3) from the archives, as the carrier");
    put("# vendor's procedure says. Generated file: run as root. Every step checks whether it is already");
    put("# done and skips it, so a part-made kit is carried on, never extracted again or deleted.");
    put("set -euo pipefail");
    put("umask 022");
    put("");
    put(&format!("SRC={}", sh_quote(&req.archives_dir.to_string_lossy())));
    put(&format!("DEST={}", sh_quote(&req.dest_dir.to_string_lossy())));
    put("L4T=\"$DEST/Linux_for_Tegra\"");
    put(&format!("CARRIER={}", sh_quote(req.carrier.id())));
    put(&format!("BOARD_CONF={}", sh_quote(info.board_conf)));
    put(&format!("RELEASE={}", sh_quote(L4T_RELEASE)));
    put(&format!("BSP={}", sh_quote(BSP_ARCHIVE.0)));
    put(&format!("BSP_MD5={}", sh_quote(BSP_ARCHIVE.1)));
    put(&format!("ROOTFS={}", sh_quote(ROOTFS_ARCHIVE.0)));
    put(&format!("ROOTFS_MD5={}", sh_quote(ROOTFS_ARCHIVE.1)));
    match (info.overlay_archive, info.overlay_md5, info.overlay_dir) {
        (Some(a), Some(m), Some(d)) => {
            put(&format!("OVERLAY={}", sh_quote(a)));
            put(&format!("OVERLAY_MD5={}", sh_quote(m)));
            put(&format!("OVERLAY_DIR={}", sh_quote(d)));
        }
        _ => put("OVERLAY=''; OVERLAY_MD5=''; OVERLAY_DIR=''"),
    }
    put(&format!("PREREQ={}", sh_quote(&PREREQ_PACKAGES.join(" "))));
    put(&format!("TOTAL={total}"));
    put(&format!("NEED_KB={}", PREP_NEED_BYTES / 1024));
    put("SELF=\"$(readlink -f \"${BASH_SOURCE[0]}\")\"");
    put("HERE=\"$(dirname \"$SELF\")\"");
    put("LOG=\"$HERE/basir-kit-$CARRIER-$(date +%Y%m%d-%H%M%S).log\"");
    put("STEP=0; STEP_LABEL='start'; WORK=''");
    put("exec > >(tee -a \"$LOG\") 2>&1");
    put("");
    put("step() { STEP=\"$1\"; STEP_LABEL=\"$2\"; echo; echo \"== step $1/$TOTAL: $2\"; }");
    put("ok()   { echo \"  ok: $*\"; }");
    put("skip() { echo \"  already done: $*\"; }");
    put("note() { echo \"  note: $*\"; }");
    put("die()  { echo \"  ERROR: $*\" >&2; exit 1; }");
    put("finish() {");
    put("  local rc=$?");
    put("  # the overlay's scratch folder is ours; nothing else is ever removed");
    put("  if [[ -n \"$WORK\" && -d \"$WORK\" ]]; then rm -rf -- \"$WORK\"; fi");
    put("  chown --reference=\"$SELF\" \"$LOG\" 2>/dev/null || true");
    put("  if [[ $rc -ne 0 ]]; then echo \"== failed at step $STEP/$TOTAL: $STEP_LABEL (exit $rc), log: $LOG\"; fi");
    put("}");
    put("trap finish EXIT");
    put("# the person who started the Station owns the kit's files; only the rootfs is root's");
    put("OWNER=''");
    put("if [[ -n \"${PKEXEC_UID:-}\" ]]; then OWNER=\"$(id -nu \"$PKEXEC_UID\" 2>/dev/null || true)\"; fi");
    put("if [[ -z \"$OWNER\" && -n \"${SUDO_USER:-}\" ]]; then OWNER=\"$SUDO_USER\"; fi");
    put("if [[ \"$OWNER\" == root ]]; then OWNER=''; fi");
    put("as_owner() { if [[ -n \"$OWNER\" ]]; then runuser -u \"$OWNER\" -- \"$@\"; else \"$@\"; fi; }");
    put("want_md5() { echo \"$1  $2\" | md5sum -c --quiet - >/dev/null 2>&1 || die \"md5 of $2 is not $1: download it again\"; }");
    put("# what is already done in the kit that is there");
    put("bsp_done()     { [[ -x \"$L4T/flash.sh\" && -d \"$L4T/rootfs\" ]] && grep -q '^BSP_MAJOR=4' \"$L4T/nv_tegra/bsp_version\" 2>/dev/null; }");
    put("rootfs_done()  { [[ -f \"$L4T/rootfs/etc/os-release\" && -d \"$L4T/rootfs/usr/bin\" ]]; }");
    put("rootfs_owned() { [[ \"$(stat -c %u \"$L4T/rootfs/usr/bin/sudo\" 2>/dev/null)\" == 0 && -u \"$L4T/rootfs/usr/bin/sudo\" ]]; }");
    put("binaries_done(){ [[ -d \"$L4T/rootfs/usr/lib/aarch64-linux-gnu/tegra\" && -f \"$L4T/rootfs/etc/nv_tegra_release\" ]]; }");
    if info.overlay_files.is_empty() {
        // no carrier overlay (the devkit): nothing of it to find in the kit
        put("overlay_done() { return 0; }");
    } else {
        put("overlay_done() {");
        put("  [[ -z \"$OVERLAY\" ]] && return 0");
        put("  (cd \"$L4T\" && md5sum -c --quiet - >/dev/null 2>&1 <<'BASIR_MD5'");
        for f in info.overlay_files {
            put(&format!("{}  {}", f.md5, f.rel));
        }
        put("BASIR_MD5");
        put("  )");
        put("}");
    }
    put("");

    // 1. preflight
    put(&step(1));
    put("[[ $EUID -eq 0 ]] || die \"must run as root\"");
    put("[[ \"$(uname -s)\" == Linux && \"$(uname -m)\" == x86_64 ]] || die \"the kit needs a Linux x86_64 computer\"");
    put("[[ -d \"$DEST\" ]] || die \"$DEST does not exist\"");
    put("if [[ -e \"$L4T\" ]]; then");
    put("  bsp_done || die \"$L4T exists but is not an L4T R$RELEASE BSP: choose another folder (the Station never deletes a kit)\"");
    put("  if rootfs_done && ! rootfs_owned; then die \"the rootfs in $L4T was extracted without root (no setuid sudo): prepare a new kit in another folder\"; fi");
    put("  note \"carrying on with the kit in $L4T\"");
    put("fi");
    put("cd \"$SRC\"");
    put("if ! bsp_done; then want_md5 \"$BSP_MD5\" \"$BSP\"; ok \"$BSP\"; fi");
    put("if ! rootfs_done; then want_md5 \"$ROOTFS_MD5\" \"$ROOTFS\"; ok \"$ROOTFS\"; fi");
    put("if [[ -n \"$OVERLAY\" ]] && ! { [[ -e \"$L4T\" ]] && overlay_done; }; then want_md5 \"$OVERLAY_MD5\" \"$OVERLAY\"; ok \"$OVERLAY\"; fi");
    put("free_kb=$(df -Pk \"$DEST\" | awk 'NR==2{print $4}')");
    put("need_kb=$NEED_KB; [[ -e \"$L4T\" ]] && need_kb=$(( NEED_KB / 2 ))");
    put("(( free_kb >= need_kb )) || die \"$(( free_kb / 1048576 )) GiB free in $DEST, the kit needs about $(( need_kb / 1048576 )) GiB\"");
    put("ok \"$(( free_kb / 1048576 )) GiB free in $DEST; files owned by ${OWNER:-root}\"");
    put("");

    // 2. BSP
    put(&step(2));
    put("if bsp_done; then");
    put("  skip \"BSP in $L4T\"");
    put("else");
    put("  as_owner tar -xf \"$SRC/$BSP\" -C \"$DEST\"");
    put("  bsp_done || die \"the BSP did not extract to $L4T\"");
    put("  ok \"BSP in $L4T\"");
    put("fi");
    put("");

    // 3. rootfs
    put(&step(3));
    put("if rootfs_done; then");
    put("  skip \"sample rootfs (usr/bin/sudo root-owned and setuid)\"");
    put("else");
    put("  # as root and with -p: owners and the setuid bit of sudo must survive, or the board has no sudo");
    put("  tar -xpf \"$SRC/$ROOTFS\" -C \"$L4T/rootfs/\"");
    put("  ok \"sample rootfs extracted\"");
    put("fi");
    put("rootfs_owned || die \"usr/bin/sudo in the rootfs is not root-owned and setuid\"");
    put("");

    // 4. overlay
    put(&step(4));
    put("if [[ -z \"$OVERLAY\" ]]; then");
    put("  note \"this carrier uses NVIDIA's BSP as it is\"");
    put("elif overlay_done; then");
    put("  skip \"$OVERLAY_DIR is in the kit (every file matches Seeed's md5)\"");
    put("else");
    put("  WORK=\"$(as_owner mktemp -d \"$DEST/.basir-overlay-XXXXXX\")\"");
    put("  as_owner tar -zxpf \"$SRC/$OVERLAY\" -C \"$WORK\"");
    put("  [[ -d \"$WORK/$OVERLAY_DIR/Linux_for_Tegra\" ]] || die \"$OVERLAY holds no $OVERLAY_DIR/Linux_for_Tegra\"");
    put("  cp -r \"$WORK/$OVERLAY_DIR/Linux_for_Tegra/\"* \"$L4T/\"");
    put("  rm -rf -- \"$WORK\"; WORK=''");
    put("  ok \"$OVERLAY_DIR copied over the BSP\"");
    put("fi");
    put("");

    // 5. prerequisites: the packages first, by dpkg; apt only for what is missing
    put(&step(5));
    put("missing=''");
    put("for p in $PREREQ; do");
    put("  dpkg-query -W -f='${Status}' \"$p\" 2>/dev/null | grep -q 'install ok installed' || missing=\"$missing $p\"");
    put("done");
    put("if [[ -z \"$missing\" ]]; then");
    put("  ok \"every package of l4t_flash_prerequisites.sh is installed\"");
    put("else");
    put("  echo \"  installing:$missing\"");
    put("  # an unrelated third-party repository that fails to update must not stop the kit");
    put("  apt-get update || note \"apt-get update reported errors for some repositories; installing anyway\"");
    put("  # shellcheck disable=SC2086");
    put("  DEBIAN_FRONTEND=noninteractive apt-get install -y $missing || die \"could not install:$missing (apt needs the internet)\"");
    put("  ok \"installed:$missing\"");
    put("fi");
    put("if [[ ! -e /proc/sys/fs/binfmt_misc/qemu-aarch64 ]]; then");
    put("  update-binfmts --enable qemu-aarch64 2>/dev/null || systemctl restart systemd-binfmt 2>/dev/null || true");
    put("fi");
    put("[[ -e /proc/sys/fs/binfmt_misc/qemu-aarch64 ]] || die \"aarch64 binfmt is not registered (qemu-user-static, binfmt-support)\"");
    put("ok \"aarch64 binfmt registered\"");
    put("");

    // 6. apply_binaries
    put(&step(6));
    put("if binaries_done; then");
    put("  skip \"NVIDIA binaries are in the rootfs ($(head -1 \"$L4T/rootfs/etc/nv_tegra_release\"))\"");
    put("else");
    put("  (cd \"$L4T\" && ./apply_binaries.sh)");
    put("  binaries_done || die \"apply_binaries.sh did not finish (no usr/lib/aarch64-linux-gnu/tegra or etc/nv_tegra_release in the rootfs)\"");
    put("  ok \"NVIDIA binaries applied\"");
    put("fi");
    put("");

    // 7. verify
    put(&step(7));
    put("rel=\"$(head -1 \"$L4T/rootfs/etc/nv_tegra_release\")\"");
    put("[[ \"$rel\" == *\"R36 (release), REVISION: 4.3\"* ]] || die \"the rootfs says '$rel', not R$RELEASE\"");
    put("ok \"$rel\"");
    put("[[ -e \"$L4T/$BOARD_CONF.conf\" ]] || die \"$BOARD_CONF.conf is missing\"");
    put("rootfs_owned || die \"usr/bin/sudo in the rootfs is not root-owned and setuid\"");
    if !info.overlay_files.is_empty() {
        put("overlay_done || die \"the carrier overlay is not applied byte for byte\"");
        put(&format!("ok \"{} overlay files match {}\"", info.overlay_files.len(), info.overlay_dir.unwrap_or("the overlay")));
    }
    put("ok \"kit ready: $L4T ($BOARD_CONF)\"");
    put("echo \"== done\"");
    s
}

// ------------------------------------------------------------------------------------------------
// Tests
// ------------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static N: AtomicU32 = AtomicU32::new(0);

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("station-kit-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            TempDir(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn put(p: &Path, content: &[u8]) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, content).unwrap();
    }

    fn md5s(b: &[u8]) -> String {
        format!("{:x}", md5::compute(b))
    }

    /// A small fake BSP + rootfs, as after apply_binaries.
    fn fake_kit(root: &Path) -> PathBuf {
        let l = root.join("Linux_for_Tegra");
        for f in ["flash.sh", "tools/kernel_flash/l4t_initrd_flash.sh", "tools/kernel_flash/flash_l4t_t234_nvme.xml", "bootloader/generic/cfg/flash_t234_qspi.xml", "tools/l4t_create_default_user.sh"] {
            put(&l.join(f), b"#!/bin/bash\n");
        }
        put(&l.join("jetson-orin-nano-devkit-super.conf"), b"source p3768-0000-p3767-0000-super.conf\n");
        put(&l.join("rootfs/etc/os-release"), b"NAME=Ubuntu\n");
        std::fs::create_dir_all(l.join("rootfs/usr/bin")).unwrap();
        std::fs::create_dir_all(l.join("rootfs/usr/lib/aarch64-linux-gnu/tegra")).unwrap();
        put(&l.join("rootfs/etc/nv_tegra_release"), b"# R36 (release), REVISION: 4.3, GCID: 38968081, BOARD: generic, EABI: aarch64\n");
        l
    }

    #[test]
    fn carriers_round_trip_and_know_their_overlay() {
        for c in Carrier::ALL {
            assert_eq!(Carrier::parse(c.id()), Some(c));
            assert_eq!(c.info().board_conf, BOARD_CONF);
        }
        let a = Carrier::SeeedA603.info();
        assert_eq!(a.overlay_archive, Some("603_jp62.tar.gz"));
        assert!(a.camera_dtbo.contains("a603"));
        assert!(a.overlay_files.iter().any(|f| f.rel == "kernel/Image"));
        assert!(Carrier::OrinNanoDevkit.info().overlay_archive.is_none());
        assert!(!Carrier::RecomputerJ401.info().tested);
        assert_eq!(serde_json::to_string(&Carrier::SeeedA603).unwrap(), "\"seeed_a603\"");
    }

    #[test]
    fn archives_found_and_md5_checked() {
        let t = TempDir::new("arch");
        put(&t.0.join(BSP_ARCHIVE.0), b"not the real bsp");
        put(&t.0.join(ROOTFS_ARCHIVE.0), b"rootfs");
        let s = find_archives(&t.0, Carrier::SeeedA603, false);
        assert_eq!(s.archives.len(), 3);
        assert!(!s.complete, "the overlay is missing");
        assert_eq!(s.archives[2].role, "overlay");
        assert!(s.archives[2].path.is_none());
        // the devkit needs no overlay; unchecked md5 does not block
        let d = find_archives(&t.0, Carrier::OrinNanoDevkit, false);
        assert_eq!(d.archives.len(), 2);
        assert!(d.complete);
        // checked: a wrong md5 is caught and blocks
        let d = find_archives(&t.0, Carrier::OrinNanoDevkit, true);
        assert_eq!(d.archives[0].md5.as_deref(), Some(md5s(b"not the real bsp").as_str()));
        assert_eq!(d.archives[0].md5_ok, Some(false));
        assert!(!d.complete);
        assert_eq!(file_md5(&t.0.join(ROOTFS_ARCHIVE.0)).unwrap(), md5s(b"rootfs"));
    }

    #[test]
    fn overlay_detected_by_md5() {
        let t = TempDir::new("ovl");
        let l = fake_kit(&t.0);
        let files: Vec<(&str, &[u8])> = vec![("p3768-0000-p3767-0000-a0.conf", b"seeed conf"), ("kernel/Image", b"seeed kernel")];
        let table: Vec<OverlayFile> = files
            .iter()
            .map(|(rel, b)| OverlayFile { rel: Box::leak(rel.to_string().into_boxed_str()), md5: Box::leak(md5s(b).into_boxed_str()) })
            .collect();
        let o = check_overlay(&l, "603_jp62", &table);
        assert!(!o.applied);
        assert_eq!(o.missing.len(), 2);
        put(&l.join("kernel/Image"), b"nvidia kernel");
        put(&l.join("p3768-0000-p3767-0000-a0.conf"), b"seeed conf");
        let o = check_overlay(&l, "603_jp62", &table);
        assert_eq!(o.matched, vec!["p3768-0000-p3767-0000-a0.conf"]);
        assert_eq!(o.mismatched, vec!["kernel/Image"]);
        assert!(!o.applied);
        put(&l.join("kernel/Image"), b"seeed kernel");
        assert!(check_overlay(&l, "603_jp62", &table).applied);
        assert!(!check_overlay(&l, "none", &[]).applied, "an empty list proves nothing");
    }

    #[test]
    fn kit_check_names_what_is_missing() {
        let t = TempDir::new("check");
        let l = fake_kit(&t.0);
        // the devkit: a stock BSP is enough
        let mut k = flash::inspect_l4t(&l).unwrap();
        k.rootfs_ownership_ok = Some(true);
        let c = evaluate(k.clone(), Carrier::OrinNanoDevkit);
        assert!(c.release_ok);
        assert!(c.ready, "{:?}", c.problems);
        assert!(c.overlay.is_none());
        // the A603 needs Seeed's files
        let c = evaluate(k.clone(), Carrier::SeeedA603);
        assert!(!c.ready);
        assert!(c.problems.iter().any(|p| p.code == "overlay"));
        assert_eq!(c.overlay.as_ref().unwrap().missing.len(), A603_OVERLAY_FILES.len());
        // a rootfs extracted as a normal user and no apply_binaries
        k.rootfs_ownership_ok = Some(false);
        k.binaries_applied = false;
        k.release = Some("36.3.0".into());
        let c = evaluate(k, Carrier::OrinNanoDevkit);
        let codes: Vec<&str> = c.problems.iter().map(|p| p.code.as_str()).collect();
        assert_eq!(codes, vec!["release", "rootfs_owner", "binaries"]);
        // `check` accepts the folder that holds Linux_for_Tegra
        assert!(check(&t.0, Carrier::OrinNanoDevkit).is_some());
        assert!(check(&t.0.join("nothing"), Carrier::OrinNanoDevkit).is_none());
    }

    fn archives_dir(t: &TempDir, overlay: bool) -> (PathBuf, ArchiveSet) {
        let src = t.0.join("archives");
        put(&src.join(BSP_ARCHIVE.0), b"b");
        put(&src.join(ROOTFS_ARCHIVE.0), b"r");
        if overlay {
            put(&src.join("603_jp62.tar.gz"), b"o");
        }
        let mut set = find_archives(&src, Carrier::SeeedA603, false);
        // pretend the real archives: their md5 is checked by the script itself
        for a in &mut set.archives {
            if a.size.is_some() {
                a.md5_ok = Some(true);
                a.md5 = Some(a.expected_md5.clone());
            }
        }
        set.complete = set.archives.iter().all(|a| a.size.is_some());
        set.free_bytes = Some(PREP_NEED_BYTES * 2);
        (src, set)
    }

    // the flash kit is made on Linux only (bash, tar, root-owned rootfs)
    #[cfg(unix)]
    #[test]
    fn prepare_script_follows_the_seeed_procedure() {
        let t = TempDir::new("prep");
        let (src, set) = archives_dir(&t, true);
        let dest = t.0.join("kits");
        std::fs::create_dir_all(&dest).unwrap();
        let req = PrepareRequest { archives_dir: src.clone(), dest_dir: dest.clone(), carrier: Carrier::SeeedA603 };
        let p = match prepare_plan(&req, &set) {
            Ok(p) => p,
            // a CI machine with little disk: the space check is the only acceptable refusal
            Err(e) if e.contains("GiB free") => return,
            Err(e) => panic!("{e}"),
        };
        assert_eq!(p.l4t_dir, dest.join("Linux_for_Tegra"));
        assert_eq!(p.steps.len(), 7);
        let s = &p.script;
        // md5 of every archive is checked first, as root, on the bytes that are extracted
        let md5_at = s.find("want_md5 \"$BSP_MD5\"").unwrap();
        let bsp_at = s.find("as_owner tar -xf \"$SRC/$BSP\"").unwrap();
        assert!(md5_at < bsp_at);
        assert!(s.contains(&format!("BSP_MD5='{}'", BSP_ARCHIVE.1)));
        assert!(s.contains(&format!("ROOTFS_MD5='{}'", ROOTFS_ARCHIVE.1)));
        assert!(s.contains("OVERLAY_MD5='748eaf0eb15860340778b95c46151519'"));
        // the order of the vendor's procedure
        let order = [
            "md5sum -c --quiet - >/dev/null 2>&1 <<'BASIR_MD5'",
            "as_owner tar -xf \"$SRC/$BSP\"",
            "tar -xpf \"$SRC/$ROOTFS\" -C \"$L4T/rootfs/\"",
            "as_owner tar -zxpf \"$SRC/$OVERLAY\"",
            "cp -r \"$WORK/$OVERLAY_DIR/Linux_for_Tegra/\"* \"$L4T/\"",
            "dpkg-query -W",
            "apt-get update || note",
            "apt-get install -y $missing",
            "./apply_binaries.sh",
            "overlay_done || die",
            "== done",
        ];
        let mut last = 0;
        for o in order {
            let at = s[last..].find(o).unwrap_or_else(|| panic!("missing or out of order: {o}")) + last;
            last = at;
        }
        // every step prints its marker, in order, and the UI can read it
        for (i, label) in p.steps.iter().enumerate() {
            let line = format!("step {} {}", i + 1, sh_quote(label));
            assert!(s.contains(&line), "{line}");
            let (n, m, l) = flash::parse_progress(&format!("== step {}/{}: {label}", i + 1, p.steps.len())).unwrap();
            assert_eq!((n as usize, m as usize, l.as_str()), (i + 1, 7, label.as_str()));
        }
        // the overlay is verified against Seeed's md5 list
        for f in A603_OVERLAY_FILES {
            assert!(s.contains(&format!("{}  {}", f.md5, f.rel)));
        }
        // never removes a kit: removes only its own scratch folder; every step can be skipped when done
        assert!(!s.contains("rm -rf \"$L4T") && !s.contains("rm -rf -- \"$L4T"));
        for f in ["bsp_done", "rootfs_done", "overlay_done", "binaries_done"] {
            assert!(s.contains(&format!("if {f}; then")) || s.contains(&format!("elif {f}; then")), "{f}");
        }
        // NVIDIA's prerequisites script is not run: its apt-get update fails on unrelated repositories
        assert!(!s.contains("l4t_flash_prerequisites.sh)"));
        for pkg in PREREQ_PACKAGES {
            assert!(s.contains(pkg));
        }
        assert!(!p.resume);
        assert!(p.already.iter().all(|a| !a));
        assert!(p.commands.iter().any(|c| c == "sudo cp -r 603_jp62/Linux_for_Tegra/* Linux_for_Tegra/"));
        let out = std::process::Command::new("bash").arg("-n").arg("-c").arg(s).output().unwrap();
        assert!(out.status.success(), "bash -n: {}", String::from_utf8_lossy(&out.stderr));
    }

    // the flash kit is made on Linux only (bash, tar, root-owned rootfs)
    #[cfg(unix)]
    #[test]
    fn a_part_made_kit_is_carried_on() {
        let t = TempDir::new("prep-resume");
        let (src, mut set) = archives_dir(&t, true);
        let dest = t.0.join("kits");
        // the BSP is extracted, the rootfs not yet; the BSP archive itself is gone
        let l = dest.join("Linux_for_Tegra");
        for f in ["flash.sh", "tools/kernel_flash/l4t_initrd_flash.sh", "bootloader/x"] {
            put(&l.join(f), b"#!/bin/bash\n");
        }
        put(&l.join("nv_tegra/bsp_version"), b"BSP_BRANCH=36\nBSP_MAJOR=4\nBSP_MINOR=3\n");
        std::fs::create_dir_all(l.join("rootfs")).unwrap();
        set.archives.retain(|a| a.role != "bsp");
        let req = PrepareRequest { archives_dir: src.clone(), dest_dir: dest.clone(), carrier: Carrier::SeeedA603 };
        match prepare_plan(&req, &set) {
            Ok(p) => {
                assert!(p.resume);
                assert_eq!(p.already, vec![false, true, false, false, false, false, false]);
            }
            Err(e) => assert!(e.contains("GiB free"), "{e}"),
        }
        // a rootfs extracted by a normal user cannot be carried on
        put(&l.join("rootfs/etc/os-release"), b"NAME=Ubuntu\n");
        put(&l.join("rootfs/etc/passwd"), b"root:x:0:0::/root:/bin/bash\n");
        std::fs::create_dir_all(l.join("rootfs/usr/bin")).unwrap();
        let e = prepare_plan(&req, &set).unwrap_err();
        assert!(e.contains("without root"), "{e}");
        // another release is refused
        put(&l.join("nv_tegra/bsp_version"), b"BSP_BRANCH=36\nBSP_MAJOR=3\nBSP_MINOR=0\n");
        assert!(prepare_plan(&req, &set).unwrap_err().contains("R36.3.0"));
    }

    #[test]
    fn prepare_refuses_what_is_not_right() {
        let t = TempDir::new("prep-bad");
        let (src, mut set) = archives_dir(&t, false);
        let dest = t.0.join("kits");
        std::fs::create_dir_all(dest.join("Linux_for_Tegra/nothing")).unwrap();
        set.archives[1].md5_ok = Some(false);
        set.archives[1].md5 = Some("0".repeat(32));
        let req = PrepareRequest { archives_dir: src.clone(), dest_dir: dest.clone(), carrier: Carrier::SeeedA603 };
        let e = prepare_plan(&req, &set).unwrap_err();
        assert!(e.contains("603_jp62.tar.gz is not in"), "{e}");
        assert!(e.contains("download it again"), "{e}");
        assert!(e.contains("is not an L4T BSP"), "{e}");
        // the devkit has no overlay step to run
        let (src2, set2) = {
            let t2 = TempDir::new("prep-dev");
            let r = archives_dir(&t2, false);
            std::mem::forget(t2);
            r
        };
        let mut set2 = set2;
        set2.carrier = Carrier::OrinNanoDevkit;
        set2.archives.retain(|a| a.role != "overlay");
        let dest2 = src2.parent().unwrap().join("kits2");
        std::fs::create_dir_all(&dest2).unwrap();
        let req2 = PrepareRequest { archives_dir: src2.clone(), dest_dir: dest2.clone(), carrier: Carrier::OrinNanoDevkit };
        match prepare_plan(&req2, &set2) {
            Ok(p) => {
                assert!(p.script.contains("OVERLAY=''"));
                assert!(!p.script.contains("BASIR_MD5"));
            }
            Err(e) => assert!(e.contains("GiB free"), "{e}"),
        }
        let _ = std::fs::remove_dir_all(src2.parent().unwrap());
    }
}
