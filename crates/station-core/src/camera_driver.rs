//! Installing the IMX296 camera driver on a board flashed with stock L4T 36.4.x: a loadable
//! kernel module and a device-tree overlay for the carrier's CSI connector, no kernel rebuild, no
//! reflash (`assets/imx296/README.md`).
//!
//! The plan, as the driver's own INSTALL.md says: the module into
//! `/lib/modules/<kernel>/extra/` (and over any copy under `updates/`, which modprobe prefers),
//! `depmod -a`, `/etc/modules-load.d/imx296.conf`, the overlay into `/boot/`, and a new extlinux
//! entry — a copy of the default one with `OVERLAYS` — made the default, so the original entry stays
//! as the fallback. Then a reboot. Files already in place byte for byte are not written again.
//!
//! What the board holds now comes from `probe/basir_boot_facts.py` (read-only), run just before
//! planning.

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::actions::{line_diff, Action, Note, Plan, Step};
use crate::error::{Error, Result};
use crate::kit::Carrier;
use crate::model::ProbeReport;

pub const FACTS_SCRIPT: &str = include_str!("../../../probe/basir_boot_facts.py");

/// The kernel the prebuilt module was built for (its vermagic).
pub const KERNEL: &str = "5.15.148-tegra";

pub const MODULE: &[u8] = include_bytes!("../assets/imx296/nv_imx296.ko");
pub const MODULE_MD5: &str = "bae89d4d9bfcdc9e09330a7f3dab5bbc";
const DTBO_A603: &[u8] = include_bytes!("../assets/imx296/tegra234-camera-imx296-a603-portA-pol0.dtbo");
const DTBO_DEVKIT: &[u8] = include_bytes!("../assets/imx296/tegra234-camera-imx296-devkit.dtbo");

/// The extlinux entry the station adds.
pub const ENTRY_LABEL: &str = "basir-camera";
const MODULES_LOAD: &str = "/etc/modules-load.d/imx296.conf";
const EXTLINUX: &str = "/boot/extlinux/extlinux.conf";

/// The overlay for a carrier: (file name, bytes).
pub fn overlay_for(carrier: Carrier) -> (&'static str, &'static [u8]) {
    let name = carrier.info().camera_dtbo;
    let bytes = if name.contains("a603") { DTBO_A603 } else { DTBO_DEVKIT };
    (name, bytes)
}

fn md5_hex(b: &[u8]) -> String {
    format!("{:x}", md5::compute(b))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FileFact {
    pub path: String,
    pub exists: bool,
    pub text: Option<String>,
    pub md5: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PathMd5 {
    pub path: String,
    pub md5: Option<String>,
}

/// What `basir_boot_facts.py` reports.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BootFacts {
    pub kernel: String,
    pub extlinux: FileFact,
    pub dtbs: Vec<String>,
    pub dts_filename: Option<String>,
    pub module_copies: Vec<PathMd5>,
    pub module_dir_exists: bool,
    pub modules_load: FileFact,
    pub boot_overlays: Vec<PathMd5>,
    pub loaded: bool,
}

// ------------------------------------------------------------------------------------------------
// extlinux.conf
// ------------------------------------------------------------------------------------------------

struct Block {
    label: String,
    start: usize,
    end: usize,
}

fn blocks(lines: &[&str]) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let t = l.trim_start();
        if let Some(rest) = t.strip_prefix("LABEL ").or_else(|| t.strip_prefix("LABEL\t")) {
            if let Some(b) = out.last_mut() {
                b.end = i;
            }
            out.push(Block { label: rest.trim().to_string(), start: i, end: lines.len() });
        }
    }
    // comments and blank lines after an entry's last key belong to the file, not to the entry
    for b in &mut out {
        while b.end > b.start + 1 && (lines[b.end - 1].trim().is_empty() || lines[b.end - 1].trim_start().starts_with('#')) {
            b.end -= 1;
        }
    }
    out
}

fn key_of(l: &str) -> Option<(&str, &str)> {
    let t = l.trim_start();
    let (k, v) = t.split_once(|c: char| c.is_whitespace())?;
    Some((k, v.trim()))
}

/// The default entry's label (`DEFAULT x`), else the first entry's.
pub fn default_label(text: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    lines
        .iter()
        .find_map(|l| key_of(l).filter(|(k, _)| k.eq_ignore_ascii_case("DEFAULT")).map(|(_, v)| v.to_string()))
        .or_else(|| blocks(&lines).first().map(|b| b.label.clone()))
}

/// The device tree to name in the new entry when the default one has no `FDT` line: the one the
/// board booted with (`/proc/device-tree/nvidia,dtsfilename`), else the only one in /boot/dtb.
pub fn pick_fdt(f: &BootFacts) -> Option<String> {
    if let Some(dts) = &f.dts_filename {
        let stem = dts.rsplit('/').next().unwrap_or(dts).trim_end_matches(".dts");
        if let Some(d) = f.dtbs.iter().find(|d| d.trim_end_matches(".dtb").ends_with(stem)) {
            return Some(format!("/boot/dtb/{d}"));
        }
    }
    let kernel_dtbs: Vec<&String> = f.dtbs.iter().filter(|d| d.starts_with("kernel_")).collect();
    match (kernel_dtbs.len(), f.dtbs.len()) {
        (1, _) => Some(format!("/boot/dtb/{}", kernel_dtbs[0])),
        (0, 1) => Some(format!("/boot/dtb/{}", f.dtbs[0])),
        _ => None,
    }
}

/// extlinux.conf with an entry that boots the default entry's kernel with `overlay`, made the
/// default. `None` when the default entry already loads it. The original entries are not touched.
pub fn add_overlay_entry(text: &str, overlay: &str, fdt_fallback: Option<&str>) -> std::result::Result<Option<String>, String> {
    let lines: Vec<&str> = text.lines().collect();
    let bl = blocks(&lines);
    if bl.is_empty() {
        return Err("extlinux.conf has no LABEL entry".into());
    }
    let def = default_label(text).unwrap_or_default();
    let has_overlay = |b: &Block| {
        lines[b.start..b.end].iter().any(|l| key_of(l).is_some_and(|(k, v)| k == "OVERLAYS" && v.split([',', ' ']).any(|o| o == overlay)))
    };
    if let Some(b) = bl.iter().find(|b| b.label == def) {
        if has_overlay(b) {
            return Ok(None);
        }
    }
    // the entry to copy: the default one, unless that is an earlier station entry (then its base)
    let base = bl
        .iter()
        .find(|b| b.label == def && b.label != ENTRY_LABEL)
        .or_else(|| bl.iter().find(|b| b.label == "primary"))
        .or_else(|| bl.iter().find(|b| b.label != ENTRY_LABEL))
        .ok_or("extlinux.conf has no entry to copy")?;
    let body: Vec<&str> = lines[base.start + 1..base.end].iter().copied().collect();
    let indent = body
        .iter()
        .find(|l| !l.trim().is_empty() && key_of(l).is_some())
        .map(|l| &l[..l.len() - l.trim_start().len()])
        .unwrap_or("      ");
    let mut entry: Vec<String> = vec![format!("LABEL {ENTRY_LABEL}")];
    let mut has_fdt = false;
    let mut overlays: Vec<String> = Vec::new();
    for l in &body {
        if l.trim().is_empty() || l.trim_start().starts_with('#') {
            continue;
        }
        match key_of(l) {
            Some(("MENU", v)) if v.starts_with("LABEL") => entry.push(format!("{indent}MENU LABEL BASIR: {} + IMX296 camera", base.label)),
            Some(("OVERLAYS", v)) => overlays.extend(v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty())),
            Some(("FDT", _)) => {
                has_fdt = true;
                entry.push(l.to_string());
            }
            _ => entry.push(l.to_string()),
        }
    }
    if !entry.iter().any(|l| l.trim_start().starts_with("MENU LABEL")) {
        entry.insert(1, format!("{indent}MENU LABEL BASIR: {} + IMX296 camera", base.label));
    }
    if !has_fdt {
        let fdt = fdt_fallback.ok_or("the default extlinux entry names no FDT and the board's device tree could not be found in /boot/dtb")?;
        let at = entry.iter().position(|l| key_of(l).is_some_and(|(k, _)| k == "LINUX")).map(|i| i + 1).unwrap_or(entry.len());
        entry.insert(at, format!("{indent}FDT {fdt}"));
    }
    overlays.retain(|o| o != overlay);
    overlays.push(overlay.to_string());
    entry.push(format!("{indent}OVERLAYS {}", overlays.join(",")));

    // rebuild: DEFAULT -> the new entry, an older station entry replaced, the new one after its base
    let mut out: Vec<String> = Vec::new();
    let mut default_set = false;
    let old_entry = bl.iter().find(|b| b.label == ENTRY_LABEL);
    let mut i = 0;
    while i < lines.len() {
        if let Some(o) = old_entry {
            if i == o.start {
                i = o.end;
                continue;
            }
        }
        let l = lines[i];
        if !default_set && key_of(l).is_some_and(|(k, _)| k.eq_ignore_ascii_case("DEFAULT")) {
            out.push(format!("DEFAULT {ENTRY_LABEL}"));
            default_set = true;
        } else {
            out.push(l.to_string());
        }
        i += 1;
        if i == base.end {
            while out.last().is_some_and(|l| l.trim().is_empty()) {
                out.pop();
            }
            out.push(String::new());
            out.extend(entry.iter().cloned());
            out.push(String::new());
        }
    }
    if !default_set {
        out.insert(0, format!("DEFAULT {ENTRY_LABEL}"));
    }
    while out.last().is_some_and(|l| l.trim().is_empty()) {
        out.pop();
    }
    Ok(Some(out.join("\n") + "\n"))
}

// ------------------------------------------------------------------------------------------------
// The plan
// ------------------------------------------------------------------------------------------------

fn note(code: &'static str, params: serde_json::Value) -> Note {
    let params = match params {
        serde_json::Value::Object(m) => m.into_iter().collect(),
        _ => Default::default(),
    };
    Note { code, params }
}

fn put(path: &str, bytes: &[u8], mode: &str, what: &'static str) -> Step {
    Step::InstallFile { path: path.to_string(), md5: md5_hex(bytes), size: bytes.len() as u64, mode: mode.to_string(), what, content: bytes.to_vec() }
}

/// The plan for `Action::InstallCameraDriver` on a board whose boot set-up is `f`.
pub fn plan(r: &ProbeReport, carrier_id: &str, f: &BootFacts) -> Result<Plan> {
    let carrier = Carrier::parse(carrier_id).ok_or_else(|| Error::Other(format!("unknown carrier {carrier_id}")))?;
    let id = r.identity.as_ref();
    let mut p = Plan {
        id: crate::fleet::new_id(),
        action: Action::InstallCameraDriver { carrier: carrier_id.to_string() },
        serial: id.and_then(|i| i.serial.clone()),
        hostname: id.and_then(|i| i.hostname.clone()),
        needs_sudo: true,
        steps: vec![],
        notes: vec![],
        home: id.and_then(|i| i.home.clone()),
    };
    if f.kernel != KERNEL {
        return Err(Error::Other(format!(
            "the board runs kernel {} but the IMX296 module is built for {KERNEL} (L4T 36.4.x); flash L4T 36.4.3 first",
            if f.kernel.is_empty() { "?" } else { &f.kernel }
        )));
    }
    if !f.extlinux.exists || f.extlinux.text.is_none() {
        return Err(Error::Other(format!("{EXTLINUX} is missing: the board does not boot through extlinux")));
    }
    let (dtbo_name, dtbo) = overlay_for(carrier);
    p.notes.push(note("camdrv.carrier", json!({"carrier": carrier_id, "overlay": dtbo_name, "port": carrier.info().camera_port})));
    if !carrier.info().tested {
        p.notes.push(note("camdrv.untested", json!({"carrier": carrier_id})));
    }
    // the module: extra/ and every other copy (updates/ wins in modprobe's order)
    let extra = format!("/lib/modules/{KERNEL}/extra/nv_imx296.ko");
    let mut targets: Vec<String> = vec![extra.clone()];
    for c in &f.module_copies {
        if !targets.contains(&c.path) && c.path.starts_with(&format!("/lib/modules/{KERNEL}/")) {
            targets.push(c.path.clone());
        }
    }
    let mut module_changed = false;
    for t in &targets {
        let have = f.module_copies.iter().find(|c| &c.path == t).and_then(|c| c.md5.clone());
        if have.as_deref() != Some(MODULE_MD5) {
            p.steps.push(put(t, MODULE, "0644", "camdrv_module"));
            module_changed = true;
        }
    }
    if module_changed {
        p.steps.push(Step::Sudo { what: "depmod", command: format!("depmod -a {KERNEL}") });
    }
    let load = b"nv_imx296\n";
    if f.modules_load.md5.as_deref() != Some(md5_hex(load).as_str()) {
        p.steps.push(put(MODULES_LOAD, load, "0644", "camdrv_autoload"));
    }
    let boot_dtbo = format!("/boot/{dtbo_name}");
    let have = f.boot_overlays.iter().find(|o| o.path == boot_dtbo).and_then(|o| o.md5.clone());
    if have.as_deref() != Some(md5_hex(dtbo).as_str()) {
        p.steps.push(put(&boot_dtbo, dtbo, "0644", "camdrv_overlay"));
    }
    // another carrier's overlay in the boot entry would bring the sensor up on the wrong port
    let text = f.extlinux.text.clone().unwrap_or_default();
    let fdt = pick_fdt(f);
    match add_overlay_entry(&text, &boot_dtbo, fdt.as_deref()).map_err(Error::Other)? {
        Some(new) => {
            p.steps.push(Step::SudoEditFile { path: EXTLINUX.into(), md5: f.extlinux.md5.clone().unwrap_or_default(), diff: line_diff(&text, &new, 2), content: new });
            p.notes.push(note("camdrv.fallback", json!({"entry": ENTRY_LABEL, "fallback": default_label(&text)})));
        }
        None => {}
    }
    if p.steps.is_empty() && f.loaded {
        return Err(Error::Coded("camdrv.installed", "the IMX296 driver is installed and loaded".into()));
    }
    p.notes.push(note("camdrv.reboot", json!({})));
    if p.steps.is_empty() {
        p.notes.push(note("camdrv.only_reboot", json!({})));
    }
    p.steps.push(Step::Sudo { what: "reboot", command: "systemd-run --on-active=3 /bin/systemctl reboot".into() });
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    const JP6: &str = "TIMEOUT 30\nDEFAULT primary\n\nMENU TITLE L4T boot options\n\nLABEL primary\n      MENU LABEL primary kernel\n      LINUX /boot/Image\n      FDT /boot/dtb/kernel_tegra234-p3768-0000+p3767-0005-nv-super.dtb\n      INITRD /boot/initrd\n      APPEND ${cbootargs} root=PARTUUID=3d9d4d2e-1 rw rootwait rootfstype=ext4 console=ttyTCU0,115200\n\n# When testing a custom kernel, it is recommended that you create a backup of\n# the original kernel and add a new entry to this file so that the device can\n# fallback to the original kernel. To do this:\n";

    fn facts(text: &str) -> BootFacts {
        BootFacts {
            kernel: KERNEL.into(),
            extlinux: FileFact { path: EXTLINUX.into(), exists: true, text: Some(text.into()), md5: Some(md5_hex(text.as_bytes())) },
            dtbs: vec!["kernel_tegra234-p3768-0000+p3767-0005-nv-super.dtb".into()],
            dts_filename: Some("tegra234-p3768-0000+p3767-0005-nv-super.dts".into()),
            module_dir_exists: true,
            ..Default::default()
        }
    }

    #[test]
    fn a_new_default_entry_keeps_the_original() {
        let out = add_overlay_entry(JP6, "/boot/x.dtbo", None).unwrap().unwrap();
        assert!(out.contains("DEFAULT basir-camera\n"));
        assert!(!out.contains("DEFAULT primary"));
        // the original entry is untouched
        let prim = out.find("LABEL primary").unwrap();
        let cam = out.find("LABEL basir-camera").unwrap();
        assert!(prim < cam);
        assert!(out[prim..cam].contains("MENU LABEL primary kernel"));
        assert!(!out[prim..cam].contains("OVERLAYS"));
        let entry = &out[cam..];
        assert!(entry.contains("      LINUX /boot/Image\n"));
        assert!(entry.contains("      FDT /boot/dtb/kernel_tegra234-p3768-0000+p3767-0005-nv-super.dtb\n"));
        assert!(entry.contains("root=PARTUUID=3d9d4d2e-1"));
        assert!(entry.contains("      OVERLAYS /boot/x.dtbo\n"));
        assert!(entry.contains("MENU LABEL BASIR: primary + IMX296 camera"));
        // NVIDIA's comment stays at the end of the file
        assert!(out.trim_end().ends_with("To do this:"));
        // idempotent, and again with the station entry already there
        assert_eq!(add_overlay_entry(&out, "/boot/x.dtbo", None).unwrap(), None);
        let other = add_overlay_entry(&out, "/boot/y.dtbo", None).unwrap().unwrap();
        assert_eq!(other.matches("LABEL basir-camera").count(), 1, "{other}");
        assert!(other.contains("OVERLAYS /boot/y.dtbo"));
        assert!(!other.contains("x.dtbo"));
    }

    #[test]
    fn an_entry_without_fdt_gets_the_boards_device_tree() {
        let no_fdt = JP6.replace("      FDT /boot/dtb/kernel_tegra234-p3768-0000+p3767-0005-nv-super.dtb\n", "");
        assert!(add_overlay_entry(&no_fdt, "/boot/x.dtbo", None).unwrap_err().contains("FDT"));
        let f = facts(&no_fdt);
        let fdt = pick_fdt(&f).unwrap();
        assert_eq!(fdt, "/boot/dtb/kernel_tegra234-p3768-0000+p3767-0005-nv-super.dtb");
        let out = add_overlay_entry(&no_fdt, "/boot/x.dtbo", Some(&fdt)).unwrap().unwrap();
        let entry = &out[out.find("LABEL basir-camera").unwrap()..];
        let linux = entry.find("LINUX").unwrap();
        let fdt_at = entry.find("FDT /boot/dtb/").unwrap();
        assert!(linux < fdt_at);
        let mut two = facts(&no_fdt);
        two.dtbs.push("kernel_tegra234-p3768-0000+p3767-0003-nv-super.dtb".into());
        two.dts_filename = None;
        assert_eq!(pick_fdt(&two), None);
        two.dts_filename = Some("/dvs/git/tegra234-p3768-0000+p3767-0003-nv-super.dts".into());
        assert_eq!(pick_fdt(&two).as_deref(), Some("/boot/dtb/kernel_tegra234-p3768-0000+p3767-0003-nv-super.dtb"));
    }

    fn kinds(p: &Plan) -> Vec<String> {
        p.steps
            .iter()
            .map(|s| match s {
                Step::InstallFile { path, .. } => format!("put {path}"),
                Step::SudoEditFile { path, .. } => format!("edit {path}"),
                Step::Sudo { what, .. } => format!("sudo {what}"),
                _ => "other".into(),
            })
            .collect()
    }

    #[test]
    fn the_plan_for_an_a603() {
        let r = ProbeReport::default();
        let mut f = facts(JP6);
        // an older copy under updates/ would win over extra/ in modprobe's order
        f.module_copies = vec![PathMd5 { path: format!("/lib/modules/{KERNEL}/updates/drivers/media/i2c/nv_imx296.ko"), md5: Some("0".repeat(32)) }];
        let p = plan(&r, "seeed_a603", &f).unwrap();
        assert_eq!(
            kinds(&p),
            vec![
                format!("put /lib/modules/{KERNEL}/extra/nv_imx296.ko"),
                format!("put /lib/modules/{KERNEL}/updates/drivers/media/i2c/nv_imx296.ko"),
                "sudo depmod".into(),
                "put /etc/modules-load.d/imx296.conf".into(),
                "put /boot/tegra234-camera-imx296-a603-portA-pol0.dtbo".into(),
                "edit /boot/extlinux/extlinux.conf".into(),
                "sudo reboot".into(),
            ]
        );
        assert!(p.needs_sudo);
        let Step::InstallFile { md5, size, content, .. } = &p.steps[0] else { panic!() };
        assert_eq!(md5, MODULE_MD5);
        assert_eq!(*size as usize, content.len());
        assert_eq!(md5_hex(content), MODULE_MD5);
        let Step::SudoEditFile { md5, content, .. } = &p.steps[5] else { panic!() };
        assert_eq!(md5, &md5_hex(JP6.as_bytes()), "the guard is the md5 the board reported");
        assert!(content.contains("OVERLAYS /boot/tegra234-camera-imx296-a603-portA-pol0.dtbo"));
        let codes: Vec<&str> = p.notes.iter().map(|n| n.code).collect();
        assert!(codes.contains(&"camdrv.reboot") && codes.contains(&"camdrv.fallback"));
        // the devkit gets its own overlay
        let d = plan(&r, "orin_nano_devkit", &facts(JP6)).unwrap();
        assert!(kinds(&d).contains(&"put /boot/tegra234-camera-imx296-devkit.dtbo".to_string()));
        assert!(plan(&r, "recomputer_j401", &facts(JP6)).unwrap().notes.iter().any(|n| n.code == "camdrv.untested"));
    }

    #[test]
    fn what_is_in_place_is_not_written_again() {
        let r = ProbeReport::default();
        let (name, dtbo) = overlay_for(Carrier::SeeedA603);
        let ext = add_overlay_entry(JP6, &format!("/boot/{name}"), None).unwrap().unwrap();
        let mut f = facts(&ext);
        f.module_copies = vec![PathMd5 { path: format!("/lib/modules/{KERNEL}/extra/nv_imx296.ko"), md5: Some(MODULE_MD5.into()) }];
        f.modules_load = FileFact { path: MODULES_LOAD.into(), exists: true, text: Some("nv_imx296\n".into()), md5: Some(md5_hex(b"nv_imx296\n")) };
        f.boot_overlays = vec![PathMd5 { path: format!("/boot/{name}"), md5: Some(md5_hex(dtbo)) }];
        // all in place, not loaded yet: only the reboot
        let p = plan(&r, "seeed_a603", &f).unwrap();
        assert_eq!(kinds(&p), vec!["sudo reboot"]);
        assert!(p.notes.iter().any(|n| n.code == "camdrv.only_reboot"));
        // all in place and loaded: nothing to do
        f.loaded = true;
        assert_eq!(plan(&r, "seeed_a603", &f).unwrap_err().code(), "camdrv.installed");
        // another kernel: refused
        let mut k = facts(JP6);
        k.kernel = "5.15.136-tegra".into();
        assert!(plan(&r, "seeed_a603", &k).unwrap_err().to_string().contains("5.15.148-tegra"));
        assert!(plan(&r, "nope", &facts(JP6)).is_err());
    }

    #[test]
    fn the_embedded_files_are_the_prebuilt_ones() {
        assert_eq!(md5_hex(MODULE), MODULE_MD5);
        assert_eq!(md5_hex(overlay_for(Carrier::SeeedA603).1), "59e88a9a65ea02dedcb595002ae9a036");
        assert_eq!(md5_hex(overlay_for(Carrier::OrinNanoDevkit).1), "4de20999f2fdb7a44054530555167733");
        // vermagic of the module matches KERNEL
        let s = String::from_utf8_lossy(MODULE);
        assert!(s.contains(&format!("vermagic={KERNEL} ")));
    }
}
