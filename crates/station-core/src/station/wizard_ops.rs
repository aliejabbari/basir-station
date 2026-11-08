//! The new-board wizard's operations: the flash kit (found, checked or prepared from the archives),
//! the board in recovery mode, its address, the flash itself followed line by line, the board's first
//! boot, the camera driver, BASIR from a software copy on this computer, the DEM, and the wizard's
//! own memory. Root work on this computer is a generated script run through `pkexec`
//! (`rootjob`); work on the board goes through actions (plan, confirm, run) or the verified copies.

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

use super::{Link, Station};
use crate::actions::Plan;
use crate::camera_driver::{self, BootFacts};
use crate::discovery::{self, AddrCheck};
use crate::error::{Error, Result};
use crate::flash::{self, FlashRequest, RecoveryDevice};
use crate::kit::{self, ArchiveSet, Carrier, KitCheck, PreparePlan, PrepareRequest};
use crate::maptransfer::{self, Mode, Side, Spec};
use crate::restore::{self, ArchivePlan, LocalArchive};
use crate::rootjob::{self, JobProgress, Runner};
use crate::ssh::{shell_quote, Credential, Session};
use crate::wizard::WizardState;

fn other(e: impl std::fmt::Display) -> Error {
    Error::Other(e.to_string())
}

/// `10.0.0.3/24` or `10.0.0.3` -> (address, prefix).
fn ip_of(s: &str) -> Result<(Ipv4Addr, u8)> {
    if s.contains('/') {
        flash::parse_ip_cidr(s).map_err(Error::Other)
    } else {
        s.trim().parse::<Ipv4Addr>().map(|ip| (ip, 24)).map_err(|_| Error::Other(format!("not an IPv4 address: {s}")))
    }
}

impl Station {
    async fn session_of(&self, key: &str) -> Result<(Arc<Session>, Option<String>)> {
        let b = self.board(key).await?;
        let r = match &*b.link.lock().await {
            Link::Ssh { session, cred, .. } => (session.clone(), if let Credential::Password(p) = cred { Some(p.clone()) } else { None }),
            Link::Demo(_) => return Err(Error::Other("demo".into())),
        };
        Ok(r)
    }

    // ─────────────────────────── the kit ───────────────────────────

    /// Is this `Linux_for_Tegra` (or the folder holding one) ready to flash `carrier`?
    pub async fn kit_check(&self, path: String, carrier: Carrier) -> Result<Option<KitCheck>> {
        tokio::task::spawn_blocking(move || kit::check(Path::new(&path), carrier)).await.map_err(other)
    }

    /// The kits on this computer (the known places and `extra`), each checked for `carrier`.
    pub async fn kit_find(&self, extra: Vec<String>, carrier: Carrier) -> Result<Vec<KitCheck>> {
        tokio::task::spawn_blocking(move || {
            let extra: Vec<PathBuf> = extra.into_iter().map(PathBuf::from).collect();
            flash::find_l4t_dirs(&extra).into_iter().map(|k| kit::evaluate(k, carrier)).collect()
        })
        .await
        .map_err(other)
    }

    /// The archives a kit for `carrier` is made from, in `dir`; `md5` reads each once.
    pub async fn kit_archives(&self, dir: String, carrier: Carrier, md5: bool) -> Result<ArchiveSet> {
        tokio::task::spawn_blocking(move || kit::find_archives(Path::new(&dir), carrier, md5)).await.map_err(other)
    }

    /// The script that prepares (or carries on preparing) a kit; the archives' md5 is checked first.
    pub async fn kit_prepare_plan(&self, req: PrepareRequest) -> Result<PreparePlan> {
        tokio::task::spawn_blocking(move || {
            let set = kit::find_archives(&req.archives_dir, req.carrier, true);
            kit::prepare_plan(&req, &set).map_err(|e| Error::Coded("plan.invalid", e))
        })
        .await
        .map_err(other)?
    }

    /// Prepare the kit as root (pkexec); progress arrives as `root_job` events with the returned id.
    pub async fn kit_prepare_start(self: &Arc<Self>, req: PrepareRequest) -> Result<String> {
        let plan = self.kit_prepare_plan(req).await?;
        let dir = rootjob::script_dir(self.data_dir());
        let path = dir.join(&plan.script_name);
        write_script(&dir, &path, plan.script.as_bytes())?;
        self.start_root_job("kit", path).await
    }

    /// Flash the board as root (pkexec), following the script and `l4t_initrd_flash.sh`.
    pub async fn flash_start(self: &Arc<Self>, req: FlashRequest) -> Result<String> {
        if !flash::supported() {
            return Err(Error::Coded("flash.unsupported", "flashing needs an Ubuntu x86_64 computer".into()));
        }
        let kitdir = flash::inspect_l4t(&req.l4t_dir).ok_or_else(|| Error::Other(format!("not a Linux_for_Tegra folder: {}", req.l4t_dir.display())))?;
        let mut plan = flash::plan(&req, &kitdir).map_err(|e| Error::Coded("plan.invalid", e))?;
        plan.set_password(req.password.clone());
        let dir = rootjob::script_dir(self.data_dir());
        let script = flash::write_script(&plan, &dir)?;
        tracing::info!(host = %plan.hostname, ip = %plan.ip, "flash started through pkexec");
        self.start_root_job("flash", script).await
    }

    async fn start_root_job(self: &Arc<Self>, kind: &str, script: PathBuf) -> Result<String> {
        if !rootjob::pkexec_available() {
            return Err(Error::Coded("flash.no_pkexec", "pkexec is not installed".into()));
        }
        if self.root_jobs.lock().await.values().any(|j| j.state == "running") {
            return Err(Error::Coded("job.busy", "another root job is running".into()));
        }
        let id = crate::fleet::new_id();
        let me = self.clone();
        let kind = kind.to_string();
        let id2 = id.clone();
        self.root_jobs.lock().await.insert(id.clone(), JobProgress { id: id.clone(), kind: kind.clone(), state: "running".into(), ..Default::default() });
        tokio::spawn(async move {
            let me2 = me.clone();
            let report = Arc::new(move |p: &JobProgress| {
                me2.events.root_job(p);
                if let Ok(mut g) = me2.root_jobs.try_lock() {
                    g.insert(p.id.clone(), p.clone());
                }
            });
            let p = rootjob::run(&id2, &kind, &script, Runner::Pkexec, report).await;
            tracing::info!(id = %id2, kind = %kind, state = %p.state, error = ?p.error, "root job finished");
            me.root_jobs.lock().await.insert(id2.clone(), p);
        });
        Ok(id)
    }

    pub async fn root_job(&self, id: &str) -> Option<JobProgress> {
        let j = self.root_jobs.lock().await.get(id).cloned();
        match j {
            Some(j) => Some(j),
            // the set-up jobs on a board report the same way
            None => self.provision_job(id).await,
        }
    }

    /// Jetsons in recovery mode on this computer's USB (cheap: sysfs only).
    pub async fn recovery_devices(&self) -> Vec<RecoveryDevice> {
        tokio::task::spawn_blocking(flash::find_recovery_devices).await.unwrap_or_default()
    }

    // ─────────────────────────── the address ───────────────────────────

    /// Is anything at `ip_cidr` already, and does a saved board use it?
    pub async fn check_addr(&self, ip_cidr: &str) -> Result<(AddrCheck, Vec<String>)> {
        let (ip, prefix) = ip_of(ip_cidr)?;
        let c = discovery::check_addr(ip, prefix, Duration::from_millis(900)).await;
        let f = self.fleet.lock().await;
        let mut known: Vec<String> = f.data.profiles.iter().filter(|p| p.host == ip.to_string()).map(|p| p.name.clone()).collect();
        if let Some(serial) = f.data.addresses.get(&format!("{ip}:22")) {
            let host = f.data.boards.get(serial).and_then(|b| b.hostname.clone()).unwrap_or_default();
            known.push(format!("{host} ({serial})"));
        }
        known.dedup();
        Ok((c, known))
    }

    /// The board answers on SSH at `ip` (it booted after the flash).
    pub async fn ssh_ready(&self, ip: &str) -> Result<Option<String>> {
        let (ip, _) = ip_of(ip)?;
        Ok(discovery::ssh_ready(ip, 22, Duration::from_millis(1500)).await)
    }

    // ─────────────────────────── the camera driver ───────────────────────────

    /// The plan for `Action::InstallCameraDriver`: the board's boot set-up first (read-only).
    pub(super) async fn plan_camera_driver(&self, key: &str, carrier: &str) -> Result<Plan> {
        let b = self.board(key).await?;
        let full = b.data.lock().await.full.clone().ok_or_else(|| Error::NotConnected(key.into()))?;
        let (session, _) = self.session_of(key).await?;
        let out = session.exec("python3 -I -B -", Some(camera_driver::FACTS_SCRIPT.as_bytes()), Duration::from_secs(60)).await?;
        let facts: BootFacts = serde_json::from_slice(&out.stdout).map_err(|_| Error::Other(format!("boot facts: {}", out.stderr_text().trim())))?;
        let plan = camera_driver::plan(&full, carrier, &facts)?;
        b.plans.lock().await.insert(plan.id.clone(), plan.clone());
        Ok(plan)
    }

    // ─────────────────────────── BASIR from a copy on this computer ───────────────────────────

    pub async fn local_archives(&self, extra: Vec<String>) -> Vec<LocalArchive> {
        let extra: Vec<PathBuf> = extra.into_iter().map(PathBuf::from).collect();
        tokio::task::spawn_blocking(move || restore::find_local(&extra)).await.unwrap_or_default()
    }

    /// What restoring `archive` on board `to` would do.
    pub async fn archive_plan(&self, to: &str, archive: &str) -> Result<ArchivePlan> {
        let a = restore::describe(Path::new(archive)).ok_or_else(|| Error::NotFound(archive.into()))?;
        let r = self.board(to).await?.data.lock().await.merged.clone().ok_or_else(|| Error::NotConnected(to.into()))?;
        let id = r.identity.clone().unwrap_or_default();
        let user = id.user.clone().unwrap_or_else(|| "vns".into());
        let home = id.home.clone().unwrap_or_else(|| format!("/home/{user}"));
        let remote_path = format!("{}/basir_incoming/{}", home.trim_end_matches('/'), a.name);
        restore::plain_path(&remote_path)?;
        let free = r.health.as_ref().and_then(|h| h.disks.iter().find(|d| d.mount == "/")).map(|d| d.avail);
        let units = "basir-bridge.service basir-hil.service";
        Ok(ArchivePlan {
            to: to.into(),
            need: a.size.saturating_mul(4),
            commands: restore::commands(&remote_path, units),
            archive: a,
            user,
            home,
            remote_path,
            free,
            same_l4t_hint: id.l4t.clone(),
        })
    }

    /// Restore BASIR from the archive as planned; progress arrives as `map_copy` events with the id.
    pub async fn start_archive_copy(self: &Arc<Self>, plan: ArchivePlan, sudo_password: Option<String>, use_login_password: bool) -> Result<String> {
        let (session, login) = self.session_of(&plan.to).await?;
        let pw = sudo_password.filter(|s| !s.is_empty()).or(if use_login_password { login } else { None }).ok_or(Error::NeedSudo)?;
        let t = session.exec("sudo -S -p '' true", Some(format!("{pw}\n").as_bytes()), Duration::from_secs(20)).await?;
        if !t.ok() {
            return Err(Error::SudoRejected);
        }
        if let Some(free) = plan.free {
            if plan.need > free {
                return Err(Error::Other(format!("no_space:{}:{free}", plan.need)));
            }
        }
        let id = crate::fleet::new_id();
        let (tx, rx) = watch::channel(false);
        self.map_copies.lock().await.insert(id.clone(), tx);
        let me = self.clone();
        let spec = restore::Spec {
            id: id.clone(),
            archive: plan.archive.clone(),
            remote_path: plan.remote_path.clone(),
            root: "/".into(),
            user: plan.user.clone(),
            root_access: restore::Root::Sudo(pw),
            enable_units: true,
            delete_archive: true,
            stamp: format!("{}", crate::probe::now_unix() as u64),
        };
        let to = plan.to.clone();
        tokio::spawn(async move {
            let events = me.events.clone();
            let report = move |p: &maptransfer::Progress| events.map_copy(p);
            let p = restore::run(&session, spec, rx, &report).await;
            tracing::info!(id = %p.id, state = %p.state, error = ?p.error, "software restore finished");
            me.map_copies.lock().await.remove(&p.id);
            if let Ok(b) = me.board(&to).await {
                if let Ok(snap) = me.refresh_board(&b, true).await {
                    me.events.snapshot(&to, &snap);
                }
            }
        });
        Ok(id)
    }

    // ─────────────────────────── the DEM ───────────────────────────

    /// Where a DEM goes on the board: the folder of the active config's `map.dem_path`, else
    /// `~/Desktop/moj/data/map/DEM`.
    pub async fn dem_dir(&self, to: &str) -> Result<String> {
        let r = self.board(to).await?.data.lock().await.merged.clone().ok_or_else(|| Error::NotConnected(to.into()))?;
        let from_cfg = crate::derive::active_build(&r)
            .and_then(|a| crate::warnings::active_config(&r, Some(&a)).and_then(|c| c.kv.clone()))
            .and_then(|kv| kv.get("map.dem_path").cloned())
            .and_then(|p| p.rsplit_once('/').map(|(d, _)| d.to_string()))
            .filter(|d| d.starts_with('/'));
        let home = r.identity.as_ref().and_then(|i| i.home.clone()).unwrap_or_else(|| "/home/vns".into());
        Ok(from_cfg.unwrap_or_else(|| format!("{}/Desktop/moj/data/map/DEM", home.trim_end_matches('/'))))
    }

    /// Copy one DEM file from this computer to the board (md5-verified, renamed into place only when
    /// whole). Returns the copy's id (progress as `map_copy` events) and the file's path on the board.
    pub async fn start_dem_copy(self: &Arc<Self>, to: &str, local: &str) -> Result<(String, String)> {
        let src = PathBuf::from(local);
        let md = std::fs::metadata(&src).map_err(|e| Error::Other(format!("{local}: {e}")))?;
        let name = src.file_name().map(|n| n.to_string_lossy().to_string()).ok_or_else(|| Error::Other(local.into()))?;
        let parent = src.parent().map(Path::to_path_buf).ok_or_else(|| Error::Other(local.into()))?;
        let dir = self.dem_dir(to).await?;
        restore::plain_path(&dir)?;
        let (session, _) = self.session_of(to).await?;
        let mk = session.exec(&format!("mkdir -p {}", shell_quote(&dir)), None, Duration::from_secs(20)).await?;
        if !mk.ok() {
            return Err(Error::Other(mk.stderr_text()));
        }
        let id = crate::fleet::new_id();
        let (tx, rx) = watch::channel(false);
        self.map_copies.lock().await.insert(id.clone(), tx);
        let spec = Spec {
            id: id.clone(),
            src: Side::Local(parent),
            dst: Side::Board { session, root: dir.clone() },
            files: vec![name.clone()],
            est_bytes: md.len(),
            fix_meta: false,
            meta_zooms: None,
            mode: Mode::Files,
            overwrite: true,
        };
        let me = self.clone();
        let key = to.to_string();
        tokio::spawn(async move {
            let events = me.events.clone();
            let report = move |p: &maptransfer::Progress| events.map_copy(p);
            let p = maptransfer::run(spec, rx, &report).await;
            report(&p);
            me.map_copies.lock().await.remove(&p.id);
            if let Ok(b) = me.board(&key).await {
                if let Ok(snap) = me.refresh_board(&b, true).await {
                    me.events.snapshot(&key, &snap);
                }
            }
        });
        Ok((id, format!("{dir}/{name}")))
    }

    // ─────────────────────────── the wizard's memory ───────────────────────────

    pub async fn wizard_list(&self) -> Vec<WizardState> {
        self.wizards.lock().await.list()
    }

    pub async fn wizard_save(&self, w: WizardState) -> Result<WizardState> {
        self.wizards.lock().await.upsert(w, crate::probe::now_unix())
    }

    pub async fn wizard_delete(&self, id: &str) -> Result<()> {
        self.wizards.lock().await.remove(id).map(|_| ())
    }
}

/// A root script, owner-only (0700): it runs as root, so nobody else may change it.
fn write_script(dir: &Path, path: &Path, body: &[u8]) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let _ = std::fs::remove_file(path);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o700);
    }
    use std::io::Write;
    let mut f = o.open(path)?;
    f.write_all(body)?;
    f.sync_all()?;
    Ok(())
}
