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
use tokio::sync::watch;

use super::{Link, Station};
use crate::error::{Error, Result};
use crate::maptransfer;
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
        let spec = crate::software_copy::CopySpec {
            id: id.clone(),
            src,
            dst,
            src_moj: plan.moj.clone(),
            dst_moj: plan.moj.clone(),
            build: plan.build.clone(),
            entries: plan.entries.clone(),
            units: plan.units.clone(),
            bytes: plan.bytes,
            replaces: plan.replaces,
            root: crate::restore::Root::Sudo(pw),
            src_fs: "/".into(),
            dst_fs: "/".into(),
        };
        tokio::spawn(async move {
            let events = me.events.clone();
            let report = move |p: &maptransfer::Progress| events.map_copy(p);
            let p = crate::software_copy::run(spec, rx, &report).await;
            tracing::info!(id = %task, state = %p.state, bytes = p.bytes, error = ?p.error, "software copy finished");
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
