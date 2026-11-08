//! BASIR copied from a board that runs it to another board (the Software page's "copy BASIR from another
//! board", `Station::start_software_copy`): the build the service runs, the runtime libraries and the service
//! units, through this computer as one tar stream; then the target's `Basir_HIL` link, its units, and its
//! config folder down to the flight config and the serial-HIL config made from it (`configs::after_install`).
//!
//! Each side's folder (`<moj>`) and the target's filesystem root are part of the spec, so a test runs it between
//! two folders of this computer with the root steps as the login user.

use std::sync::Arc;
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::sync::watch;

use crate::error::{Error, Result};
use crate::maptransfer::{self, Progress, Side, Spec};
use crate::restore::Root;
use crate::ssh::{shell_quote, Session};

#[derive(Clone)]
pub struct CopySpec {
    pub id: String,
    pub src: Arc<Session>,
    pub dst: Arc<Session>,
    /// The folder holding the builds on each board, as it is opened there (`/home/vns/Desktop/moj`).
    pub src_moj: String,
    pub dst_moj: String,
    /// The build and the other entries of `<moj>` that go across.
    pub build: String,
    pub entries: Vec<String>,
    pub units: Vec<String>,
    pub bytes: u64,
    /// The target has this build already: it is kept as `<build>.prev_<time>`.
    pub replaces: bool,
    /// How the target's root steps (the units in /etc, systemctl) run.
    pub root: Root,
    /// The filesystems' roots the board paths lie under: `/` on boards; folders in tests.
    pub src_fs: String,
    pub dst_fs: String,
}

fn fail(p: &mut Progress, e: String) {
    p.state = "failed".into();
    p.error = Some(e);
}

/// What the configs step says, for the copy's last line.
pub fn configs_line(o: &crate::configs::Outcome) -> String {
    format!(
        " · configs: {} + {}, {} set aside",
        o.flight.clone().unwrap_or_else(|| "-".into()),
        o.hil.as_ref().map(|h| format!("{} ({h})", crate::configs::HIL_NAME)).unwrap_or_else(|| format!("no serial HIL ({})", o.hil_why.clone().unwrap_or_default())),
        o.archived
    )
}

/// Copy as specified; the returned progress is the last one reported.
pub async fn run(spec: CopySpec, cancel: watch::Receiver<bool>, report: &(dyn Fn(&Progress) + Send + Sync)) -> Progress {
    let dst = spec.dst.clone();
    let src = spec.src.clone();
    let moj = shell_quote(&spec.dst_moj);
    let stamp = crate::probe::now_unix() as u64;
    // 1. an older copy of the same build is kept, not overwritten
    if spec.replaces {
        let b = shell_quote(&spec.build);
        let _ = dst.exec(&format!("cd {moj} && mv {b} {b}.prev_{stamp}"), None, Duration::from_secs(60)).await;
    }
    let _ = dst.exec(&format!("mkdir -p {moj}"), None, Duration::from_secs(20)).await;
    // 2. the files
    let ts = Spec {
        id: spec.id.clone(),
        src: Side::Board { session: src.clone(), root: spec.src_moj.clone() },
        dst: Side::Board { session: dst.clone(), root: spec.dst_moj.clone() },
        files: spec.entries.clone(),
        est_bytes: spec.bytes,
        fix_meta: false,
        meta_zooms: None,
        mode: maptransfer::Mode::Raw,
        overwrite: false,
    };
    let mut p = maptransfer::run(ts, cancel, report).await;
    if p.state == "done" {
        // 3. the units, into /etc on the target (sudo reads its password line, tar gets the rest)
        if let Err(e) = copy_units(&src, &dst, &spec).await {
            fail(&mut p, e.to_string());
        }
    }
    if p.state == "done" {
        // 4. the service runs the copied build, at boot too
        let link = format!("cd {moj} && ln -sfn {} Basir_HIL && echo \"$(date '+%F %T') -> {} (copied by BASIR Station)\" >> basir_symlink_history.txt", shell_quote(&spec.build), spec.build);
        let r = dst.exec(&link, None, Duration::from_secs(30)).await;
        let units = spec.units.join(" ");
        let s = match &spec.root {
            Root::Sudo(pw) if !spec.units.is_empty() => {
                let cmd = format!("sudo -S -p '' -- sh -c {}", shell_quote(&format!("systemctl daemon-reload && systemctl enable {units} && {{ {}; }}", crate::actions::restart_bridge_and_basir())));
                dst.exec(&cmd, Some(format!("{pw}\n").as_bytes()), Duration::from_secs(120)).await.map(|o| (o.ok(), o.stderr_text()))
            }
            // no units to start, or a test (the root steps as the login user, no systemd)
            _ => Ok((true, String::new())),
        };
        match (r, s) {
            (Ok(a), Ok((true, _))) if a.ok() => {
                // 5. the copied build brings the source board's whole config folder: two configs stay
                let fake = (spec.dst_fs.trim_end_matches('/') != "").then(|| spec.dst_fs.trim_end_matches('/').to_string());
                let line = match crate::configs::after_install(&dst, fake, &spec.build, "station").await {
                    Ok(o) => configs_line(&o),
                    Err(e) => {
                        tracing::warn!("configs after the copy: {e}");
                        String::new()
                    }
                };
                p.meta = Some(format!("Basir_HIL -> {}{line}", spec.build));
            }
            (Ok(a), Ok((_, e))) => fail(&mut p, format!("{} {e}", a.stderr_text()).trim().to_string()),
            (Err(e), _) | (_, Err(e)) => fail(&mut p, e.to_string()),
        }
    }
    report(&p);
    p
}

async fn copy_units(src: &Session, dst: &Session, spec: &CopySpec) -> Result<()> {
    if spec.units.is_empty() {
        return Ok(());
    }
    let list = spec.units.iter().map(|u| shell_quote(&format!("etc/systemd/system/{u}"))).collect::<Vec<_>>().join(" ");
    let from_root = if spec.src_fs.is_empty() { "/".to_string() } else { spec.src_fs.clone() };
    let to_root = if spec.dst_fs.is_empty() { "/".to_string() } else { spec.dst_fs.clone() };
    let mut from = src.spawn(&format!("tar -C {} -cf - {list}", shell_quote(&from_root))).await?;
    from.close_stdin().await?;
    let (cmd, pw) = match &spec.root {
        Root::Sudo(pw) => (format!("sudo -S -p '' tar -C {} -xf -", shell_quote(&to_root)), Some(pw.clone())),
        Root::AsUser => (format!("tar -C {} -xf -", shell_quote(&to_root)), None),
    };
    let mut to = dst.spawn(&cmd).await?;
    let mut w = to.stdin();
    let io = |e: std::io::Error| Error::Ssh(e.to_string());
    if let Some(pw) = pw {
        w.write_all(format!("{pw}\n").as_bytes()).await.map_err(io)?;
    }
    while let Some(chunk) = from.next_stdout().await {
        w.write_all(&chunk).await.map_err(io)?;
    }
    w.flush().await.map_err(io)?;
    drop(w);
    to.close_stdin().await?;
    match (from.exit, to.finish().await) {
        (Some(0), Some(0)) => Ok(()),
        (a, b) => Err(Error::Other(format!("units ({a:?}/{b:?}): {} {}", from.stderr_text(), to.stderr_text()))),
    }
}
