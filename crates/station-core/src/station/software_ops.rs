//! Putting BASIR on a new board by copying it from a board that runs it: the build the service runs,
//! the runtime libraries (TensorRT, CUDA, cuDNN, OpenCV), ONNX Runtime, the LoMa engines and the
//! service units. A copy of a working, tested installation is how vns-03 and vns-devkit were set up
//! in about twenty minutes; building on the board takes longer and fails in more ways.
//!
//! Board to board goes through this computer as one tar stream (`maptransfer`), so it works from
//! Windows and needs no keys between the boards. The units go into /etc with sudo on the target. The copied
//! build's config folder ends with its two configs (`configs::after_install`).

use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::sync::watch;

use super::{Link, Station};
use crate::error::{Error, Result};
use crate::maptransfer::{self, Side, Spec};
use crate::ssh::{shell_quote, Credential, Session};

const MOJ_PARTS: [&str; 5] = ["runtime_libs", "libs", "LoMa", "gdal_dev", "switch_basir.sh"];
const UNITS: [&str; 2] = ["basir-hil.service", "basir-bridge.service"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SoftwarePlan {
    pub from: String,
    pub to: String,
    pub moj: String,
    pub build: String,
    /// Folders and files under `moj` that go across.
    pub entries: Vec<String>,
    pub units: Vec<String>,
    pub bytes: u64,
    pub free: Option<u64>,
    /// The target already has this build (it is kept as `<build>.prev_<time>`).
    pub replaces: bool,
    pub same_l4t: bool,
    pub from_l4t: Option<String>,
    pub to_l4t: Option<String>,
    /// The calibration label of the config that comes with the build (the source camera's).
    pub label: Option<String>,
}

impl Station {
    async fn ssh_of(&self, key: &str) -> Result<(Arc<Session>, Option<String>)> {
        let b = self.board(key).await?;
        let r = match &*b.link.lock().await {
            Link::Ssh { session, cred, .. } => (session.clone(), if let Credential::Password(p) = cred { Some(p.clone()) } else { None }),
            Link::Demo(_) => return Err(Error::Other("demo".into())),
        };
        Ok(r)
    }

    /// The one-time setup checklist of a board, from what is known of it.
    pub async fn setup(&self, key: &str) -> Result<crate::setup::Setup> {
        let r = self.board(key).await?.data.lock().await.merged.clone().ok_or_else(|| Error::NotConnected(key.into()))?;
        Ok(crate::setup::checklist(&r, crate::probe::now_unix()))
    }

    /// What a copy of BASIR from `from` to `to` would carry.
    pub async fn software_plan(&self, from: &str, to: &str) -> Result<SoftwarePlan> {
        if from == to {
            return Err(Error::Other("same_side".into()));
        }
        let src = self.board(from).await?.data.lock().await.merged.clone().ok_or_else(|| Error::NotConnected(from.into()))?;
        let dst = self.board(to).await?.data.lock().await.merged.clone().ok_or_else(|| Error::NotConnected(to.into()))?;
        let active = crate::derive::active_build(&src).ok_or_else(|| Error::Other("no_service_build".into()))?;
        let build = active.unit_build.clone().ok_or_else(|| Error::Other("no_service_build".into()))?;
        let b = src.build(&build).ok_or_else(|| Error::NotFound(build.clone()))?;
        let real = b.real.clone().unwrap_or_else(|| b.path.clone());
        let (moj, name) = real.rsplit_once('/').map(|(a, n)| (a.to_string(), n.to_string())).ok_or_else(|| Error::Other(format!("odd build path {real}")))?;
        let have: Vec<String> = src.data.as_ref().and_then(|d| d.moj.iter().find(|m| m.path == moj)).map(|m| m.entries.iter().map(|e| e.name.clone()).collect()).unwrap_or_default();
        let mut entries = vec![name.clone()];
        entries.extend(MOJ_PARTS.iter().filter(|p| have.iter().any(|h| h == *p)).map(|p| p.to_string()));
        let (session, _) = self.ssh_of(from).await?;
        let du = session
            .exec(&format!("cd {} && du -sbc -- {} 2>/dev/null | tail -1", shell_quote(&moj), entries.iter().map(|e| shell_quote(e)).collect::<Vec<_>>().join(" ")), None, Duration::from_secs(180))
            .await?;
        let bytes = du.stdout_text().split_whitespace().next().and_then(|v| v.parse().ok()).unwrap_or(0);
        let free = dst.health.as_ref().and_then(|h| h.disks.iter().find(|d| d.mount == "/")).map(|d| d.avail);
        let replaces = dst.build(&name).is_some();
        let from_l4t = src.identity.as_ref().and_then(|i| i.l4t.clone());
        let to_l4t = dst.identity.as_ref().and_then(|i| i.l4t.clone());
        let label = active.config_label.clone();
        let units = UNITS.iter().filter(|u| src.unit(u).map(|x| x.installed()).unwrap_or(false)).map(|u| u.to_string()).collect();
        Ok(SoftwarePlan { from: from.into(), to: to.into(), moj, build: name, entries, units, bytes, free, replaces, same_l4t: from_l4t.is_some() && from_l4t == to_l4t, from_l4t, to_l4t, label })
    }

    /// Copy BASIR as planned; progress arrives as `map_copy` events with the returned id. The
    /// target's service is switched to the copied build and restarted at the end.
    pub async fn start_software_copy(self: &Arc<Self>, plan: SoftwarePlan, sudo_password: Option<String>, use_login_password: bool) -> Result<String> {
        let (src, _) = self.ssh_of(&plan.from).await?;
        let (dst, login) = self.ssh_of(&plan.to).await?;
        let pw = sudo_password.filter(|s| !s.is_empty()).or(if use_login_password { login } else { None }).ok_or(Error::NeedSudo)?;
        // sudo works before anything is moved
        let t = dst.exec("sudo -S -p '' true", Some(format!("{pw}\n").as_bytes()), Duration::from_secs(20)).await?;
        if !t.ok() {
            return Err(Error::SudoRejected);
        }
        if let Some(free) = plan.free {
            if plan.bytes + (1 << 30) > free {
                return Err(Error::Other(format!("no_space:{}:{free}", plan.bytes)));
            }
        }
        let id = crate::fleet::new_id();
        let (tx, rx) = watch::channel(false);
        self.map_copies.lock().await.insert(id.clone(), tx);
        let me = self.clone();
        let task = id.clone();
        tokio::spawn(async move {
            let events = me.events.clone();
            let report = move |p: &maptransfer::Progress| events.map_copy(p);
            let moj = shell_quote(&plan.moj);
            let stamp = crate::probe::now_unix() as u64;
            let fail = |p: &mut maptransfer::Progress, e: String| {
                p.state = "failed".into();
                p.error = Some(e);
            };
            // 1. an older copy of the same build is kept, not overwritten
            if plan.replaces {
                let b = shell_quote(&plan.build);
                let _ = dst.exec(&format!("cd {moj} && mv {b} {b}.prev_{stamp}"), None, Duration::from_secs(60)).await;
            }
            let _ = dst.exec(&format!("mkdir -p {moj}"), None, Duration::from_secs(20)).await;
            // 2. the files
            let spec = Spec {
                id: task.clone(),
                src: Side::Board { session: src.clone(), root: plan.moj.clone() },
                dst: Side::Board { session: dst.clone(), root: plan.moj.clone() },
                files: plan.entries.clone(),
                est_bytes: plan.bytes,
                fix_meta: false,
                meta_zooms: None,
                mode: maptransfer::Mode::Raw,
                overwrite: false,
            };
            let mut p = maptransfer::run(spec, rx, &report).await;
            if p.state == "done" {
                // 3. the units, into /etc on the target (sudo reads its password line, tar gets the rest)
                if let Err(e) = copy_units(&src, &dst, &plan.units, &pw).await {
                    fail(&mut p, e.to_string());
                }
            }
            if p.state == "done" {
                // 4. the service runs the copied build, at boot too
                let link = format!("cd {moj} && ln -sfn {} Basir_HIL && echo \"$(date '+%F %T') -> {} (copied by BASIR Station)\" >> basir_symlink_history.txt", shell_quote(&plan.build), plan.build);
                let r = dst.exec(&link, None, Duration::from_secs(30)).await;
                let units = plan.units.join(" ");
                let cmd = format!("sudo -S -p '' -- sh -c {}", shell_quote(&format!("systemctl daemon-reload && systemctl enable {units} && {{ {}; }}", crate::actions::restart_bridge_and_basir())));
                let s = dst.exec(&cmd, Some(format!("{pw}\n").as_bytes()), Duration::from_secs(120)).await;
                match (r, s) {
                    (Ok(a), Ok(b)) if a.ok() && b.ok() => {
                        // the copied build brings the source board's whole config folder: two configs stay
                        let configs = match crate::configs::after_install(&dst, None, &plan.build, "station").await {
                            Ok(o) => format!(" · configs: {} + {}, {} set aside", o.flight.unwrap_or_else(|| "-".into()), o.hil.map(|h| format!("{} ({h})", crate::configs::HIL_NAME)).unwrap_or_else(|| format!("no serial HIL ({})", o.hil_why.unwrap_or_default())), o.archived),
                            Err(e) => {
                                tracing::warn!("configs after the copy: {e}");
                                String::new()
                            }
                        };
                        p.meta = Some(format!("Basir_HIL -> {}{configs}", plan.build));
                    }
                    (Ok(a), Ok(b)) => fail(&mut p, format!("{} {}", a.stderr_text(), b.stderr_text()).trim().to_string()),
                    (Err(e), _) | (_, Err(e)) => fail(&mut p, e.to_string()),
                }
            }
            tracing::info!(id = %task, state = %p.state, bytes = p.bytes, error = ?p.error, "software copy finished");
            report(&p);
            me.map_copies.lock().await.remove(&task);
            if let Ok(b) = me.board(&plan.to).await {
                if let Ok(snap) = me.refresh_board(&b, true).await {
                    me.events.snapshot(&plan.to, &snap);
                }
            }
        });
        Ok(id)
    }
}

async fn copy_units(src: &Session, dst: &Session, units: &[String], pw: &str) -> Result<()> {
    if units.is_empty() {
        return Ok(());
    }
    let list = units.iter().map(|u| shell_quote(&format!("etc/systemd/system/{u}"))).collect::<Vec<_>>().join(" ");
    let mut from = src.spawn(&format!("tar -C / -cf - {list}")).await?;
    from.close_stdin().await?;
    let mut to = dst.spawn("sudo -S -p '' tar -C / -xf -").await?;
    let mut w = to.stdin();
    let io = |e: std::io::Error| Error::Ssh(e.to_string());
    w.write_all(format!("{pw}\n").as_bytes()).await.map_err(io)?;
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
