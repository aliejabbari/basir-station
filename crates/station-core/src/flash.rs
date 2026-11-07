//! Setting up a brand-new board from zero: flash JetPack with the identity already baked in.
//!
//! The board is put in USB recovery mode, this computer bakes a user, hostname, SSH and a static
//! IP into an L4T `Linux_for_Tegra/rootfs` (a port of `deploy/provision/bake_rootfs.sh`), then
//! flashes it with NVIDIA's `l4t_initrd_flash.sh`. The board boots straight to SSH with no
//! oem-config wizard, and the Station takes over from there.
//!
//! Everything here is pure and testable except the helpers that touch this computer
//! (`find_recovery_devices`, `find_l4t_dirs`, `write_script`, `terminal_command`). Nothing in this
//! module runs the flash itself: `plan` produces a bash script, the UI runs it as root
//! (`pkexec bash <file>` or a terminal with `sudo`) and follows its `== step N/M: label` lines with
//! `parse_progress`.
//!
//! The password never appears in the script, on a command line or in the log: `write_script`
//! puts it in a 0600 file next to the script, the script hashes it with `openssl passwd -6 -stdin`
//! (stdin, not argv) and deletes the file.
//!
//! Flashing works only on Linux x86_64 (NVIDIA's flashing tools are x86_64 Linux programs);
//! elsewhere `supported()` is false and the device scan returns nothing.

use std::fmt;
use std::io;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The two kits on the development PC, checked first.
pub const KNOWN_L4T_DIRS: &[&str] = &[
    "/data/jetpack/JetPack_6.2.2_Linux_JETSON_ORIN_NANO_TARGETS/Linux_for_Tegra",
    "/data/jetpack/bootFromExternalStorage-jp62/R36.4.3/Linux_for_Tegra",
];

/// The wired NIC on our carriers (Seeed A603, Leetop). Some NVIDIA carriers use `eth0`.
pub const DEFAULT_IFACE: &str = "enP8p1s0";

/// NVIDIA's USB vendor id.
pub const NVIDIA_VID: &str = "0955";

/// Recovery-mode USB product ids, from the `fill_devpaths` table in
/// `tools/kernel_flash/l4t_initrd_flash.sh` (and `nvautoflash.sh`) of L4T R36.4.3 and R36.5.0.
/// (product id, module, is an Orin Nano/NX p3767 module that this flow can flash)
const RECOVERY_IDS: &[(&str, &str, bool)] = &[
    ("7323", "Jetson Orin NX 16GB (p3767-0000)", true),
    ("7423", "Jetson Orin NX 8GB (p3767-0001)", true),
    ("7523", "Jetson Orin Nano 8GB (p3767-0003/0005)", true),
    ("7623", "Jetson Orin Nano 4GB (p3767-0004)", true),
    ("7023", "Jetson AGX Orin (p3701)", false),
    ("7223", "Jetson AGX Orin 32GB (p3701)", false),
    ("7019", "Jetson AGX Xavier", false),
    ("7e19", "Jetson Xavier NX", false),
];

/// Flashing runs on this computer only if it is Linux x86_64.
pub fn supported() -> bool {
    cfg!(all(target_os = "linux", target_arch = "x86_64"))
}

/// The script must run as root (the rootfs is root-owned and flashing needs USB + loop devices).
pub fn script_needs_root() -> bool {
    true
}

// ------------------------------------------------------------------------------------------------
// Recovery-mode devices
// ------------------------------------------------------------------------------------------------

/// A Jetson in USB recovery mode, as seen in sysfs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryDevice {
    /// The sysfs device name, e.g. `3-7` (bus 3, port 7).
    pub bus_path: String,
    pub busnum: Option<u32>,
    pub devnum: Option<u32>,
    /// `idProduct`, lower case hex, e.g. `7523`.
    pub product_id: String,
    /// A guess from the product id, e.g. `Jetson Orin Nano 8GB (p3767-0003/0005)`.
    pub model: String,
    /// An Orin Nano / Orin NX (p3767) module: what this flow flashes.
    pub orin_nano_family: bool,
    /// The USB serial string, when the device reports one.
    pub serial: Option<String>,
}

/// Jetsons in recovery mode attached to this computer. Empty when flashing is not supported here.
pub fn find_recovery_devices() -> Vec<RecoveryDevice> {
    if !supported() {
        return Vec::new();
    }
    find_recovery_devices_in(Path::new("/sys/bus/usb/devices"))
}

/// Same, with the sysfs directory injectable (tests use a fake tree).
pub fn find_recovery_devices_in(sysfs_usb_devices: &Path) -> Vec<RecoveryDevice> {
    let Ok(rd) = std::fs::read_dir(sysfs_usb_devices) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let dir = e.path();
        let Some(vid) = read_trim(&dir.join("idVendor")) else { continue };
        if !vid.eq_ignore_ascii_case(NVIDIA_VID) {
            continue;
        }
        let Some(pid) = read_trim(&dir.join("idProduct")) else { continue };
        let pid = pid.to_ascii_lowercase();
        let Some(&(_, model, nano)) = RECOVERY_IDS.iter().find(|(p, _, _)| *p == pid) else {
            continue;
        };
        out.push(RecoveryDevice {
            bus_path: name,
            busnum: read_trim(&dir.join("busnum")).and_then(|s| s.parse().ok()),
            devnum: read_trim(&dir.join("devnum")).and_then(|s| s.parse().ok()),
            product_id: pid,
            model: model.to_string(),
            orin_nano_family: nano,
            serial: read_trim(&dir.join("serial")).filter(|s| !s.is_empty()),
        });
    }
    out.sort_by(|a, b| a.bus_path.cmp(&b.bus_path));
    out
}

fn read_trim(p: &Path) -> Option<String> {
    std::fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

// ------------------------------------------------------------------------------------------------
// Linux_for_Tegra folders
// ------------------------------------------------------------------------------------------------

/// What a `Linux_for_Tegra` folder holds, read without changing anything.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct L4tDir {
    pub path: PathBuf,
    /// e.g. `36.4.3`, from `rootfs/etc/nv_tegra_release` or else `nv_tegra/bsp_version`.
    pub release: Option<String>,
    /// `rootfs/etc/os-release` and `rootfs/usr/bin` exist (the sample rootfs was extracted).
    pub rootfs_populated: bool,
    /// `rootfs/usr/lib/aarch64-linux-gnu/tegra` exists (`apply_binaries.sh` was run).
    pub binaries_applied: bool,
    /// The rootfs was extracted as root (`sudo tar xpf`): `usr/bin/sudo` is owned by root and
    /// setuid. `Some(false)` means a flashed board would have no working sudo. `None` when it
    /// cannot be checked (no rootfs, or not a Unix host).
    pub rootfs_ownership_ok: Option<bool>,
    /// Orin Nano / NX board configs (names without `.conf`): `jetson-orin-nano-devkit*`, `p3768-*`,
    /// `p3509-*-p3767-*`, plus vendor configs that build on `p3767.conf.common`.
    pub board_confs: Vec<String>,
    /// The subset of `board_confs` that does not come from NVIDIA (a carrier vendor's BSP).
    pub vendor_confs: Vec<String>,
    /// An IMX296 driver, device tree or overlay was found under `kernel/`, `rootfs/boot` or the
    /// rootfs kernel modules. A stock JetPack has none.
    pub camera_driver: bool,
    /// Where the IMX296 evidence was found (first hit), for the UI.
    pub camera_driver_evidence: Option<String>,
    /// Kit files the flow needs that are absent (relative paths).
    pub missing_files: Vec<String>,
    /// Kit scripts that run as root but are world-writable (relative paths).
    pub world_writable_scripts: Vec<String>,
    /// Login users (uid 1000..60000) already present in the rootfs, e.g. from an earlier bake.
    pub existing_users: Vec<String>,
}

/// Files the flow uses, relative to `Linux_for_Tegra`.
const REQUIRED_FILES: &[&str] = &[
    "flash.sh",
    "tools/kernel_flash/l4t_initrd_flash.sh",
    "tools/kernel_flash/flash_l4t_t234_nvme.xml",
    "bootloader/generic/cfg/flash_t234_qspi.xml",
    "tools/l4t_create_default_user.sh",
];

/// Candidate `Linux_for_Tegra` folders: the two known kits, `~/nvidia/nvidia_sdk/*/Linux_for_Tegra`
/// and `extra` (each either a `Linux_for_Tegra` folder or a folder containing one). Only folders
/// that look like an L4T BSP are returned. Read-only.
pub fn find_l4t_dirs(extra: &[PathBuf]) -> Vec<L4tDir> {
    let mut cands: Vec<PathBuf> = KNOWN_L4T_DIRS.iter().map(PathBuf::from).collect();
    if let Some(home) = home_dir() {
        let sdk = home.join("nvidia").join("nvidia_sdk");
        if let Ok(rd) = std::fs::read_dir(&sdk) {
            let mut v: Vec<PathBuf> = rd.flatten().map(|e| e.path().join("Linux_for_Tegra")).collect();
            v.sort();
            cands.extend(v);
        }
    }
    for p in extra {
        cands.push(p.clone());
        cands.push(p.join("Linux_for_Tegra"));
    }
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut out = Vec::new();
    for c in cands {
        if !looks_like_l4t(&c) {
            continue;
        }
        let key = std::fs::canonicalize(&c).unwrap_or_else(|_| c.clone());
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        if let Some(d) = inspect_l4t(&c) {
            out.push(d);
        }
    }
    out
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

fn looks_like_l4t(p: &Path) -> bool {
    p.is_dir() && p.join("flash.sh").is_file() && (p.join("bootloader").is_dir() || p.join("tools").is_dir())
}

/// Read one `Linux_for_Tegra` folder. `None` if it does not look like an L4T BSP.
pub fn inspect_l4t(path: &Path) -> Option<L4tDir> {
    if !looks_like_l4t(path) {
        return None;
    }
    let rfs = path.join("rootfs");
    let rootfs_populated = rfs.join("etc/os-release").is_file() && rfs.join("usr/bin").is_dir();
    let binaries_applied = rfs.join("usr/lib/aarch64-linux-gnu/tegra").is_dir();
    let release = std::fs::read_to_string(rfs.join("etc/nv_tegra_release"))
        .ok()
        .and_then(|s| parse_nv_tegra_release(&s))
        .or_else(|| {
            std::fs::read_to_string(path.join("nv_tegra/bsp_version"))
                .ok()
                .and_then(|s| parse_bsp_version(&s))
        });
    let (board_confs, vendor_confs) = list_board_confs(path);
    let (camera_driver, camera_driver_evidence) = match find_imx296(path) {
        Some(ev) => (true, Some(ev)),
        None => (false, None),
    };
    let missing_files = REQUIRED_FILES
        .iter()
        .filter(|f| !path.join(f).is_file())
        .map(|f| f.to_string())
        .collect();
    let world_writable_scripts = [
        "flash.sh",
        "tools/kernel_flash/l4t_initrd_flash.sh",
        "tools/l4t_create_default_user.sh",
    ]
    .iter()
    .filter(|f| is_world_writable(&path.join(f)))
    .map(|f| f.to_string())
    .collect();
    Some(L4tDir {
        path: path.to_path_buf(),
        release,
        rootfs_populated,
        binaries_applied,
        rootfs_ownership_ok: if rootfs_populated { rootfs_owned_by_root(&rfs) } else { None },
        board_confs,
        vendor_confs,
        camera_driver,
        camera_driver_evidence,
        missing_files,
        world_writable_scripts,
        existing_users: std::fs::read_to_string(rfs.join("etc/passwd"))
            .map(|s| login_users(&s))
            .unwrap_or_default(),
    })
}

/// `# R36 (release), REVISION: 4.3, GCID: ...` -> `36.4.3`.
pub fn parse_nv_tegra_release(text: &str) -> Option<String> {
    let line = text.lines().find(|l| l.contains("REVISION:"))?;
    let major = line.split_once("# R").map(|x| x.1).or_else(|| line.split_once('R').map(|x| x.1))?;
    let major: String = major.chars().take_while(|c| c.is_ascii_digit()).collect();
    let rev = line.split_once("REVISION:")?.1.trim();
    let rev: String = rev.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let rev = rev.trim_end_matches('.');
    if major.is_empty() || rev.is_empty() {
        return None;
    }
    Some(format!("{major}.{rev}"))
}

/// `BSP_BRANCH=36`, `BSP_MAJOR=4`, `BSP_MINOR=3` -> `36.4.3`.
pub fn parse_bsp_version(text: &str) -> Option<String> {
    let get = |k: &str| {
        text.lines().find_map(|l| {
            let v = l.trim().strip_prefix(k)?.strip_prefix('=')?;
            let v = v.trim().trim_matches('"');
            (!v.is_empty() && v.chars().all(|c| c.is_ascii_digit())).then(|| v.to_string())
        })
    };
    Some(format!("{}.{}.{}", get("BSP_BRANCH")?, get("BSP_MAJOR")?, get("BSP_MINOR")?))
}

fn login_users(passwd: &str) -> Vec<String> {
    passwd
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            let uid: u32 = f.get(2)?.parse().ok()?;
            ((1000..60000).contains(&uid)).then(|| f[0].to_string())
        })
        .collect()
}

/// NVIDIA's own config families that are not Orin Nano / NX.
const NVIDIA_NON_NANO_PREFIXES: &[&str] = &[
    "jetson-agx-", "igx-", "p3737-", "p3740-", "p3971-", "p3701", "holoscan", "clara-", "jetson-xavier", "p2771-",
    "p2972-", "p3668", "e3360",
];

fn is_nvidia_nano_conf(name: &str) -> bool {
    name.starts_with("jetson-orin-nano-devkit") || name.starts_with("p3768-") || name.starts_with("p3509-")
}

fn list_board_confs(l4t: &Path) -> (Vec<String>, Vec<String>) {
    let Ok(rd) = std::fs::read_dir(l4t) else {
        return (Vec::new(), Vec::new());
    };
    let mut all = Vec::new();
    let mut vendor = Vec::new();
    for e in rd.flatten() {
        let fname = e.file_name().to_string_lossy().to_string();
        let Some(name) = fname.strip_suffix(".conf") else { continue };
        if name.is_empty() || !e.path().is_file() {
            continue;
        }
        if is_nvidia_nano_conf(name) {
            all.push(name.to_string());
            continue;
        }
        if NVIDIA_NON_NANO_PREFIXES.iter().any(|p| name.starts_with(p)) {
            continue;
        }
        // A vendor carrier config builds on NVIDIA's p3767 (Orin Nano/NX) common config.
        let mentions_p3767 = name.contains("p3767")
            || name.contains("orin-nano")
            || name.contains("orin_nano")
            || std::fs::read(e.path())
                .map(|b| contains_ci(&b, b"p3767") || contains_ci(&b, b"orin-nano"))
                .unwrap_or(false);
        if mentions_p3767 {
            all.push(name.to_string());
            vendor.push(name.to_string());
        }
    }
    all.sort();
    vendor.sort();
    (all, vendor)
}

fn contains_ci(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w.eq_ignore_ascii_case(needle))
}

/// Search for an IMX296 sensor driver: file names under `kernel/`, `rootfs/boot` and the rootfs
/// module tree, and the contents of device trees, overlays and module lists. Read-only, bounded,
/// never follows symlinks out of the tree.
fn find_imx296(l4t: &Path) -> Option<String> {
    const NEEDLE: &[u8] = b"imx296";
    const MAX_CONTENT: u64 = 8 << 20;
    let mut budget: usize = 60_000;
    let mut roots: Vec<(PathBuf, usize)> = vec![
        (l4t.join("kernel"), 4),
        (l4t.join("bootloader"), 1),
        (l4t.join("rootfs/boot"), 3),
        (l4t.join("rootfs/usr/lib/modules"), 8),
        (l4t.join("source"), 1),
    ];
    // Ubuntu 22.04 rootfs: lib -> usr/lib, already covered. Never follow a link out of the tree.
    let lib = l4t.join("rootfs/lib");
    if std::fs::symlink_metadata(&lib).map(|m| m.is_dir()).unwrap_or(false) {
        roots.push((lib.join("modules"), 8));
    }
    for (root, depth) in roots {
        let mut stack = vec![(root, 0usize)];
        while let Some((dir, d)) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for e in rd.flatten() {
                if budget == 0 {
                    return None;
                }
                budget -= 1;
                let p = e.path();
                let Ok(md) = std::fs::symlink_metadata(&p) else { continue };
                let name = e.file_name().to_string_lossy().to_ascii_lowercase();
                let rel = p.strip_prefix(l4t).unwrap_or(&p).to_string_lossy().to_string();
                if name.contains("imx296") {
                    return Some(rel);
                }
                if md.is_dir() {
                    if d < depth {
                        stack.push((p, d + 1));
                    }
                    continue;
                }
                if !md.is_file() || md.len() > MAX_CONTENT {
                    continue;
                }
                let scan = name.ends_with(".dtb") || name.ends_with(".dtbo") || name.ends_with(".list");
                if scan && std::fs::read(&p).map(|b| contains_ci(&b, NEEDLE)).unwrap_or(false) {
                    return Some(format!("{rel} (mentions imx296)"));
                }
            }
        }
    }
    None
}

#[cfg(unix)]
fn rootfs_owned_by_root(rfs: &Path) -> Option<bool> {
    use std::os::unix::fs::MetadataExt;
    let sudo = rfs.join("usr/bin/sudo");
    if let Ok(md) = std::fs::symlink_metadata(&sudo) {
        return Some(md.uid() == 0 && md.mode() & 0o4000 != 0);
    }
    std::fs::symlink_metadata(rfs.join("etc/passwd")).ok().map(|md| md.uid() == 0)
}

#[cfg(not(unix))]
fn rootfs_owned_by_root(_rfs: &Path) -> Option<bool> {
    None
}

#[cfg(unix)]
fn is_world_writable(p: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(p).map(|m| m.mode() & 0o002 != 0).unwrap_or(false)
}

#[cfg(not(unix))]
fn is_world_writable(_p: &Path) -> bool {
    false
}

// ------------------------------------------------------------------------------------------------
// The request and the plan
// ------------------------------------------------------------------------------------------------

/// Where the root filesystem goes. QSPI (bootloader) is always flashed too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Storage {
    Nvme,
    Sd,
    Usb,
}

impl Storage {
    /// The root partition as the Jetson sees it (`--external-device`).
    pub fn external_device(self) -> &'static str {
        match self {
            Storage::Nvme => "nvme0n1p1",
            Storage::Sd => "mmcblk0p1",
            Storage::Usb => "sda1",
        }
    }

    /// The UEFI boot-order overlay NVIDIA's SDK Manager adds for this storage
    /// (`nvsdkmanager_flash.sh`), so the board boots the device that was just flashed.
    pub fn boot_order_overlay(self) -> &'static str {
        match self {
            Storage::Nvme => "BootOrderNvme.dtbo",
            Storage::Sd => "BootOrderSD.dtbo",
            Storage::Usb => "BootOrderUsb.dtbo",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Storage::Nvme => "NVMe SSD",
            Storage::Sd => "microSD card",
            Storage::Usb => "USB drive",
        }
    }
}

/// A password that never shows up in `Debug` output and is never serialized.
#[derive(Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    pub fn new(s: impl Into<String>) -> Self {
        Secret(s.into())
    }
    pub fn expose(&self) -> &str {
        &self.0
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_empty() { "<empty>" } else { "<hidden>" })
    }
}

impl From<&str> for Secret {
    fn from(s: &str) -> Self {
        Secret(s.to_string())
    }
}

impl From<String> for Secret {
    fn from(s: String) -> Self {
        Secret(s)
    }
}

fn default_iface() -> String {
    DEFAULT_IFACE.to_string()
}

/// What the operator asks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlashRequest {
    pub l4t_dir: PathBuf,
    /// Board config name without `.conf`, e.g. `jetson-orin-nano-devkit-super`.
    pub board_conf: String,
    pub storage: Storage,
    pub user: String,
    /// Accepted from the UI, never sent back.
    #[serde(skip_serializing, default)]
    pub password: Secret,
    pub hostname: String,
    /// e.g. `10.0.0.9/24`.
    pub ip_cidr: String,
    #[serde(default)]
    pub gateway: Option<String>,
    /// DNS server, used only with a gateway (default 8.8.8.8, as `bake_rootfs.sh`).
    #[serde(default)]
    pub dns: Option<String>,
    #[serde(default = "default_iface")]
    pub iface: String,
}

/// Something the operator should know before flashing. `code` is stable, `message` is for people.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlashWarning {
    pub code: String,
    pub message: String,
}

fn warn(code: &str, message: impl Into<String>) -> FlashWarning {
    FlashWarning { code: code.to_string(), message: message.into() }
}

/// A checked request turned into a script.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlashPlan {
    pub l4t_dir: PathBuf,
    pub l4t_release: Option<String>,
    pub board_conf: String,
    pub storage: Storage,
    pub external_device: String,
    pub user: String,
    pub hostname: String,
    pub ip_cidr: String,
    /// The address alone, for the SSH step after the flash.
    pub ip: String,
    pub gateway: Option<String>,
    pub iface: String,
    pub warnings: Vec<FlashWarning>,
    /// Step labels, in order; the script prints `== step N/M: <label>` for each.
    pub steps: Vec<String>,
    /// The flash command the script runs (inside `Linux_for_Tegra`), for display.
    pub flash_command: String,
    /// File name `write_script` uses for the script.
    pub script_name: String,
    /// File name `write_script` uses for the password (next to the script, 0600, deleted by it).
    pub password_file_name: String,
    /// The complete bash script. Contains no password.
    pub script: String,
    #[serde(skip)]
    password: Secret,
}

impl fmt::Debug for FlashPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FlashPlan")
            .field("l4t_dir", &self.l4t_dir)
            .field("l4t_release", &self.l4t_release)
            .field("board_conf", &self.board_conf)
            .field("storage", &self.storage)
            .field("user", &self.user)
            .field("hostname", &self.hostname)
            .field("ip_cidr", &self.ip_cidr)
            .field("gateway", &self.gateway)
            .field("iface", &self.iface)
            .field("warnings", &self.warnings)
            .field("flash_command", &self.flash_command)
            .field("password", &self.password)
            .finish_non_exhaustive()
    }
}

impl FlashPlan {
    /// A plan that came back from the UI has no password (it is never serialized); set it again
    /// before `write_script`.
    pub fn set_password(&mut self, password: Secret) {
        self.password = password;
    }
    pub fn has_password(&self) -> bool {
        !self.password.is_empty()
    }
}

/// Usernames the rootfs already uses for system accounts, or that would be confusing.
const RESERVED_USERS: &[&str] = &[
    "root", "daemon", "bin", "sys", "sync", "games", "man", "lp", "mail", "news", "uucp", "proxy", "www-data",
    "backup", "list", "irc", "gnats", "nobody", "systemd-network", "systemd-resolve", "messagebus", "sshd",
    "syslog", "avahi", "gdm", "lightdm", "colord", "pulse", "rtkit", "sudo", "admin", "adm", "video", "dialout",
    "gpio", "i2c", "plugdev", "render", "audio",
];

/// Linux user name: starts with a lower-case letter or `_`, then lower-case letters, digits,
/// `_` or `-`, at most 32 characters, not a system account.
pub fn validate_user(u: &str) -> Result<(), String> {
    let ok_first = u.chars().next().is_some_and(|c| c.is_ascii_lowercase() || c == '_');
    let ok_rest = u.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
    if u.is_empty() || u.len() > 32 || !ok_first || !ok_rest {
        return Err(format!(
            "user name '{u}' is not valid: use 1-32 characters, lower-case letters, digits, '_' or '-', starting with a letter"
        ));
    }
    if RESERVED_USERS.contains(&u) {
        return Err(format!("user name '{u}' is a system account or group name; choose another (e.g. vns)"));
    }
    Ok(())
}

/// RFC 1123 host name: labels of 1-63 letters, digits and '-', not starting or ending with '-',
/// at most 253 characters in all. A single label (e.g. `vns-05`) is what boards use.
pub fn validate_hostname(h: &str) -> Result<(), String> {
    let bad = || {
        Err(format!(
            "host name '{h}' is not valid: use letters, digits and '-', not starting or ending with '-', at most 63 characters (e.g. vns-05)"
        ))
    };
    if h.is_empty() || h.len() > 253 {
        return bad();
    }
    for label in h.split('.') {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return bad();
        }
    }
    if h.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return bad();
    }
    Ok(())
}

/// `a.b.c.d/nn` -> (address, prefix). A host address on its subnet, not the network or broadcast.
pub fn parse_ip_cidr(s: &str) -> Result<(Ipv4Addr, u8), String> {
    let bad = |why: &str| Err(format!("IP address '{s}' is not valid: {why} (expected e.g. 10.0.0.9/24)"));
    let Some((a, p)) = s.trim().split_once('/') else {
        return bad("the /prefix is missing");
    };
    let Ok(ip) = a.parse::<Ipv4Addr>() else { return bad("not an IPv4 address") };
    let Ok(prefix) = p.parse::<u8>() else { return bad("the prefix is not a number") };
    if !(8..=32).contains(&prefix) {
        return bad("the prefix must be between 8 and 32");
    }
    if ip.is_unspecified() || ip.is_loopback() || ip.is_multicast() || ip.is_broadcast() || ip.is_link_local() {
        return bad("not a usable host address");
    }
    if prefix <= 30 {
        let mask = u32::MAX << (32 - prefix as u32);
        let host = u32::from(ip) & !mask;
        if host == 0 {
            return bad("that is the network address of the subnet");
        }
        if host == !mask {
            return bad("that is the broadcast address of the subnet");
        }
    }
    Ok((ip, prefix))
}

fn same_subnet(a: Ipv4Addr, b: Ipv4Addr, prefix: u8) -> bool {
    let mask = if prefix == 0 { 0 } else { u32::MAX << (32 - prefix as u32) };
    u32::from(a) & mask == u32::from(b) & mask
}

/// A Linux interface name: 1-15 characters, letters, digits, `_`, `-`, `.`.
pub fn validate_iface(i: &str) -> Result<(), String> {
    if i.is_empty() || i.len() > 15 || !i.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')) {
        return Err(format!("network interface '{i}' is not valid (e.g. {DEFAULT_IFACE} or eth0)"));
    }
    Ok(())
}

fn validate_conf_name(c: &str) -> Result<(), String> {
    if c.is_empty()
        || c.len() > 128
        || c.starts_with('.')
        || !c.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | '+'))
    {
        return Err(format!("board config '{c}' is not a valid config name (e.g. jetson-orin-nano-devkit-super)"));
    }
    Ok(())
}

const WEAK_PASSWORDS: &[&str] =
    &["nvidia", "jetson", "password", "12345678", "123456789", "1234567890", "qwerty", "admin", "ubuntu", "basir"];

/// `None` if the password is acceptable, else why it is weak (a warning, not an error).
pub fn password_weakness(user: &str, hostname: &str, pw: &str) -> Option<String> {
    let lower = pw.to_ascii_lowercase();
    if pw.chars().count() < 8 {
        return Some("shorter than 8 characters".into());
    }
    if WEAK_PASSWORDS.contains(&lower.as_str()) {
        return Some("a well-known default password".into());
    }
    if lower == user.to_ascii_lowercase() || lower == hostname.to_ascii_lowercase() {
        return Some("the same as the user or host name".into());
    }
    let classes = [
        pw.chars().any(|c| c.is_ascii_lowercase()),
        pw.chars().any(|c| c.is_ascii_uppercase()),
        pw.chars().any(|c| c.is_ascii_digit()),
        pw.chars().any(|c| !c.is_ascii_alphanumeric()),
    ]
    .iter()
    .filter(|b| **b)
    .count();
    if classes < 2 {
        return Some("uses only one kind of character".into());
    }
    None
}

/// The step labels, in the order the script runs them.
const STEP_LABELS: &[&str] = &[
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

/// Check the request against the folder and build the script. All problems are reported at once,
/// one per line.
pub fn plan(req: &FlashRequest, l4t: &L4tDir) -> Result<FlashPlan, String> {
    let mut errs: Vec<String> = Vec::new();
    let mut warnings: Vec<FlashWarning> = Vec::new();

    // -- identity
    if let Err(e) = validate_user(&req.user) {
        errs.push(e);
    }
    if let Err(e) = validate_hostname(&req.hostname) {
        errs.push(e);
    }
    let pw = req.password.expose();
    if pw.is_empty() {
        errs.push("the password is empty".into());
    } else if pw.len() > 128 {
        errs.push("the password is longer than 128 characters".into());
    } else if pw.chars().any(|c| c.is_control()) {
        errs.push("the password contains a line break or control character".into());
    } else if let Some(why) = password_weakness(&req.user, &req.hostname, pw) {
        warnings.push(warn("password_weak", format!("The password is weak: {why}.")));
    }

    // -- network
    let iface = if req.iface.trim().is_empty() { DEFAULT_IFACE.to_string() } else { req.iface.trim().to_string() };
    if let Err(e) = validate_iface(&iface) {
        errs.push(e);
    }
    let ip = match parse_ip_cidr(&req.ip_cidr) {
        Ok(v) => Some(v),
        Err(e) => {
            errs.push(e);
            None
        }
    };
    let gateway = req.gateway.as_deref().map(str::trim).filter(|g| !g.is_empty()).map(str::to_string);
    if let Some(g) = &gateway {
        match g.parse::<Ipv4Addr>() {
            Err(_) => errs.push(format!("gateway '{g}' is not an IPv4 address")),
            Ok(gip) => {
                if let Some((ip, prefix)) = ip {
                    if gip == ip {
                        errs.push(format!("the gateway {g} is the board's own address"));
                    } else if !same_subnet(ip, gip, prefix) {
                        errs.push(format!("the gateway {g} is not on the board's subnet {}", req.ip_cidr.trim()));
                    }
                }
            }
        }
    }
    let dns = req.dns.as_deref().map(str::trim).filter(|d| !d.is_empty()).unwrap_or("8.8.8.8").to_string();
    if gateway.is_some() && dns.parse::<Ipv4Addr>().is_err() {
        errs.push(format!("DNS server '{dns}' is not an IPv4 address"));
    }

    // -- the kit
    if !paths_match(&req.l4t_dir, &l4t.path) {
        errs.push(format!(
            "the request names {} but the inspected folder is {}",
            req.l4t_dir.display(),
            l4t.path.display()
        ));
    }
    let l4t_str = l4t.path.to_string_lossy().to_string();
    if l4t_str.contains('\n') || l4t_str.contains('\r') {
        errs.push("the L4T folder path contains a line break".into());
    }
    if !l4t.missing_files.is_empty() {
        errs.push(format!(
            "{} is not a complete L4T BSP: missing {}",
            l4t.path.display(),
            l4t.missing_files.join(", ")
        ));
    }
    if !l4t.rootfs_populated {
        errs.push(format!(
            "the rootfs in {} is empty: extract the sample root filesystem first (sudo tar xpf Tegra_Linux_Sample-Root-Filesystem_*.tbz2 -C rootfs)",
            l4t.path.display()
        ));
    } else if !l4t.binaries_applied {
        errs.push(format!(
            "NVIDIA binaries are not applied to the rootfs in {}: run sudo ./apply_binaries.sh there first",
            l4t.path.display()
        ));
    }
    if l4t.rootfs_ownership_ok == Some(false) {
        errs.push(format!(
            "the rootfs in {} was extracted without root (usr/bin/sudo is not owned by root / not setuid): a flashed board would have no sudo and may refuse SSH. Re-extract it with sudo tar xpf ... -C rootfs, then sudo ./apply_binaries.sh",
            l4t.path.display()
        ));
    }
    match validate_conf_name(&req.board_conf) {
        Err(e) => errs.push(e),
        Ok(()) => {
            let conf_file = l4t.path.join(format!("{}.conf", req.board_conf));
            if !conf_file.is_file() {
                let hint = if l4t.board_confs.is_empty() {
                    String::new()
                } else {
                    format!(" (available: {})", l4t.board_confs.join(", "))
                };
                errs.push(format!("board config {}.conf is not in {}{hint}", req.board_conf, l4t.path.display()));
            } else if req.board_conf.ends_with("-qspi") {
                errs.push(format!(
                    "{} flashes only the QSPI bootloader, no root filesystem; choose the config without -qspi",
                    req.board_conf
                ));
            } else if req.board_conf.ends_with("-nvme") && req.storage != Storage::Nvme {
                errs.push(format!(
                    "{} is an NVMe config but the storage is {}; choose the config without -nvme",
                    req.board_conf,
                    req.storage.label()
                ));
            }
        }
    }

    if !errs.is_empty() {
        return Err(errs.join("\n"));
    }

    // -- warnings about the kit
    match l4t.release.as_deref() {
        None => warnings.push(warn("l4t_release_unknown", "The L4T release of this folder could not be read.")),
        Some(r) if !(r == "36.4" || r.starts_with("36.4.")) => warnings.push(warn(
            "l4t_not_36_4",
            format!("This folder is L4T R{r}; the fleet runs R36.4.x. BASIR's prebuilt libraries and TensorRT engines were built on R36.4."),
        )),
        _ => {}
    }
    if !l4t.camera_driver {
        warnings.push(warn(
            "no_camera_driver",
            "No IMX296 driver was found in this L4T (it looks like stock JetPack). The board will boot and BASIR will install, but the camera will not work; use the carrier vendor's BSP for camera boards.",
        ));
    }
    let others: Vec<&String> = l4t.existing_users.iter().filter(|u| **u != req.user).collect();
    if !others.is_empty() {
        warnings.push(warn(
            "rootfs_has_other_users",
            format!(
                "The rootfs already has login user(s) {} from an earlier bake; they will be flashed onto this board too.",
                others.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
            ),
        ));
    }
    if !l4t.world_writable_scripts.is_empty() {
        warnings.push(warn(
            "kit_scripts_world_writable",
            format!(
                "These kit scripts run as root but anyone can modify them: {} (chmod o-w them)",
                l4t.world_writable_scripts.join(", ")
            ),
        ));
    }
    if iface != DEFAULT_IFACE {
        warnings.push(warn(
            "iface_not_default",
            format!("The static IP is bound to '{iface}', not {DEFAULT_IFACE}; check the carrier's NIC name."),
        ));
    }
    if gateway.is_none() {
        // Not a problem on the isolated board LAN; said so the operator knows there is no route out.
        warnings.push(warn("no_gateway", "No gateway: the board gets no default route (isolated LAN)."));
    }

    let (ip, _prefix) = ip.expect("validated above");
    let overlay_present = l4t.path.join("kernel/dtb").join(req.storage.boot_order_overlay()).is_file();
    let flash_command = flash_command(&req.board_conf, req.storage, overlay_present);
    let ip_cidr = req.ip_cidr.trim().to_string();
    let script_name = format!("basir-flash-{}.sh", req.hostname);
    let password_file_name = format!("basir-flash-{}.pw", req.hostname);
    let script = render_script(&ScriptInput {
        l4t: &l4t_str,
        user: &req.user,
        hostname: &req.hostname,
        ip_cidr: &ip_cidr,
        gateway: gateway.as_deref(),
        dns: &dns,
        iface: &iface,
        board_conf: &req.board_conf,
        storage: req.storage,
        overlay_present,
        password_file_name: &password_file_name,
    });
    Ok(FlashPlan {
        l4t_dir: l4t.path.clone(),
        l4t_release: l4t.release.clone(),
        board_conf: req.board_conf.clone(),
        storage: req.storage,
        external_device: req.storage.external_device().to_string(),
        user: req.user.clone(),
        hostname: req.hostname.clone(),
        ip_cidr,
        ip: ip.to_string(),
        gateway,
        iface,
        warnings,
        steps: STEP_LABELS.iter().map(|s| s.to_string()).collect(),
        flash_command,
        script_name,
        password_file_name,
        script,
        password: req.password.clone(),
    })
}

fn paths_match(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

/// The flash command, run from inside `Linux_for_Tegra`. This is the NVIDIA Quick Start form for
/// the Orin Nano devkit (QSPI bootloader via `-p "-c bootloader/generic/cfg/flash_t234_qspi.xml"`,
/// rootfs on the external device over USB networking), with the boot-order overlay that the kit's
/// `nvsdkmanager_flash.sh` adds for the same storage.
pub fn flash_command(board_conf: &str, storage: Storage, with_boot_order_overlay: bool) -> String {
    let env = if with_boot_order_overlay {
        format!("ADDITIONAL_DTB_OVERLAY_OPT={} ", storage.boot_order_overlay())
    } else {
        String::new()
    };
    format!(
        "{env}./tools/kernel_flash/l4t_initrd_flash.sh --external-device {} -c tools/kernel_flash/flash_l4t_t234_nvme.xml -p \"-c bootloader/generic/cfg/flash_t234_qspi.xml\" --showlogs --network usb0 {} internal",
        storage.external_device(),
        board_conf
    )
}

/// Quote a value for bash: `'...'` with embedded quotes escaped.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

struct ScriptInput<'a> {
    l4t: &'a str,
    user: &'a str,
    hostname: &'a str,
    ip_cidr: &'a str,
    gateway: Option<&'a str>,
    dns: &'a str,
    iface: &'a str,
    board_conf: &'a str,
    storage: Storage,
    overlay_present: bool,
    password_file_name: &'a str,
}

/// The step marker the script prints and `parse_progress` reads.
fn step_line(n: usize) -> String {
    format!("step {} {}", n, sh_quote(STEP_LABELS[n - 1]))
}

fn render_script(i: &ScriptInput<'_>) -> String {
    let total = STEP_LABELS.len();
    let ids: String = RECOVERY_IDS.iter().filter(|r| r.2).map(|r| r.0).collect::<Vec<_>>().join(" ");
    let mut s = String::new();
    let mut put = |line: &str| {
        s.push_str(line);
        s.push('\n');
    };

    put("#!/usr/bin/env bash");
    put("# BASIR Station: set up a brand-new Jetson from zero.");
    put("# Bakes user, host name, SSH and a static IP into the L4T rootfs (port of");
    put("# deploy/provision/bake_rootfs.sh), then flashes the board in USB recovery mode.");
    put("# Generated file: run as root (sudo bash <this file>). Contains no password.");
    put("set -euo pipefail");
    put("umask 022");
    put("");
    put(&format!("L4T={}", sh_quote(i.l4t)));
    put(&format!("U={}", sh_quote(i.user)));
    put(&format!("HN={}", sh_quote(i.hostname)));
    put(&format!("IPCIDR={}", sh_quote(i.ip_cidr)));
    put(&format!("GW={}", sh_quote(i.gateway.unwrap_or(""))));
    put(&format!("DNS={}", sh_quote(i.dns)));
    put(&format!("IFACE={}", sh_quote(i.iface)));
    put(&format!("BOARD_CONF={}", sh_quote(i.board_conf)));
    put(&format!("EXT_DEV={}", sh_quote(i.storage.external_device())));
    put(&format!(
        "BOOT_ORDER_OVERLAY={}",
        sh_quote(if i.overlay_present { i.storage.boot_order_overlay() } else { "" })
    ));
    put(&format!("RECOVERY_IDS={}", sh_quote(&ids)));
    put(&format!("TOTAL={total}"));
    put("RFS=\"$L4T/rootfs\"");
    put("SELF=\"$(readlink -f \"${BASH_SOURCE[0]}\")\"");
    put("HERE=\"$(dirname \"$SELF\")\"");
    put(&format!("PASS_FILE=\"$HERE\"/{}", sh_quote(i.password_file_name)));
    put("LOG=\"$HERE/basir-flash-$HN-$(date +%Y%m%d-%H%M%S).log\"");
    put("STEP=0; STEP_LABEL='start'; PW_CLEANUP=0");
    put("");
    put("# Everything below also goes to the log. The password is never printed.");
    put("exec > >(tee -a \"$LOG\") 2>&1");
    put("");
    put("step() { STEP=\"$1\"; STEP_LABEL=\"$2\"; echo; echo \"== step $1/$TOTAL: $2\"; }");
    put("ok()   { echo \"  ok: $*\"; }");
    put("note() { echo \"  note: $*\"; }");
    put("die()  { echo \"  ERROR: $*\" >&2; exit 1; }");
    put("finish() {");
    put("  local rc=$?");
    put("  # the password file is removed whatever happens, once we know we are root");
    put("  if [[ \"$PW_CLEANUP\" == 1 ]]; then rm -f \"$PASS_FILE\"; fi");
    put("  # hand the log back to the person who owns the script");
    put("  chown --reference=\"$SELF\" \"$LOG\" 2>/dev/null || true");
    put("  if [[ $rc -ne 0 ]]; then echo \"== failed at step $STEP/$TOTAL: $STEP_LABEL (exit $rc), log: $LOG\"; fi");
    put("}");
    put("trap finish EXIT");
    put("");

    // 1. preflight
    put(&step_line(1));
    put("[[ $EUID -eq 0 ]] || die \"must run as root: sudo bash $SELF\"");
    put("PW_CLEANUP=1");
    put("[[ \"$(uname -s)\" == Linux && \"$(uname -m)\" == x86_64 ]] || die \"flashing needs a Linux x86_64 computer\"");
    put("[[ -s \"$PASS_FILE\" ]] || die \"password file $PASS_FILE is missing: start again from the Station\"");
    put("[[ -d \"$RFS/etc\" && -d \"$RFS/usr/bin\" ]] || die \"$RFS is not an extracted L4T rootfs\"");
    put("[[ -d \"$RFS/usr/lib/aarch64-linux-gnu/tegra\" ]] || die \"NVIDIA binaries not applied: run sudo ./apply_binaries.sh in $L4T\"");
    put("for f in flash.sh tools/kernel_flash/l4t_initrd_flash.sh tools/kernel_flash/flash_l4t_t234_nvme.xml \\");
    put("         bootloader/generic/cfg/flash_t234_qspi.xml tools/l4t_create_default_user.sh \"$BOARD_CONF.conf\"; do");
    put("  [[ -e \"$L4T/$f\" ]] || die \"missing $L4T/$f\"");
    put("done");
    put("# l4t_create_default_user.sh stops if it cannot find the licence text (location differs by release)");
    put("[[ -f \"$L4T/Tegra_Software_License_Agreement-Tegra-Linux.txt\" \\");
    put("   || -f \"$RFS/usr/share/doc/nvidia-tegra/Tegra_Software_License_Agreement-Tegra-Linux.txt\" \\");
    put("   || -f \"$RFS/usr/share/doc/nvidia-tegra/Tegra_Software_License_Agreement-Tegra-Linux.txt.gz\" ]] \\");
    put("  || die \"the Tegra licence text is missing from $L4T\"");
    put("# a rootfs extracted without root has no setuid sudo: the board would boot with no sudo");
    put("sudo_bin=\"$RFS/usr/bin/sudo\"");
    put("if [[ -e \"$sudo_bin\" ]]; then");
    put("  [[ \"$(stat -c %u \"$sudo_bin\")\" == 0 && -u \"$sudo_bin\" ]] \\");
    put("    || die \"$RFS was extracted without root (usr/bin/sudo not root-owned/setuid): re-extract with sudo tar xpf ... -C rootfs, then sudo ./apply_binaries.sh\"");
    put("fi");
    put("[[ \"$(stat -c %u \"$RFS/etc/passwd\")\" == 0 ]] || die \"$RFS/etc/passwd is not owned by root: re-extract the rootfs as root\"");
    put("missing=\"\"");
    put("for c in openssl awk sed stat df du chroot mount umount sshpass exportfs xmlstarlet zstd cpio lbzip2 sgdisk mkfs.vfat dtc python3; do");
    put("  command -v \"$c\" >/dev/null 2>&1 || missing=\"$missing $c\"");
    put("done");
    put("[[ -x /usr/bin/qemu-aarch64-static ]] || missing=\"$missing qemu-aarch64-static\"");
    put("[[ -z \"$missing\" ]] || die \"host tools missing:$missing -- run: sudo $L4T/tools/l4t_flash_prerequisites.sh (needs internet)\"");
    put("[[ -e /proc/sys/fs/binfmt_misc/qemu-aarch64 ]] || die \"aarch64 binfmt is not registered: sudo apt install qemu-user-static binfmt-support\"");
    put("rfs_kb=$(du -sxk \"$RFS\" | awk '{print $1}')");
    put("free_kb=$(df -Pk \"$L4T\" | awk 'NR==2{print $4}')");
    put("need_kb=$(( rfs_kb + 3 * 1024 * 1024 ))");
    put("(( free_kb >= need_kb )) || die \"not enough disk space next to $L4T: $(( free_kb / 1048576 )) GiB free, the flash images need about $(( need_kb / 1048576 )) GiB\"");
    put("ok \"L4T $L4T, config $BOARD_CONF, rootfs $(( rfs_kb / 1048576 )) GiB, $(( free_kb / 1048576 )) GiB free\"");
    put("echo \"  baking user=$U host=$HN ip=$IPCIDR iface=$IFACE gw=${GW:-none}\"");
    put("");

    // 2. ACLs
    put(&step_line(2));
    put("# A default ACL inherited by the rootfs makes sudo and sshd refuse to start on the board.");
    put("if command -v setfacl >/dev/null 2>&1; then");
    put("  setfacl -R -b \"$RFS\" 2>/dev/null || true");
    put("  ok \"ACLs stripped\"");
    put("else");
    put("  note \"setfacl not installed: ACLs not checked (apt install acl)\"");
    put("fi");
    put("");

    // 3. user + hostname + licence + password
    put(&step_line(3));
    put("# A host name left from an earlier bake must not stay in /etc/hosts.");
    put("if [[ -f \"$RFS/etc/hosts\" ]]; then sed -i '/^127\\.0\\.1\\.1[[:space:]]/d' \"$RFS/etc/hosts\"; fi");
    put("# No -p here: a password on the command line shows in ps, and the tool prints it. The tool");
    put("# sets a throw-away password; the real one is set from the password file just below.");
    put("\"$L4T/tools/l4t_create_default_user.sh\" -u \"$U\" -n \"$HN\" --accept-license 2>&1 \\");
    put("  | sed -E 's/(Password - )[^,]*/\\1(not shown)/'");
    put("grep -q \"^${U}:\" \"$RFS/etc/passwd\" || die \"user $U was not created\"");
    put("[[ \"$(cat \"$RFS/etc/hostname\")\" == \"$HN\" ]] || die \"host name was not written\"");
    put("# openssl reads the password on stdin; the hash reaches awk through the environment");
    put("BASIR_HASH=\"$(openssl passwd -6 -stdin < \"$PASS_FILE\")\"");
    put("rm -f \"$PASS_FILE\"");
    put("[[ \"$BASIR_HASH\" == '$6$'* ]] || die \"could not hash the password\"");
    put("BASIR_HASH=\"$BASIR_HASH\" awk -F: -v OFS=: -v u=\"$U\" '$1==u{$2=ENVIRON[\"BASIR_HASH\"]} {print}' \\");
    put("  \"$RFS/etc/shadow\" > \"$RFS/etc/shadow.basir-new\"");
    put("cat \"$RFS/etc/shadow.basir-new\" > \"$RFS/etc/shadow\"   # keeps the file's owner and mode");
    put("rm -f \"$RFS/etc/shadow.basir-new\"");
    put("unset BASIR_HASH");
    put("awk -F: -v u=\"$U\" '$1==u && $2 ~ /^\\$6\\$/ {f=1} END{exit !f}' \"$RFS/etc/shadow\" || die \"password was not set for $U\"");
    put("ok \"user '$U' created with the chosen password, host name '$HN', licence accepted\"");
    put("");

    // 4. oem-config
    put(&step_line(4));
    put("rm -f \"$RFS/etc/systemd/system/multi-user.target.wants/nv-oem-config.service\" \\");
    put("      \"$RFS/etc/systemd/system/multi-user.target.wants/nv-oem-config-gui.service\"");
    put("if [[ -L \"$RFS/etc/systemd/system/default.target\" ]] && readlink \"$RFS/etc/systemd/system/default.target\" | grep -q oem-config; then");
    put("  rm -f \"$RFS/etc/systemd/system/default.target\"");
    put("fi");
    put("ok \"oem-config units unlinked, default.target is not the wizard\"");
    put("");

    // 5. ssh
    put(&step_line(5));
    put("[[ -f \"$RFS/lib/systemd/system/ssh.service\" ]] || die \"openssh-server is not in the rootfs: no remote access\"");
    put("mkdir -p \"$RFS/etc/systemd/system/multi-user.target.wants\"");
    put("ln -sf /lib/systemd/system/ssh.service \"$RFS/etc/systemd/system/multi-user.target.wants/ssh.service\"");
    put("# host keys are generated on first boot, so every board gets its own");
    put("rm -f \"$RFS\"/etc/ssh/ssh_host_*");
    put("[[ -f \"$RFS/etc/ssh/sshd_config\" ]] || die \"$RFS/etc/ssh/sshd_config is missing\"");
    put("sed -i 's/^#\\?PasswordAuthentication.*/PasswordAuthentication yes/' \"$RFS/etc/ssh/sshd_config\"");
    put("# a drop-in sorts first and wins over any later 'PasswordAuthentication no' drop-in");
    put("mkdir -p \"$RFS/etc/ssh/sshd_config.d\"");
    put("echo 'PasswordAuthentication yes' > \"$RFS/etc/ssh/sshd_config.d/01-basir-password-auth.conf\"");
    put("chmod 644 \"$RFS/etc/ssh/sshd_config.d/01-basir-password-auth.conf\"");
    put("ok \"sshd enabled at boot, password auth on, host keys regenerate per board\"");
    put("");

    // 6. groups
    put(&step_line(6));
    put("added=\"\"");
    put("for g in dialout video i2c gpio plugdev; do");
    put("  grep -q \"^$g:\" \"$RFS/etc/group\" || continue");
    put("  if awk -F: -v g=\"$g\" '$1==g{print $4}' \"$RFS/etc/group\" | tr ',' '\\n' | grep -qx \"$U\"; then continue; fi");
    put("  sed -i \"/^$g:/ s/\\$/,$U/\" \"$RFS/etc/group\"");
    put("  sed -i \"/^$g:/ s/:,/:/\" \"$RFS/etc/group\"");
    put("  added=\"$added $g\"");
    put("done");
    put("ok \"'$U' in groups:${added:- (already present)}\"");
    put("");

    // 7. network
    put(&step_line(7));
    put("# A NetworkManager keyfile, not netplan: netplan's NM backend generated no keyfile on L4T 36.4");
    put("# and NM fell back to DHCP, which never completes on the isolated LAN.");
    put("NMC=\"$RFS/etc/NetworkManager/system-connections/basir-static.nmconnection\"");
    put("mkdir -p \"$(dirname \"$NMC\")\"");
    put("{");
    put("  echo \"[connection]\"");
    put("  echo \"id=basir-static\"");
    put("  echo \"type=ethernet\"");
    put("  echo \"interface-name=$IFACE\"");
    put("  echo \"autoconnect=true\"");
    put("  echo \"autoconnect-priority=100\"");
    put("  echo");
    put("  echo \"[ipv4]\"");
    put("  echo \"method=manual\"");
    put("  echo \"address1=$IPCIDR\"");
    put("  if [[ -n \"$GW\" ]]; then");
    put("    echo \"gateway=$GW\"");
    put("    echo \"dns=$DNS\"");
    put("  else");
    put("    echo \"never-default=true\"");
    put("  fi");
    put("  echo");
    put("  echo \"[ipv6]\"");
    put("  echo \"method=ignore\"");
    put("} > \"$NMC\"");
    put("chown 0:0 \"$NMC\"");
    put("chmod 600 \"$NMC\"   # NetworkManager ignores a keyfile others can read");
    put("rm -f \"$RFS/etc/netplan/01-network-manager-all.yaml\" \"$RFS/etc/netplan/99-basir-static.yaml\"");
    put("ok \"static IP $IPCIDR on $IFACE${GW:+ via $GW} (NetworkManager keyfile)\"");
    put("");

    // 8. audit
    put(&step_line(8));
    put("if command -v setfacl >/dev/null 2>&1; then setfacl -R -b \"$RFS\" 2>/dev/null || true; fi");
    put("fatal=0");
    put("for f in etc/sudo.conf etc/sudoers usr/libexec/sudo/sudoers.so; do");
    put("  p=\"$RFS/$f\"; [[ -e \"$p\" ]] || continue");
    put("  perm=$(stat -c '%a' \"$p\")");
    put("  if [[ \"${perm: -2:1}\" =~ [2367] || \"${perm: -1}\" =~ [2367] ]]; then");
    put("    echo \"  ERROR: $f is $perm (group/other writable): sudo would refuse to run\"; fatal=1");
    put("  fi");
    put("done");
    put("for k in \"$RFS\"/etc/ssh/ssh_host_*_key; do");
    put("  [[ -e \"$k\" ]] || continue");
    put("  perm=$(stat -c '%a' \"$k\")");
    put("  [[ \"$perm\" == 600 ]] || { echo \"  ERROR: $(basename \"$k\") is $perm: sshd would refuse to start\"; fatal=1; }");
    put("done");
    put("[[ $(stat -c '%a' \"$NMC\") == 600 ]] || { echo \"  ERROR: the network keyfile is not 600\"; fatal=1; }");
    put("[[ $fatal -eq 0 ]] || die \"permission audit failed: the board would boot unusable\"");
    put("ok \"permission audit passed (sudo, sshd and NetworkManager will accept their files)\"");
    put("");

    // 9. recovery device
    put(&step_line(9));
    put("find_rcm() {");
    put("  local d v p n=0");
    put("  for d in /sys/bus/usb/devices/*; do");
    put("    [[ -r \"$d/idVendor\" && -r \"$d/idProduct\" ]] || continue");
    put("    v=$(cat \"$d/idVendor\"); p=$(cat \"$d/idProduct\")");
    put("    [[ \"$v\" == 0955 ]] || continue");
    put("    for id in $RECOVERY_IDS; do [[ \"$p\" == \"$id\" ]] && n=$((n + 1)); done");
    put("  done");
    put("  echo \"$n\"");
    put("}");
    put("n=$(find_rcm)");
    put("if [[ \"$n\" == 0 ]]; then");
    put("  echo \"  Put the board in recovery mode: jumper REC (FC REC) to GND, connect the USB cable to this computer, then power on.\"");
    put("  for _ in $(seq 1 180); do sleep 1; n=$(find_rcm); [[ \"$n\" == 0 ]] || break; done");
    put("fi");
    put("[[ \"$n\" != 0 ]] || die \"no Orin Nano/NX in recovery mode found on USB after 3 minutes\"");
    put("[[ \"$n\" == 1 ]] || die \"$n boards are in recovery mode: connect only the one to flash\"");
    put("ok \"one Orin Nano/NX in recovery mode\"");
    put("");

    // 10. flash
    put(&step_line(10));
    put("cd \"$L4T\"");
    put(&format!("echo \"  {}\"", flash_command(i.board_conf, i.storage, i.overlay_present).replace('"', "\\\"")));
    put("if [[ -n \"$BOOT_ORDER_OVERLAY\" ]]; then export ADDITIONAL_DTB_OVERLAY_OPT=\"$BOOT_ORDER_OVERLAY\"; fi");
    put("# l4t_initrd_flash.sh exits 0 even when the flash failed (it ends with `echo` and `exit`):");
    put("# success is the line the board's flash initrd prints, `Flash is successful`.");
    put("FLASH_OUT=\"$HERE/basir-flash-$HN-initrd.out\"");
    put("set +e");
    put("./tools/kernel_flash/l4t_initrd_flash.sh --external-device \"$EXT_DEV\" \\");
    put("  -c tools/kernel_flash/flash_l4t_t234_nvme.xml \\");
    put("  -p \"-c bootloader/generic/cfg/flash_t234_qspi.xml\" \\");
    put("  --showlogs --network usb0 \"$BOARD_CONF\" internal 2>&1 | tee \"$FLASH_OUT\"");
    put("rc=${PIPESTATUS[0]}");
    put("set -e");
    put("grep -q 'Flash is successful' \"$FLASH_OUT\" || die \"l4t_initrd_flash.sh did not report 'Flash is successful' (exit $rc); its log is in $L4T/initrdlog\"");
    put("! grep -q 'Flash complete (WITH FAILURES)' \"$FLASH_OUT\" || die \"l4t_initrd_flash.sh reported failures\"");
    put("rm -f \"$FLASH_OUT\"");
    put("ok \"flashed $BOARD_CONF to $EXT_DEV\"");
    put("echo");
    put("echo \"  Remove the recovery jumper and power-cycle the board. It boots straight to SSH:\"");
    put("echo \"    ssh $U@${IPCIDR%%/*}\"");
    put("echo \"== done\"");
    s
}

// ------------------------------------------------------------------------------------------------
// Running it
// ------------------------------------------------------------------------------------------------

/// Write the script (0700) and the password file (0600) into `dir`; returns the script's path.
/// Run it as root; it deletes the password file as soon as it has hashed it, and on exit.
pub fn write_script(plan: &FlashPlan, dir: &Path) -> io::Result<PathBuf> {
    if plan.password.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the plan carries no password (it is never serialized): set it with FlashPlan::set_password",
        ));
    }
    std::fs::create_dir_all(dir)?;
    let script_path = dir.join(&plan.script_name);
    let pw_path = dir.join(&plan.password_file_name);
    write_private(&pw_path, plan.password.expose().as_bytes(), 0o600)?;
    if let Err(e) = write_private(&script_path, plan.script.as_bytes(), 0o700) {
        let _ = std::fs::remove_file(&pw_path);
        return Err(e);
    }
    Ok(script_path)
}

/// Replace `path` with a new file created with `mode` from the start (never briefly wider).
fn write_private(path: &Path, data: &[u8], mode: u32) -> io::Result<()> {
    use std::io::Write;
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(mode);
    }
    #[cfg(not(unix))]
    let _ = mode;
    let mut f = opts.open(path)?;
    f.write_all(data)?;
    f.sync_all()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}

/// A command line that opens a terminal running the script with sudo, so the operator sees the
/// output and can type the sudo password. `None` if no known terminal is installed (or not Linux).
pub fn terminal_command(script: &Path) -> Option<Vec<String>> {
    if !supported() {
        return None;
    }
    terminal_command_with(script, |name| find_in_path(name).is_some())
}

/// Same, with the "is this program installed" check injectable.
pub fn terminal_command_with(script: &Path, available: impl Fn(&str) -> bool) -> Option<Vec<String>> {
    let inner = format!(
        "sudo bash {}; echo; read -r -p \"Enter to close\" _",
        sh_quote(&script.to_string_lossy())
    );
    let candidates: [(&str, &[&str]); 4] = [
        ("gnome-terminal", &["--"]),
        ("x-terminal-emulator", &["-e"]),
        ("konsole", &["-e"]),
        ("xterm", &["-e"]),
    ];
    for (term, args) in candidates {
        if available(term) {
            let mut v = vec![term.to_string()];
            v.extend(args.iter().map(|s| s.to_string()));
            v.extend(["bash".to_string(), "-c".to_string(), inner.clone()]);
            return Some(v);
        }
    }
    None
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(name)).find(|p| p.is_file())
}

/// `== step 3/10: Create the user` -> `(3, 10, "Create the user")`.
pub fn parse_progress(line: &str) -> Option<(u32, u32, String)> {
    let rest = line.trim().strip_prefix("== step ")?;
    let (nm, label) = rest.split_once(':')?;
    let (n, m) = nm.trim().split_once('/')?;
    let n: u32 = n.trim().parse().ok()?;
    let m: u32 = m.trim().parse().ok()?;
    if n == 0 || m == 0 || n > m {
        return None;
    }
    Some((n, m, label.trim().to_string()))
}

/// The script's last line on success.
pub fn is_done_line(line: &str) -> bool {
    line.trim() == "== done"
}

/// The script's last line on failure: `== failed at step N/M: label (exit rc), log: path`.
pub fn is_failed_line(line: &str) -> bool {
    line.trim().starts_with("== failed")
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
            let p = std::env::temp_dir().join(format!(
                "station-flash-{tag}-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::SeqCst)
            ));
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

    fn put(p: &Path, content: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, content).unwrap();
    }

    const PW: &str = "Zq7!fjords-Kite";

    /// A fake Linux_for_Tegra with an applied rootfs. `camera` adds an IMX296 overlay.
    fn fake_l4t(root: &Path, camera: bool) -> PathBuf {
        let l = root.join("Linux_for_Tegra");
        for f in REQUIRED_FILES {
            put(&l.join(f), "#!/bin/bash\n");
        }
        put(&l.join("bootloader/BootOrderNvme.dtbo"), "x");
        put(&l.join("kernel/dtb/BootOrderNvme.dtbo"), "x");
        put(&l.join("kernel/dtb/BootOrderSD.dtbo"), "x");
        put(&l.join("kernel/dtb/tegra234-p3767-camera-p3768-imx219-A.dtbo"), "\0\0imx219\0");
        put(&l.join("kernel/kernel_oot_modules.tbz2.list"), "usr/lib/modules/5.15/updates/drivers/media/i2c/nv_imx477.ko\n");
        put(&l.join("jetson-orin-nano-devkit-super.conf"), "source \"${LDK_DIR}/p3768-0000-p3767-0000-super.conf\"\n");
        put(&l.join("jetson-orin-nano-devkit-super-nvme.conf"), "x\n");
        put(&l.join("jetson-orin-nano-devkit-super-qspi.conf"), "x\n");
        put(&l.join("p3768-0000-p3767-0000-super.conf"), "x\n");
        put(&l.join("jetson-agx-orin-devkit.conf"), "source p3701.conf.common\n");
        put(&l.join("p3737-0000-p3701-0000-as-p3767-0000.conf"), "x\n");
        put(&l.join("p3767.conf.common"), "x\n");
        put(&l.join("leetop-alp-606-orin-nano.conf"), "source \"${LDK_DIR}/p3767.conf.common\"\n");
        put(&l.join("nv_tegra/bsp_version"), "# c\nBSP_BRANCH=36\nBSP_MAJOR=4\nBSP_MINOR=3\nBSP_VERSION=x\n");
        put(&l.join("rootfs/etc/os-release"), "NAME=Ubuntu\n");
        put(&l.join("rootfs/etc/passwd"), "root:x:0:0:root:/root:/bin/bash\nnobody:x:65534:65534::/:/usr/sbin/nologin\n");
        std::fs::create_dir_all(l.join("rootfs/usr/bin")).unwrap();
        std::fs::create_dir_all(l.join("rootfs/usr/lib/aarch64-linux-gnu/tegra")).unwrap();
        put(
            &l.join("rootfs/etc/nv_tegra_release"),
            "# R36 (release), REVISION: 4.3, GCID: 38968081, BOARD: generic, EABI: aarch64, DATE: Wed Jan  8 2025\n",
        );
        if camera {
            put(&l.join("kernel/dtb/tegra234-p3767-camera-leetop.dtbo"), "\0\0sony,IMX296\0");
        }
        l
    }

    fn inspect_ok(l: &Path) -> L4tDir {
        let mut d = inspect_l4t(l).expect("fake tree is an L4T");
        // the fake tree is owned by the test user; pretend it was extracted as root
        d.rootfs_ownership_ok = Some(true);
        d
    }

    fn req(l: &Path, storage: Storage) -> FlashRequest {
        FlashRequest {
            l4t_dir: l.to_path_buf(),
            board_conf: "jetson-orin-nano-devkit-super".into(),
            storage,
            user: "vns".into(),
            password: Secret::new(PW),
            hostname: "vns-09".into(),
            ip_cidr: "10.0.0.9/24".into(),
            gateway: None,
            dns: None,
            iface: DEFAULT_IFACE.into(),
        }
    }

    fn codes(p: &FlashPlan) -> Vec<&str> {
        p.warnings.iter().map(|w| w.code.as_str()).collect()
    }

    #[test]
    fn flash_supported_matches_host() {
        assert_eq!(supported(), cfg!(all(target_os = "linux", target_arch = "x86_64")));
        assert!(script_needs_root());
    }

    #[test]
    fn flash_recovery_devices_from_fake_sysfs() {
        let t = TempDir::new("sysfs");
        let s = &t.0;
        let dev = |name: &str, vid: &str, pid: &str| {
            put(&s.join(name).join("idVendor"), &format!("{vid}\n"));
            put(&s.join(name).join("idProduct"), &format!("{pid}\n"));
            put(&s.join(name).join("busnum"), "3\n");
            put(&s.join(name).join("devnum"), "12\n");
        };
        dev("3-7", "0955", "7523");
        put(&s.join("3-7/serial"), "1423125010459\n");
        dev("3-8", "0955", "7023"); // AGX Orin
        dev("3-9", "0955", "7020"); // NVIDIA, not a recovery id
        dev("1-2", "046d", "c52b"); // a mouse
        // an interface entry (really `3-7:1.0`; no colon here, TMPDIR may be on NTFS) has no ids
        std::fs::create_dir_all(s.join("3-7_1.0")).unwrap();
        let v = find_recovery_devices_in(s);
        assert_eq!(v.len(), 2, "{v:?}");
        assert_eq!(v[0].bus_path, "3-7");
        assert_eq!(v[0].product_id, "7523");
        assert!(v[0].orin_nano_family);
        assert!(v[0].model.contains("Orin Nano 8GB"));
        assert_eq!(v[0].busnum, Some(3));
        assert_eq!(v[0].devnum, Some(12));
        assert_eq!(v[0].serial.as_deref(), Some("1423125010459"));
        assert_eq!(v[1].product_id, "7023");
        assert!(!v[1].orin_nano_family);
        assert!(find_recovery_devices_in(&s.join("absent")).is_empty());
    }

    #[test]
    fn flash_release_parsing() {
        assert_eq!(
            parse_nv_tegra_release("# R36 (release), REVISION: 4.3, GCID: 1, BOARD: generic\n").as_deref(),
            Some("36.4.3")
        );
        assert_eq!(parse_nv_tegra_release("# R36 (release), REVISION: 5.0, GCID: 1").as_deref(), Some("36.5.0"));
        assert_eq!(parse_nv_tegra_release("garbage"), None);
        assert_eq!(
            parse_bsp_version("BSP_BRANCH=36\nBSP_MAJOR=5\nBSP_MINOR=0\nBSP_VERSION=\"x\"").as_deref(),
            Some("36.5.0")
        );
        assert_eq!(parse_bsp_version("BSP_BRANCH=36\n"), None);
    }

    #[test]
    fn flash_inspect_fake_l4t() {
        let t = TempDir::new("inspect");
        let l = fake_l4t(&t.0, false);
        let d = inspect_l4t(&l).unwrap();
        assert_eq!(d.release.as_deref(), Some("36.4.3"));
        assert!(d.rootfs_populated && d.binaries_applied);
        assert!(d.missing_files.is_empty(), "{:?}", d.missing_files);
        assert!(!d.camera_driver, "{:?}", d.camera_driver_evidence);
        assert!(d.board_confs.contains(&"jetson-orin-nano-devkit-super".to_string()));
        assert!(d.board_confs.contains(&"p3768-0000-p3767-0000-super".to_string()));
        assert!(d.board_confs.contains(&"leetop-alp-606-orin-nano".to_string()));
        assert_eq!(d.vendor_confs, vec!["leetop-alp-606-orin-nano".to_string()]);
        assert!(!d.board_confs.iter().any(|c| c.starts_with("jetson-agx") || c.starts_with("p3737")));
        assert!(d.existing_users.is_empty());
        // the test user owns the fake rootfs, so it is not root-extracted (unless tests run as root)
        #[cfg(unix)]
        if std::env::var("USER").map(|u| u != "root").unwrap_or(true) {
            assert_eq!(d.rootfs_ownership_ok, Some(false));
        }

        let t2 = TempDir::new("inspect-cam");
        let l2 = fake_l4t(&t2.0, true);
        let d2 = inspect_l4t(&l2).unwrap();
        assert!(d2.camera_driver);
        assert!(d2.camera_driver_evidence.unwrap().contains("leetop"));

        // a driver module in the rootfs counts too
        let t3 = TempDir::new("inspect-ko");
        let l3 = fake_l4t(&t3.0, false);
        put(&l3.join("rootfs/usr/lib/modules/5.15.148-tegra/updates/drivers/media/i2c/nv_imx296.ko"), "x");
        assert!(inspect_l4t(&l3).unwrap().camera_driver);

        // not an L4T
        assert!(inspect_l4t(&t.0).is_none());
        // found through `extra`, both as the folder and as its parent, once
        let found = find_l4t_dirs(&[t.0.clone(), l.clone()]);
        assert_eq!(found.iter().filter(|d| d.path.starts_with(&t.0)).count(), 1);
    }

    #[test]
    fn flash_plan_nvme_script_and_command() {
        let t = TempDir::new("nvme");
        let l = fake_l4t(&t.0, false);
        let d = inspect_ok(&l);
        let p = plan(&req(&l, Storage::Nvme), &d).expect("valid");
        assert!(codes(&p).contains(&"no_camera_driver"));
        assert!(!codes(&p).contains(&"l4t_not_36_4"));
        assert!(!codes(&p).contains(&"password_weak"));
        assert_eq!(p.ip, "10.0.0.9");
        assert_eq!(p.external_device, "nvme0n1p1");
        assert_eq!(
            p.flash_command,
            "ADDITIONAL_DTB_OVERLAY_OPT=BootOrderNvme.dtbo ./tools/kernel_flash/l4t_initrd_flash.sh --external-device nvme0n1p1 -c tools/kernel_flash/flash_l4t_t234_nvme.xml -p \"-c bootloader/generic/cfg/flash_t234_qspi.xml\" --showlogs --network usb0 jetson-orin-nano-devkit-super internal"
        );
        let s = &p.script;
        assert!(s.starts_with("#!/usr/bin/env bash\n"));
        assert!(s.contains("set -euo pipefail"));
        assert!(s.contains("EXT_DEV='nvme0n1p1'"));
        assert!(s.contains("BOARD_CONF='jetson-orin-nano-devkit-super'"));
        assert!(s.contains("./tools/kernel_flash/l4t_initrd_flash.sh --external-device \"$EXT_DEV\""));
        assert!(s.contains("-p \"-c bootloader/generic/cfg/flash_t234_qspi.xml\""));
        assert!(s.contains("--showlogs --network usb0 \"$BOARD_CONF\" internal"));
        assert!(s.contains("l4t_create_default_user.sh\" -u \"$U\" -n \"$HN\" --accept-license"));
        assert!(s.contains("interface-name=$IFACE"));
        assert!(s.contains("IFACE='enP8p1s0'"));
        assert!(s.contains("chmod 600 \"$NMC\""));
        assert!(s.contains("never-default=true"));
        assert!(s.contains("nv-oem-config.service"));
        assert!(s.contains("dialout video i2c gpio plugdev"));
        assert!(s.contains("rm -f \"$RFS\"/etc/ssh/ssh_host_*"));
        assert!(s.trim_end().ends_with("echo \"== done\""));
        assert!(!s.contains(PW), "the password must never be in the script");
        assert!(!format!("{p:?}").contains(PW), "nor in Debug output");
        assert!(!serde_json::to_string(&p).unwrap().contains(PW), "nor in the serialized plan");
        // every step marker is in the script, numbered 1..=M
        assert_eq!(p.steps.len(), STEP_LABELS.len());
        for (k, label) in p.steps.iter().enumerate() {
            assert!(s.contains(&format!("step {} {}", k + 1, sh_quote(label))), "missing step {}", k + 1);
        }
    }

    #[test]
    fn flash_plan_sd_and_usb_commands() {
        let t = TempDir::new("sd");
        let l = fake_l4t(&t.0, true);
        let d = inspect_ok(&l);
        let p = plan(&req(&l, Storage::Sd), &d).unwrap();
        assert!(!codes(&p).contains(&"no_camera_driver"));
        assert!(p.script.contains("EXT_DEV='mmcblk0p1'"));
        assert!(p.script.contains("BOOT_ORDER_OVERLAY='BootOrderSD.dtbo'"));
        assert!(p.flash_command.starts_with("ADDITIONAL_DTB_OVERLAY_OPT=BootOrderSD.dtbo "));
        assert!(p.flash_command.contains("--external-device mmcblk0p1"));

        // the fake kit has no BootOrderUsb.dtbo: the command goes without the overlay
        let p = plan(&req(&l, Storage::Usb), &d).unwrap();
        assert!(p.script.contains("EXT_DEV='sda1'"));
        assert!(p.script.contains("BOOT_ORDER_OVERLAY=''"));
        assert!(p.flash_command.starts_with("./tools/kernel_flash/l4t_initrd_flash.sh --external-device sda1 "));
    }

    #[test]
    fn flash_plan_validation_errors() {
        let t = TempDir::new("val");
        let l = fake_l4t(&t.0, false);
        let d = inspect_ok(&l);
        let bad = |f: &dyn Fn(&mut FlashRequest)| {
            let mut r = req(&l, Storage::Nvme);
            f(&mut r);
            plan(&r, &d).expect_err("should be rejected")
        };
        assert!(bad(&|r| r.hostname = "-vns".into()).contains("host name"));
        assert!(bad(&|r| r.hostname = "vns_05".into()).contains("host name"));
        assert!(bad(&|r| r.hostname = "a".repeat(64)).contains("host name"));
        assert!(bad(&|r| r.user = "Vns".into()).contains("user name"));
        assert!(bad(&|r| r.user = "root".into()).contains("system account"));
        assert!(bad(&|r| r.user = "9vns".into()).contains("user name"));
        assert!(bad(&|r| r.ip_cidr = "10.0.0.9".into()).contains("prefix"));
        assert!(bad(&|r| r.ip_cidr = "10.0.0.300/24".into()).contains("IPv4"));
        assert!(bad(&|r| r.ip_cidr = "10.0.0.0/24".into()).contains("network address"));
        assert!(bad(&|r| r.ip_cidr = "10.0.0.255/24".into()).contains("broadcast"));
        assert!(bad(&|r| r.gateway = Some("10.0.1.1".into())).contains("not on the board's subnet"));
        assert!(bad(&|r| r.gateway = Some("10.0.0.9".into())).contains("own address"));
        assert!(bad(&|r| r.password = Secret::new("")).contains("password is empty"));
        assert!(bad(&|r| r.password = Secret::new("ab\ncd")).contains("line break"));
        assert!(bad(&|r| r.iface = "en p8".into()).contains("interface"));
        assert!(bad(&|r| r.board_conf = "jetson-orin-nano-devkit-foo".into()).contains("not in"));
        assert!(bad(&|r| r.board_conf = "../evil".into()).contains("not a valid config"));
        assert!(bad(&|r| r.board_conf = "jetson-orin-nano-devkit-super-qspi".into()).contains("QSPI"));
        let e = bad(&|r| {
            r.board_conf = "jetson-orin-nano-devkit-super-nvme".into();
            r.storage = Storage::Sd;
        });
        assert!(e.contains("NVMe config"));
        // several problems are all reported
        let e = bad(&|r| {
            r.user = "".into();
            r.hostname = "".into();
        });
        assert_eq!(e.lines().count(), 2, "{e}");

        // the kit itself
        let mut d2 = d.clone();
        d2.binaries_applied = false;
        assert!(plan(&req(&l, Storage::Nvme), &d2).unwrap_err().contains("apply_binaries"));
        let mut d3 = d.clone();
        d3.rootfs_populated = false;
        assert!(plan(&req(&l, Storage::Nvme), &d3).unwrap_err().contains("rootfs"));
        let mut d4 = d.clone();
        d4.rootfs_ownership_ok = Some(false);
        assert!(plan(&req(&l, Storage::Nvme), &d4).unwrap_err().contains("without root"));
        let mut d5 = d.clone();
        d5.missing_files = vec!["tools/l4t_create_default_user.sh".into()];
        assert!(plan(&req(&l, Storage::Nvme), &d5).unwrap_err().contains("missing"));
        let mut r = req(&l, Storage::Nvme);
        r.l4t_dir = t.0.join("other");
        assert!(plan(&r, &d).unwrap_err().contains("inspected folder"));

        // a gateway on the subnet is fine and gives a default route + DNS
        let mut r = req(&l, Storage::Nvme);
        r.gateway = Some("10.0.0.1".into());
        let p = plan(&r, &d).unwrap();
        assert!(p.script.contains("GW='10.0.0.1'"));
        assert!(p.script.contains("DNS='8.8.8.8'"));
        assert!(!codes(&p).contains(&"no_gateway"));
    }

    #[test]
    fn flash_plan_warnings() {
        let t = TempDir::new("warn");
        let l = fake_l4t(&t.0, false);
        let mut d = inspect_ok(&l);
        d.release = Some("36.5.0".into());
        d.existing_users = vec!["vns".into(), "raman".into()];
        let mut r = req(&l, Storage::Nvme);
        r.password = Secret::new("nvidia");
        r.iface = "eth0".into();
        let p = plan(&r, &d).unwrap();
        let c = codes(&p);
        for code in ["l4t_not_36_4", "password_weak", "no_camera_driver", "rootfs_has_other_users", "iface_not_default", "no_gateway"] {
            assert!(c.contains(&code), "{code} missing from {c:?}");
        }
        let other = p.warnings.iter().find(|w| w.code == "rootfs_has_other_users").unwrap();
        assert!(other.message.contains("raman") && !other.message.contains("vns,"));
        assert!(!p.script.contains("'nvidia'"));
        d.release = None;
        assert!(codes(&plan(&r, &d).unwrap()).contains(&"l4t_release_unknown"));
        assert!(password_weakness("vns", "vns-09", "vns").is_some());
        assert!(password_weakness("vns", "vns-09", "abcdefgh").is_some());
        assert!(password_weakness("vns", "vns-09", PW).is_none());
    }

    // flashing runs on Linux only
    #[cfg(unix)]
    #[test]
    fn flash_script_quoting_survives_odd_paths() {
        let t = TempDir::new("quote");
        let odd = t.0.join("it's a dir");
        let l = fake_l4t(&odd, false);
        let d = inspect_ok(&l);
        let p = plan(&req(&l, Storage::Nvme), &d).unwrap();
        assert!(p.script.contains(&format!("L4T={}", sh_quote(&l.to_string_lossy()))));
        assert!(p.script.contains("it'\\''s a dir"));
        bash_syntax_ok(&p.script);
    }

    fn bash_syntax_ok(script: &str) {
        let Ok(out) = std::process::Command::new("bash").arg("-n").arg("-c").arg(script).output() else {
            eprintln!("bash not available: syntax check skipped");
            return;
        };
        assert!(out.status.success(), "bash -n rejected the script: {}", String::from_utf8_lossy(&out.stderr));
    }

    // flashing runs on Linux only
    #[cfg(unix)]
    #[test]
    fn flash_script_passes_bash_n_for_every_storage() {
        let t = TempDir::new("bashn");
        let l = fake_l4t(&t.0, false);
        let d = inspect_ok(&l);
        for st in [Storage::Nvme, Storage::Sd, Storage::Usb] {
            let mut r = req(&l, st);
            r.gateway = Some("10.0.0.1".into());
            bash_syntax_ok(&plan(&r, &d).unwrap().script);
            bash_syntax_ok(&plan(&req(&l, st), &d).unwrap().script);
        }
    }

    #[cfg(unix)]
    #[test]
    fn flash_write_script_modes_and_password_file() {
        use std::os::unix::fs::PermissionsExt;
        let t = TempDir::new("write");
        let l = fake_l4t(&t.0, false);
        let d = inspect_ok(&l);
        let p = plan(&req(&l, Storage::Nvme), &d).unwrap();
        let out = t.0.join("out");
        let sp = write_script(&p, &out).unwrap();
        assert_eq!(sp, out.join("basir-flash-vns-09.sh"));
        assert_eq!(std::fs::metadata(&sp).unwrap().permissions().mode() & 0o777, 0o700);
        let pw = out.join(&p.password_file_name);
        assert_eq!(std::fs::metadata(&pw).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read_to_string(&pw).unwrap(), PW);
        assert!(!std::fs::read_to_string(&sp).unwrap().contains(PW));
        // rewriting replaces both
        write_script(&p, &out).unwrap();
        // a plan that came back through serde has no password and is refused until it is set
        let mut back: FlashPlan = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert!(!back.has_password());
        assert!(write_script(&back, &out).is_err());
        back.set_password(Secret::new(PW));
        assert!(write_script(&back, &out).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn flash_script_preflight_refuses_without_root_and_keeps_password() {
        // Runs only the generated script's opening checks as an ordinary user: it must stop at
        // step 1 (not root) without touching the rootfs, and must not delete the password file.
        if std::env::var("USER").map(|u| u == "root").unwrap_or(false) {
            return;
        }
        let t = TempDir::new("noroot");
        let l = fake_l4t(&t.0, false);
        let d = inspect_ok(&l);
        let p = plan(&req(&l, Storage::Nvme), &d).unwrap();
        let out = t.0.join("out");
        let sp = write_script(&p, &out).unwrap();
        let Ok(o) = std::process::Command::new("bash").arg(&sp).output() else { return };
        let text = String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr);
        assert!(!o.status.success());
        assert!(text.contains("== step 1/10: Check this computer"), "{text}");
        assert!(text.contains("must run as root"), "{text}");
        assert!(text.contains("== failed at step 1/10"), "{text}");
        assert!(!text.contains(PW));
        assert!(out.join(&p.password_file_name).exists(), "a non-root run must not delete the password file");
        assert!(!l.join("rootfs/etc/hostname").exists(), "nothing baked");
        let progress: Vec<_> = text.lines().filter_map(parse_progress).collect();
        assert_eq!(progress, vec![(1, 10, "Check this computer and the L4T folder".to_string())]);
    }

    #[test]
    fn flash_terminal_command_choice() {
        let s = Path::new("/tmp/x y/basir-flash-vns-09.sh");
        let v = terminal_command_with(s, |n| n == "konsole" || n == "xterm").unwrap();
        assert_eq!(v[0], "konsole");
        assert_eq!(v[1], "-e");
        assert_eq!(v[2..4], ["bash".to_string(), "-c".to_string()]);
        assert!(v[4].starts_with("sudo bash '/tmp/x y/basir-flash-vns-09.sh'; "));
        assert!(v[4].contains("read -r -p \"Enter to close\""));
        let g = terminal_command_with(s, |_| true).unwrap();
        assert_eq!(&g[..2], ["gnome-terminal".to_string(), "--".to_string()]);
        assert!(terminal_command_with(s, |_| false).is_none());
    }

    #[test]
    fn flash_parse_progress_lines() {
        assert_eq!(parse_progress("== step 3/10: Create the user"), Some((3, 10, "Create the user".into())));
        assert_eq!(parse_progress("  == step 10/10: Flash the board  \r"), Some((10, 10, "Flash the board".into())));
        assert_eq!(parse_progress("== step 0/10: x"), None);
        assert_eq!(parse_progress("== step 11/10: x"), None);
        assert_eq!(parse_progress("== step a/10: x"), None);
        assert_eq!(parse_progress("step 3/10: x"), None);
        assert_eq!(parse_progress("== done"), None);
        assert!(is_done_line("== done\n"));
        assert!(is_failed_line("== failed at step 2/10: Strip ACLs (exit 1), log: /x"));
    }

    #[test]
    fn flash_serde_shapes() {
        let r: FlashRequest = serde_json::from_str(
            r#"{"l4t_dir":"/x/Linux_for_Tegra","board_conf":"jetson-orin-nano-devkit-super","storage":"sd",
                "user":"vns","password":"pw-123456","hostname":"vns-09","ip_cidr":"10.0.0.9/24"}"#,
        )
        .unwrap();
        assert_eq!(r.storage, Storage::Sd);
        assert_eq!(r.iface, DEFAULT_IFACE);
        assert_eq!(r.password.expose(), "pw-123456");
        let back = serde_json::to_string(&r).unwrap();
        assert!(!back.contains("pw-123456") && !back.contains("password"));
        assert!(!format!("{r:?}").contains("pw-123456"));
        assert_eq!(serde_json::to_string(&Storage::Nvme).unwrap(), "\"nvme\"");
    }

    /// Read-only look at the real kits on the development PC; skipped where they are absent.
    #[test]
    fn flash_real_l4t_kits_read_only() {
        for k in KNOWN_L4T_DIRS {
            let p = Path::new(k);
            if !p.is_dir() {
                eprintln!("skip: {k} absent");
                continue;
            }
            let found = find_l4t_dirs(&[]);
            let d = found.iter().find(|d| d.path == p).expect("a known kit is recognised");
            eprintln!(
                "{k}\n  release={:?} rootfs_populated={} binaries_applied={} rootfs_ownership_ok={:?}\n  camera_driver={} ({:?})\n  missing={:?} world_writable={:?} users={:?}\n  confs={:?}\n  vendor_confs={:?}",
                d.release,
                d.rootfs_populated,
                d.binaries_applied,
                d.rootfs_ownership_ok,
                d.camera_driver,
                d.camera_driver_evidence,
                d.missing_files,
                d.world_writable_scripts,
                d.existing_users,
                d.board_confs,
                d.vendor_confs
            );
            assert!(d.release.as_deref().is_some_and(|r| r.starts_with("36.")));
            assert!(d.board_confs.iter().any(|c| c == "jetson-orin-nano-devkit-super"));
            // a plan against it (validation only, nothing is written)
            let mut r = FlashRequest {
                l4t_dir: p.to_path_buf(),
                board_conf: "jetson-orin-nano-devkit-super".into(),
                storage: Storage::Nvme,
                user: "vns".into(),
                password: Secret::new(PW),
                hostname: "vns-09".into(),
                ip_cidr: "10.0.0.9/24".into(),
                gateway: None,
                dns: None,
                iface: DEFAULT_IFACE.into(),
            };
            match plan(&r, d) {
                Ok(pl) => eprintln!("  plan ok, warnings: {:?}", codes(&pl)),
                Err(e) => eprintln!("  plan refused:\n    {}", e.replace('\n', "\n    ")),
            }
            r.storage = Storage::Sd;
            let mut d2 = d.clone();
            d2.rootfs_ownership_ok = Some(true);
            let pl = plan(&r, &d2).expect("valid apart from ownership");
            eprintln!("  SD command: {}", pl.flash_command);
            bash_syntax_ok(&pl.script);
        }
    }
}
