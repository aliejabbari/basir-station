//! BASIR's source on this computer: a local git repository (by default `/home/jabbari/BASIR_HIL`, the
//! code under `moj/Basir_HIL`), read with the `git` command. The new-board wizard builds the commit the
//! operator picks (the tip of `main` by default) on the board; from here it needs the commit's tree,
//! what changed between two commits, a file of a commit, and the tree as a compressed tar.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

pub const DEFAULT_REPO: &str = "/home/jabbari/BASIR_HIL";
pub const SUBDIR: &str = "moj/Basir_HIL";
pub const DEFAULT_BRANCH: &str = "main";

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CommitInfo {
    pub commit: String,
    pub short: String,
    pub date_unix: i64,
    pub subject: String,
    /// Branch names pointing at it (as `git for-each-ref` lists them).
    pub refs: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RepoInfo {
    pub path: String,
    pub subdir: String,
    pub ok: bool,
    pub error: Option<String>,
    /// Local and remote branches, newest first.
    pub branches: Vec<CommitInfo>,
    /// The last commits of the default branch that touch the subfolder.
    pub recent: Vec<CommitInfo>,
    /// The tip of `main` (the wizard's default).
    pub default: Option<CommitInfo>,
}

/// One file of a commit's tree, relative to the subfolder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Blob {
    pub mode: String,
    pub sha: String,
}

fn git(repo: &Path) -> Command {
    let mut c = Command::new("git");
    c.arg("-C").arg(repo).env("LC_ALL", "C").env("GIT_TERMINAL_PROMPT", "0").stdin(Stdio::null());
    c
}

fn run(mut c: Command) -> Result<Vec<u8>> {
    let o = c.output().map_err(|e| Error::Coded("git.missing", e.to_string()))?;
    if !o.status.success() {
        return Err(Error::Coded("git.failed", String::from_utf8_lossy(&o.stderr).trim().chars().take(400).collect()));
    }
    Ok(o.stdout)
}

/// A revision as given (a branch, a tag, a commit id); refuses anything that looks like an option.
fn rev_ok(rev: &str) -> Result<&str> {
    let r = rev.trim();
    if r.is_empty() || r.starts_with('-') || r.len() > 200 || r.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(Error::Coded("git.bad_rev", rev.to_string()));
    }
    Ok(r)
}

const FMT: &str = "%H%x1f%ct%x1f%s";

fn parse_log(text: &str) -> Vec<CommitInfo> {
    text.lines()
        .filter_map(|l| {
            let mut p = l.split('\u{1f}');
            let commit = p.next()?.trim().to_string();
            let date_unix = p.next()?.trim().parse().ok()?;
            let subject = p.next().unwrap_or("").to_string();
            (commit.len() >= 40).then(|| CommitInfo { short: commit[..7].to_string(), commit, date_unix, subject, refs: vec![] })
        })
        .collect()
}

/// The commit a revision names.
pub fn resolve(repo: &Path, rev: &str) -> Result<CommitInfo> {
    let rev = rev_ok(rev)?;
    let mut c = git(repo);
    c.args(["log", "-1", &format!("--format={FMT}"), &format!("{rev}^{{commit}}"), "--"]);
    let t = String::from_utf8_lossy(&run(c)?).to_string();
    parse_log(&t).into_iter().next().ok_or_else(|| Error::Coded("git.bad_rev", rev.to_string()))
}

/// Branches, recent commits and the default commit of the repository.
pub fn info(repo: &Path, subdir: &str) -> RepoInfo {
    let mut r = RepoInfo { path: repo.display().to_string(), subdir: subdir.into(), ..Default::default() };
    let mut c = git(repo);
    c.args(["for-each-ref", "--sort=-committerdate", "--count=60", "--format=%(objectname)%1f%(committerdate:unix)%1f%(contents:subject)%1f%(refname:short)", "refs/heads", "refs/remotes"]);
    match run(c) {
        Err(e) => {
            r.error = Some(e.to_string());
            return r;
        }
        Ok(b) => {
            let mut by: BTreeMap<String, CommitInfo> = BTreeMap::new();
            let mut order: Vec<String> = Vec::new();
            for l in String::from_utf8_lossy(&b).lines() {
                let p: Vec<&str> = l.split('\u{1f}').collect();
                if p.len() < 4 || p[0].len() < 40 || p[3].ends_with("/HEAD") {
                    continue;
                }
                let e = by.entry(p[0].to_string()).or_insert_with(|| {
                    order.push(p[0].to_string());
                    CommitInfo { commit: p[0].into(), short: p[0][..7].into(), date_unix: p[1].parse().unwrap_or(0), subject: p[2].into(), refs: vec![] }
                });
                e.refs.push(p[3].to_string());
            }
            r.branches = order.into_iter().filter_map(|k| by.remove(&k)).collect();
        }
    }
    let mut c = git(repo);
    c.args(["log", "-n", "30", &format!("--format={FMT}"), DEFAULT_BRANCH, "--", subdir]);
    if let Ok(b) = run(c) {
        r.recent = parse_log(&String::from_utf8_lossy(&b));
    }
    r.default = resolve(repo, DEFAULT_BRANCH).ok().map(|mut d| {
        d.refs = r.branches.iter().find(|b| b.commit == d.commit).map(|b| b.refs.clone()).unwrap_or_default();
        d
    });
    r.ok = r.default.is_some() || !r.branches.is_empty();
    if r.default.is_none() && r.error.is_none() {
        r.error = Some(format!("no branch {DEFAULT_BRANCH}"));
    }
    r
}

/// Every file of `commit` under `subdir`, relative to it (submodule entries left out: an archive does not
/// carry them either).
pub fn tree(repo: &Path, commit: &str, subdir: &str) -> Result<BTreeMap<String, Blob>> {
    let commit = rev_ok(commit)?;
    let mut c = git(repo);
    c.args(["ls-tree", "-r", "-z", "--full-tree", commit, "--", &format!("{}/", subdir.trim_end_matches('/'))]);
    let out = run(c)?;
    let prefix = format!("{}/", subdir.trim_end_matches('/'));
    let mut m = BTreeMap::new();
    for rec in out.split(|b| *b == 0) {
        let s = String::from_utf8_lossy(rec);
        let Some((meta, path)) = s.split_once('\t') else { continue };
        let f: Vec<&str> = meta.split_whitespace().collect();
        if f.len() < 3 || f[1] != "blob" {
            continue;
        }
        if let Some(rel) = path.strip_prefix(&prefix) {
            m.insert(rel.to_string(), Blob { mode: f[0].into(), sha: f[2].into() });
        }
    }
    Ok(m)
}

/// The files under `subdir` that differ between two commits (relative to it).
pub fn changed(repo: &Path, a: &str, b: &str, subdir: &str) -> Result<Vec<String>> {
    let (a, b) = (rev_ok(a)?, rev_ok(b)?);
    let mut c = git(repo);
    c.args(["diff", "--name-only", "-z", "--no-renames", a, b, "--", subdir]);
    let out = run(c)?;
    let prefix = format!("{}/", subdir.trim_end_matches('/'));
    Ok(out.split(|x| *x == 0).filter_map(|p| String::from_utf8_lossy(p).strip_prefix(&prefix).map(String::from)).collect())
}

/// A file of a commit (`rel` under `subdir`).
pub fn show(repo: &Path, commit: &str, subdir: &str, rel: &str) -> Result<Vec<u8>> {
    let commit = rev_ok(commit)?;
    if rel.starts_with('/') || rel.split('/').any(|p| p == "..") {
        return Err(Error::Other(format!("odd path {rel}")));
    }
    let mut c = git(repo);
    c.args(["cat-file", "blob", &format!("{commit}:{}/{rel}", subdir.trim_end_matches('/'))]);
    run(c)
}

/// `a` is `b` or one of its ancestors.
pub fn is_ancestor(repo: &Path, a: &str, b: &str) -> bool {
    let (Ok(a), Ok(b)) = (rev_ok(a), rev_ok(b)) else { return false };
    let mut c = git(repo);
    c.args(["merge-base", "--is-ancestor", a, b]);
    c.stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

fn zstd_available() -> bool {
    Command::new("zstd").arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

/// The tree of `commit` under `subdir` as `<out_dir>/<prefix>.tar.zst` with every path under `<prefix>/`
/// (`git archive <commit>:<subdir> --prefix <prefix>/`), or `.tar.gz` where this computer has no zstd.
/// An archive already made for the same commit is reused.
pub fn archive(repo: &Path, commit: &str, subdir: &str, prefix: &str, out_dir: &Path) -> Result<PathBuf> {
    let commit = rev_ok(commit)?;
    if !prefix.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) {
        return Err(Error::Other(format!("odd prefix {prefix}")));
    }
    std::fs::create_dir_all(out_dir)?;
    let zst = zstd_available();
    let out = out_dir.join(format!("{prefix}.{}", if zst { "tar.zst" } else { "tar.gz" }));
    let stamp = out.with_extension("commit");
    if out.is_file() && std::fs::read_to_string(&stamp).map(|s| s.trim() == commit).unwrap_or(false) {
        return Ok(out);
    }
    let tmp = out_dir.join(format!(".{prefix}.part"));
    let _ = std::fs::remove_file(&tmp);
    let tree = format!("{commit}:{}", subdir.trim_end_matches('/'));
    if zst {
        let mut g = git(repo);
        g.args(["archive", "--format=tar", &format!("--prefix={prefix}/"), &tree]).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = g.spawn().map_err(|e| Error::Coded("git.missing", e.to_string()))?;
        let pipe = child.stdout.take().ok_or_else(|| Error::Other("git archive".into()))?;
        let z = Command::new("zstd").args(["-q", "-T0", "-6", "-o"]).arg(&tmp).stdin(pipe).stderr(Stdio::piped()).output().map_err(|e| Error::Other(format!("zstd: {e}")))?;
        let g = child.wait_with_output().map_err(|e| Error::Other(e.to_string()))?;
        if !g.status.success() {
            let _ = std::fs::remove_file(&tmp);
            return Err(Error::Coded("git.failed", String::from_utf8_lossy(&g.stderr).trim().to_string()));
        }
        if !z.status.success() {
            let _ = std::fs::remove_file(&tmp);
            return Err(Error::Other(format!("zstd: {}", String::from_utf8_lossy(&z.stderr).trim())));
        }
    } else {
        let mut g = git(repo);
        g.args(["archive", "--format=tar.gz", &format!("--prefix={prefix}/"), "-o"]).arg(&tmp).arg(&tree);
        run(g)?;
    }
    std::fs::rename(&tmp, &out)?;
    std::fs::write(&stamp, commit)?;
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A small repository with BASIR's layout and two commits.
    pub fn make_repo(dir: &Path) -> (String, String) {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir.join("moj/Basir_HIL/config")).unwrap();
        let g = |args: &[&str]| {
            let o = Command::new("git").arg("-C").arg(dir).args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]).args(args).output().unwrap();
            assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
            String::from_utf8_lossy(&o.stdout).trim().to_string()
        };
        g(&["init", "-q", "-b", "main"]);
        let w = |rel: &str, t: &str| {
            let p = dir.join("moj/Basir_HIL").join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, t).unwrap();
        };
        w("CMakeLists.txt", "generic\n");
        w("deploy/CMakeLists.jetson.txt", "jetson\n");
        w("run_basir_hil.sh", "#!/bin/bash\nCONFIG=\"$BASE_DIR/config/serial_hil_imx_flight.cfg\"\n");
        w("config/serial_hil_imx_flight.cfg", "[map]\nlens_cx = 700\n");
        w("config/serial_hil_python_like.cfg", "[streamer]\nport = /dev/ttyTHS0\n");
        w("src/main.cpp", "int main(){}\n");
        std::fs::write(dir.join("README.md"), "outside the code\n").unwrap();
        g(&["add", "-A"]);
        g(&["commit", "-q", "-m", "first"]);
        let a = g(&["rev-parse", "HEAD"]);
        w("config/serial_hil_imx_flight.cfg", "[map]\nlens_cx = 700\n\n[poori]\nenabled = false\nbaud = 115200\n");
        w("src/main.cpp", "int main(){return 0;}\n");
        g(&["add", "-A"]);
        g(&["commit", "-q", "-m", "second: poori"]);
        let b = g(&["rev-parse", "HEAD"]);
        (a, b)
    }

    #[test]
    fn a_repository_read_with_git() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let d = std::env::temp_dir().join(format!("station-git-{}", std::process::id()));
        let (a, b) = make_repo(&d);
        let i = info(&d, SUBDIR);
        assert!(i.ok, "{:?}", i.error);
        assert_eq!(i.default.as_ref().unwrap().commit, b);
        assert_eq!(i.default.as_ref().unwrap().refs, vec!["main"]);
        assert_eq!(i.recent.len(), 2);
        assert_eq!(i.recent[0].subject, "second: poori");
        assert_eq!(resolve(&d, &a[..9]).unwrap().commit, a);
        assert!(resolve(&d, "--upload-pack=x").is_err());
        assert!(resolve(&d, "nope").is_err());
        let t = tree(&d, &b, SUBDIR).unwrap();
        assert!(t.contains_key("config/serial_hil_imx_flight.cfg") && t.contains_key("deploy/CMakeLists.jetson.txt"));
        assert!(!t.keys().any(|k| k.contains("README")));
        assert_eq!(t["run_basir_hil.sh"].mode, "100644");
        let mut ch = changed(&d, &a, &b, SUBDIR).unwrap();
        ch.sort();
        assert_eq!(ch, vec!["config/serial_hil_imx_flight.cfg", "src/main.cpp"]);
        assert!(String::from_utf8(show(&d, &b, SUBDIR, "config/serial_hil_imx_flight.cfg").unwrap()).unwrap().contains("[poori]"));
        assert!(show(&d, &b, SUBDIR, "../README.md").is_err());
        assert!(is_ancestor(&d, &a, &b) && !is_ancestor(&d, &b, &a));
        let out = d.join("out");
        let arc = archive(&d, &b, SUBDIR, &format!("Basir_HIL_{}", &b[..7]), &out).unwrap();
        let list = Command::new("tar").arg(if arc.extension().is_some_and(|e| e == "zst") { "--zstd" } else { "-z" }).arg("-tf").arg(&arc).output().unwrap();
        let list = String::from_utf8_lossy(&list.stdout);
        assert!(list.lines().any(|l| l == format!("Basir_HIL_{}/config/serial_hil_imx_flight.cfg", &b[..7])), "{list}");
        assert!(!list.contains("README.md"));
        let again = archive(&d, &b, SUBDIR, &format!("Basir_HIL_{}", &b[..7]), &out).unwrap();
        assert_eq!(arc, again);
        let _ = std::fs::remove_dir_all(&d);
    }
}
