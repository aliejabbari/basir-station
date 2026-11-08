//! "Board tools": files the Station puts on a freshly flashed Jetson that has no internet (and whose
//! country gets 403 from NVIDIA's apt repository): NVIDIA's GStreamer plugins for the camera, missing
//! from the L4T sample rootfs, and a portable CMake to build BASIR on the board.
//!
//! They are kept on the private GitHub release `board-tools` of aliejabbari/basir-station with a
//! `SHA256SUMS`, exactly like the camera page's Python wheels (`board-wheels`): CI puts them into the
//! installer (`resources/board-tools`), and the Station keeps its own copy in its data folder
//! (`board-tools/`), so it works offline once it has them. A file can also come from a folder the
//! operator picks (a USB stick), or be fetched by `gh release download` on a computer logged in to
//! GitHub. Every file is checked against its SHA-256 before it is used.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};

pub const REPO: &str = "aliejabbari/basir-station";
pub const TAG: &str = "board-tools";
pub const SUMS: &str = "SHA256SUMS";
/// The checksums of files the operator chose that the release does not list (checked on every use, never "verified").
pub const LOCAL_SUMS: &str = "SHA256SUMS.local";

/// The files of the release this Station knows by heart (their checksums do not depend on a download).
pub const KNOWN: &[(&str, &str)] = &[
    ("nvidia-l4t-gstreamer_36.4.3-20250107174145_arm64.deb", "93dbd3dc122b7181ab0a2573024dac972dd53c185830fcf1559b4d2b21870cb0"),
    ("cmake-3.28.6-linux-aarch64.tar.gz", "7909cc2128ce9442c63ce674a0bfb0e4f4ce04cef667d887e15ad5670d594ba7"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// `nvidia-l4t-gstreamer_<L4T version>_arm64.deb`
    Gstreamer,
    /// `cmake-<version>-linux-aarch64.tar.gz`
    Cmake,
}

/// What a file name is, and for which L4T (the plugin package) or which CMake.
pub fn kind_of(name: &str) -> Option<Kind> {
    if name.starts_with("nvidia-l4t-gstreamer_") && name.ends_with("_arm64.deb") {
        Some(Kind::Gstreamer)
    } else if name.starts_with("cmake-") && name.ends_with("-linux-aarch64.tar.gz") {
        Some(Kind::Cmake)
    } else {
        None
    }
}

/// `nvidia-l4t-gstreamer_36.4.3-20250107174145_arm64.deb` -> `36.4.3`.
pub fn deb_l4t(name: &str) -> Option<String> {
    let v = name.strip_prefix("nvidia-l4t-gstreamer_")?.strip_suffix("_arm64.deb")?;
    let l4t = v.split('-').next()?;
    (l4t.split('.').count() >= 2 && l4t.bytes().all(|b| b.is_ascii_digit() || b == b'.')).then(|| l4t.to_string())
}

/// `cmake-3.28.6-linux-aarch64.tar.gz` -> the folder it unpacks to, `cmake-3.28.6-linux-aarch64`.
pub fn cmake_dir(name: &str) -> Option<String> {
    (kind_of(name) == Some(Kind::Cmake)).then(|| name.trim_end_matches(".tar.gz").to_string())
}

/// The same L4T release: `36.4.3` matches `36.4.3`, and a board's `36.4` (no patch level) matches `36.4.0`.
pub fn same_l4t(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        let mut p: Vec<u32> = s.trim().split('.').map(|x| x.parse().unwrap_or(u32::MAX)).collect();
        while p.len() < 3 {
            p.push(0);
        }
        p
    };
    norm(a) == norm(b)
}

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(format!("{:x}", h.finalize()))
}

/// `SHA256SUMS` (`<sha256>  <name>` or `<sha256> *<name>`), name -> checksum.
pub fn parse_sums(text: &str) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    for l in text.lines() {
        let mut it = l.split_whitespace();
        if let (Some(sum), Some(name)) = (it.next(), it.next()) {
            if sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit()) {
                m.insert(name.trim_start_matches('*').to_string(), sum.to_ascii_lowercase());
            }
        }
    }
    m
}

fn known(name: &str) -> Option<&'static str> {
    KNOWN.iter().find(|(n, _)| *n == name).map(|(_, s)| *s)
}

/// One board tool on this computer.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolFile {
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    pub sha256: String,
    pub kind: Kind,
    /// The package's L4T release (the GStreamer plugins).
    pub l4t: Option<String>,
    /// The checksum is the release's (known to this Station, or in a `SHA256SUMS` beside the file).
    pub verified: bool,
    /// `cache` (the Station's own copy), `bundled` (came with the installer) or `local` (a file the operator chose).
    pub source: String,
}

/// Where the Station keeps and finds board tools.
#[derive(Debug, Clone)]
pub struct Store {
    /// `<data dir>/board-tools`: the Station's own copy; files are added here only after their check.
    pub cache: PathBuf,
    /// The installer's `board-tools` resources (and test folders).
    pub bundled: Vec<PathBuf>,
}

/// Why no file fits.
#[derive(Debug, Clone, Serialize)]
pub struct NoMatch {
    pub kind: Kind,
    pub want: Option<String>,
    /// The L4T releases (or CMake folders) the Station has.
    pub have: Vec<String>,
}

impl Store {
    pub fn new(data_dir: &Path, bundled: Option<PathBuf>) -> Store {
        Store { cache: data_dir.join("board-tools"), bundled: bundled.into_iter().collect() }
    }

    fn sums_in(dir: &Path) -> BTreeMap<String, String> {
        Self::sums_file(dir, SUMS)
    }

    fn sums_file(dir: &Path, file: &str) -> BTreeMap<String, String> {
        std::fs::read_to_string(dir.join(file)).map(|t| parse_sums(&t)).unwrap_or_default()
    }

    /// Check one file: its checksum against the known ones, else against a `SHA256SUMS` beside it.
    pub fn describe(path: &Path, source: &str) -> Result<ToolFile> {
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).ok_or_else(|| Error::Other(format!("{}: not a file", path.display())))?;
        let kind = kind_of(&name).ok_or_else(|| Error::Coded("tools.unknown_file", name.clone()))?;
        let md = std::fs::metadata(path).map_err(|e| Error::Other(format!("{}: {e}", path.display())))?;
        let sha = sha256_file(path).map_err(|e| Error::Other(format!("{}: {e}", path.display())))?;
        let want = known(&name).map(String::from).or_else(|| path.parent().and_then(|d| Self::sums_in(d).get(&name).cloned()));
        let mine = path.parent().and_then(|d| Self::sums_file(d, LOCAL_SUMS).get(&name).cloned());
        for w in want.iter().chain(mine.iter()) {
            if *w != sha {
                return Err(Error::Coded("tools.bad_checksum", format!("{name}:{sha}:{w}")));
            }
        }
        Ok(ToolFile { l4t: deb_l4t(&name), name, path: path.to_path_buf(), size: md.len(), sha256: sha, kind, verified: want.is_some(), source: source.into() })
    }

    fn scan(dir: &Path, source: &str, out: &mut Vec<ToolFile>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut names: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
        names.sort();
        for p in names {
            let n = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            if kind_of(&n).is_none() || out.iter().any(|t| t.name == n) {
                continue;
            }
            match Self::describe(&p, source) {
                Ok(t) => out.push(t),
                Err(e) => tracing::warn!(file = %p.display(), "board tool skipped: {e}"),
            }
        }
    }

    /// The tools this Station has: its own copy first, then the installer's. A file that fails its
    /// check is left out (and logged).
    pub fn list(&self) -> Vec<ToolFile> {
        let mut out = Vec::new();
        Self::scan(&self.cache, "cache", &mut out);
        for b in &self.bundled {
            Self::scan(b, "bundled", &mut out);
        }
        out
    }

    /// The plugin package for the board's L4T release.
    pub fn gstreamer_for(&self, l4t: &str) -> std::result::Result<ToolFile, NoMatch> {
        let all = self.list();
        let debs: Vec<&ToolFile> = all.iter().filter(|t| t.kind == Kind::Gstreamer).collect();
        debs.iter()
            .filter(|t| t.l4t.as_deref().is_some_and(|v| same_l4t(v, l4t)))
            .max_by_key(|t| (t.verified, t.name.clone()))
            .map(|t| (*t).clone())
            .ok_or_else(|| NoMatch { kind: Kind::Gstreamer, want: Some(l4t.to_string()), have: debs.iter().filter_map(|t| t.l4t.clone()).collect() })
    }

    /// The newest CMake the Station has.
    pub fn cmake(&self) -> std::result::Result<ToolFile, NoMatch> {
        let all = self.list();
        let mut c: Vec<ToolFile> = all.into_iter().filter(|t| t.kind == Kind::Cmake).collect();
        c.sort_by_key(|t| (t.verified, version_key(&t.name)));
        c.pop().ok_or(NoMatch { kind: Kind::Cmake, want: None, have: vec![] })
    }

    /// Take a file the operator chose into the Station's own copy (checked first; a file whose checksum the
    /// release does not list is kept too, marked unverified, so another L4T's package can be used).
    pub fn import(&self, path: &Path) -> Result<ToolFile> {
        let t = Self::describe(path, "local")?;
        std::fs::create_dir_all(&self.cache)?;
        let dst = self.cache.join(&t.name);
        if dst.exists() && sha256_file(&dst).ok().as_deref() == Some(t.sha256.as_str()) {
            return Self::describe(&dst, "cache");
        }
        let tmp = self.cache.join(format!(".{}.part", t.name));
        std::fs::copy(path, &tmp)?;
        if sha256_file(&tmp)? != t.sha256 {
            let _ = std::fs::remove_file(&tmp);
            return Err(Error::Coded("tools.bad_checksum", format!("{}:copy", t.name)));
        }
        std::fs::rename(&tmp, &dst)?;
        if t.verified {
            if known(&t.name).is_none() {
                // listed by a SHA256SUMS beside it: the cache keeps that line
                let mut sums = Self::sums_in(&self.cache);
                sums.insert(t.name.clone(), t.sha256.clone());
                write_sums(&self.cache.join(SUMS), &sums)?;
            }
        } else {
            // the operator's choice: its checksum is kept to check the copy, but it stays unverified
            let mut sums = Self::sums_file(&self.cache, LOCAL_SUMS);
            sums.insert(t.name.clone(), t.sha256.clone());
            write_sums(&self.cache.join(LOCAL_SUMS), &sums)?;
        }
        Self::describe(&dst, "cache")
    }

    /// Fetch files of the release with the GitHub CLI (`gh`, logged in: the release is private) into the
    /// Station's own copy; each one is checked against the release's `SHA256SUMS` and the known checksums.
    pub async fn download(&self, names: &[String]) -> Result<Vec<ToolFile>> {
        let names: Vec<String> = names.iter().filter(|n| kind_of(n).is_some()).cloned().collect();
        if names.is_empty() {
            return Ok(vec![]);
        }
        std::fs::create_dir_all(&self.cache)?;
        let tmp = self.cache.join(format!(".download-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp)?;
        let mut cmd = tokio::process::Command::new("gh");
        cmd.args(["release", "download", TAG, "-R", REPO, "-D"]).arg(&tmp).arg("--clobber").args(["-p", SUMS]);
        for n in &names {
            cmd.args(["-p", n]);
        }
        let out = tokio::time::timeout(std::time::Duration::from_secs(1800), cmd.output()).await;
        let res = (|| -> Result<Vec<ToolFile>> {
            let out = match out {
                Err(_) => return Err(Error::Coded("tools.download_failed", "gh: timed out".into())),
                Ok(Err(e)) => return Err(Error::Coded("tools.no_gh", e.to_string())),
                Ok(Ok(o)) => o,
            };
            if !out.status.success() {
                return Err(Error::Coded("tools.download_failed", String::from_utf8_lossy(&out.stderr).trim().chars().take(400).collect()));
            }
            let mut got = Vec::new();
            for n in &names {
                let p = tmp.join(n);
                if !p.is_file() {
                    return Err(Error::Coded("tools.download_failed", format!("{n} is not in the release")));
                }
                let t = Self::describe(&p, "cache")?;
                if !t.verified {
                    return Err(Error::Coded("tools.bad_checksum", format!("{n}:unlisted")));
                }
                let dst = self.cache.join(n);
                std::fs::rename(&p, &dst)?;
                got.push(Self::describe(&dst, "cache")?);
            }
            // the release's list joins the cache's (the operator's own entries stay)
            let mut sums = Self::sums_in(&self.cache);
            sums.extend(Self::sums_in(&tmp));
            write_sums(&self.cache.join(SUMS), &sums)?;
            Ok(got)
        })();
        let _ = std::fs::remove_dir_all(&tmp);
        res
    }
}

fn write_sums(path: &Path, sums: &BTreeMap<String, String>) -> Result<()> {
    let text: String = sums.iter().map(|(n, s)| format!("{s}  {n}\n")).collect();
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn version_key(name: &str) -> Vec<u32> {
    name.split('-').nth(1).unwrap_or_default().split('.').map(|p| p.parse().unwrap_or(0)).collect()
}

/// The release's file the Station would fetch for a board: the plugin package of its L4T, when the
/// release is known to carry one, and CMake.
pub fn release_names(l4t: Option<&str>) -> Vec<String> {
    KNOWN
        .iter()
        .map(|(n, _)| n.to_string())
        .filter(|n| match kind_of(n) {
            Some(Kind::Gstreamer) => l4t.is_none_or(|v| deb_l4t(n).is_some_and(|d| same_l4t(&d, v))),
            _ => true,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("station-tools-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn names_say_what_a_file_is() {
        assert_eq!(kind_of("nvidia-l4t-gstreamer_36.4.3-20250107174145_arm64.deb"), Some(Kind::Gstreamer));
        assert_eq!(kind_of("cmake-3.28.6-linux-aarch64.tar.gz"), Some(Kind::Cmake));
        assert_eq!(kind_of("cmake-3.28.6-linux-x86_64.tar.gz"), None);
        assert_eq!(kind_of("evil.deb"), None);
        assert_eq!(deb_l4t("nvidia-l4t-gstreamer_36.4.3-20250107174145_arm64.deb").as_deref(), Some("36.4.3"));
        assert_eq!(deb_l4t("nvidia-l4t-gstreamer_36.4.4-20250616085344_arm64.deb").as_deref(), Some("36.4.4"));
        assert_eq!(cmake_dir("cmake-3.28.6-linux-aarch64.tar.gz").as_deref(), Some("cmake-3.28.6-linux-aarch64"));
        assert!(same_l4t("36.4.3", "36.4.3") && same_l4t("36.4", "36.4.0") && !same_l4t("36.4.3", "36.4.4") && !same_l4t("36.4", "36.4.3"));
        assert_eq!(release_names(Some("36.4.3")).len(), 2);
        assert_eq!(release_names(Some("36.3.0")), vec!["cmake-3.28.6-linux-aarch64.tar.gz"]);
    }

    #[test]
    fn sums_and_sha256() {
        let s = parse_sums("93dbd3dc122b7181ab0a2573024dac972dd53c185830fcf1559b4d2b21870cb0  nvidia-l4t-gstreamer_36.4.3-20250107174145_arm64.deb\nAB *x\n7909cc2128ce9442c63ce674a0bfb0e4f4ce04cef667d887e15ad5670d594ba7 *cmake-3.28.6-linux-aarch64.tar.gz\n");
        assert_eq!(s.len(), 2);
        assert_eq!(s["cmake-3.28.6-linux-aarch64.tar.gz"], KNOWN[1].1);
        let d = tmp("sha");
        let f = d.join("abc");
        std::fs::write(&f, b"abc").unwrap();
        assert_eq!(sha256_file(&f).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_store_checks_every_file_and_matches_the_l4t() {
        let d = tmp("store");
        let usb = d.join("usb");
        std::fs::create_dir_all(&usb).unwrap();
        // a package for another L4T, listed in a SHA256SUMS beside it
        let other = usb.join("nvidia-l4t-gstreamer_36.4.4-20250616085344_arm64.deb");
        std::fs::write(&other, b"deb 36.4.4").unwrap();
        std::fs::write(usb.join(SUMS), format!("{}  {}\n", sha256_file(&other).unwrap(), other.file_name().unwrap().to_string_lossy())).unwrap();
        // a file named like a known one but with other bytes is refused
        let fake = usb.join(KNOWN[0].0);
        std::fs::write(&fake, b"not the real package").unwrap();
        assert_eq!(Store::describe(&fake, "local").unwrap_err().code(), "tools.bad_checksum");
        let st = Store { cache: d.join("cache"), bundled: vec![usb.clone()] };
        let l = st.list();
        assert_eq!(l.len(), 1, "{l:?}");
        assert!(l[0].verified && l[0].source == "bundled");
        assert_eq!(st.gstreamer_for("36.4.4").unwrap().name, other.file_name().unwrap().to_string_lossy());
        let miss = st.gstreamer_for("36.4.3").unwrap_err();
        assert_eq!(miss.have, vec!["36.4.4"]);
        assert!(st.cmake().is_err());
        // an unlisted file the operator chooses is kept, marked unverified, and found from then on
        let mine = d.join("nvidia-l4t-gstreamer_36.4.3-20990101000000_arm64.deb");
        std::fs::write(&mine, b"my own build").unwrap();
        let t = st.import(&mine).unwrap();
        assert!(!t.verified);
        assert_eq!(t.source, "cache");
        assert!(st.cache.join(&t.name).is_file());
        let again = st.gstreamer_for("36.4.3").unwrap();
        assert_eq!(again.name, t.name);
        assert!(!again.verified, "the operator's own file never counts as the release's");
        // and a cached copy that changed afterwards is refused
        std::fs::write(st.cache.join(&t.name), b"changed").unwrap();
        assert!(st.gstreamer_for("36.4.3").is_err());
        assert!(st.import(&d.join("README.txt")).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
