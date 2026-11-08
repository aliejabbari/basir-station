//! The new-board wizard's set-up operations on a connected board (`provisioner` does the work; this
//! takes what the probe knows, keeps the plans until the operator confirms them, runs the jobs and
//! reports them as `root_job` events): the camera's GStreamer plugins, a real capture, BASIR's latest
//! code built on the board, the switch to it and back, what a restore left behind, the final check.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde::Serialize;

use super::{Link, Station};
use crate::board_tools::{Store, ToolFile};
use crate::derive::{self, SERVICE};
use crate::error::{Error, Result};
use crate::gitsrc::{self, RepoInfo};
use crate::model::ProbeReport;
use crate::provision::{self, CameraFacts, ConfigPaths, NotOwned, ReadyItem, RestartLoop};
use crate::provisioner::{self as pv, BuildInputs, BuildPlan, CameraPlan, CameraSoftware, Capture, CleanupOutcome, CleanupPlan, OldBuild, Report, Sessions, Sudo, SwitchPlan};
use crate::rootjob::JobProgress;
use crate::ssh::{Credential, Session};

#[derive(Default)]
pub(super) struct ProvisionState {
    camera: HashMap<String, CameraPlan>,
    build: HashMap<String, BuildPlan>,
    switch: HashMap<String, SwitchPlan>,
    cleanup: HashMap<String, CleanupPlan>,
    jobs: HashMap<String, JobProgress>,
    job_board: HashMap<String, String>,
}

/// The wizard's last check of a board.
#[derive(Debug, Clone, Serialize)]
pub struct FinalCheck {
    pub items: Vec<ReadyItem>,
    pub ready: bool,
    pub camera: Option<CameraFacts>,
    pub restart_loop: Option<RestartLoop>,
    pub not_owned: Vec<NotOwned>,
}

/// The active config's paths and why BASIR may be restarting.
#[derive(Debug, Clone, Serialize)]
pub struct PathsView {
    #[serde(flatten)]
    pub paths: ConfigPaths,
    pub restart_loop: Option<RestartLoop>,
}

const UNITS: [&str; 2] = ["basir-bridge.service", "basir-hil.service"];

fn units_of(r: &ProbeReport) -> Vec<String> {
    let mut v: Vec<String> = UNITS.iter().filter(|u| r.unit(u).is_some_and(|x| x.installed())).map(|u| u.to_string()).collect();
    // the old station's agent is restarted only where it is installed and running (switch_basir.sh of old
    // archives restarts it unconditionally and stops at a board without it)
    if r.unit("basir-agent.service").is_some_and(|u| u.installed() && u.is_active()) {
        v.push("basir-agent.service".into());
    }
    v
}

fn link_dir(r: &ProbeReport, moj: &str) -> String {
    derive::active_build(r).and_then(|a| a.via_symlink.and(a.unit_dir)).unwrap_or_else(|| format!("{moj}/Basir_HIL"))
}

impl Station {
    async fn prov_link(&self, key: &str) -> Result<(Arc<Session>, Option<String>)> {
        let b = self.board(key).await?;
        let r = match &*b.link.lock().await {
            Link::Ssh { session, cred, .. } => (session.clone(), if let Credential::Password(p) = cred { Some(p.clone()) } else { None }),
            Link::Demo(_) => return Err(Error::Coded("demo", "a demo board cannot be set up".into())),
        };
        Ok(r)
    }

    /// The board's session for every call of a long job (it changes when the link is re-made).
    fn prov_sessions(self: &Arc<Self>, key: &str) -> Sessions {
        let me = self.clone();
        let key = key.to_string();
        Arc::new(move || {
            let me = me.clone();
            let key = key.clone();
            Box::pin(async move { me.prov_link(&key).await.map(|(s, _)| s) })
        })
    }

    async fn prov_sudo(&self, key: &str, sudo_password: Option<String>, use_login_password: bool) -> Result<Sudo> {
        let (_, login) = self.prov_link(key).await?;
        let pw = sudo_password.filter(|s| !s.is_empty()).or(if use_login_password { login } else { None }).ok_or(Error::NeedSudo)?;
        Ok(Sudo::Password(pw))
    }

    async fn prov_report(&self, key: &str) -> Result<ProbeReport> {
        self.board(key).await?.data.lock().await.merged.clone().ok_or_else(|| Error::NotConnected(key.into()))
    }

    /// Where the board tools are: the Station's own copy and the installer's.
    pub fn tool_store(&self, bundled: Option<PathBuf>) -> Store {
        Store::new(self.data_dir(), bundled)
    }

    pub async fn board_tools(&self, bundled: Option<PathBuf>) -> Vec<ToolFile> {
        let st = self.tool_store(bundled);
        tokio::task::spawn_blocking(move || st.list()).await.unwrap_or_default()
    }

    pub async fn board_tools_import(&self, path: String) -> Result<ToolFile> {
        let st = self.tool_store(None);
        tokio::task::spawn_blocking(move || st.import(std::path::Path::new(&path))).await.map_err(|e| Error::Other(e.to_string()))?
    }

    pub async fn board_tools_download(&self, names: Vec<String>) -> Result<Vec<ToolFile>> {
        self.tool_store(None).download(&names).await
    }

    fn job_report(self: &Arc<Self>) -> Report {
        let me = self.clone();
        Arc::new(move |p: &JobProgress| {
            me.events.root_job(p);
            if let Ok(mut g) = me.provision.try_lock() {
                g.jobs.insert(p.id.clone(), p.clone());
            }
        })
    }

    async fn job_free(&self, key: &str) -> Result<()> {
        let g = self.provision.lock().await;
        let busy = g.job_board.iter().any(|(id, k)| k == key && g.jobs.get(id).is_some_and(|j| j.state == "running"));
        if busy {
            return Err(Error::Coded("job.busy", "a set-up job is running on this board".into()));
        }
        Ok(())
    }

    /// Run a job in the background; the board is looked at afresh when it ends.
    async fn spawn_job<F>(self: &Arc<Self>, key: &str, id: &str, fut: F)
    where
        F: std::future::Future<Output = JobProgress> + Send + 'static,
    {
        {
            let mut g = self.provision.lock().await;
            g.job_board.insert(id.to_string(), key.to_string());
            g.jobs.insert(id.to_string(), JobProgress { id: id.into(), state: "running".into(), started_unix: crate::probe::now_unix(), ..Default::default() });
        }
        let me = self.clone();
        let key = key.to_string();
        tokio::spawn(async move {
            let p = fut.await;
            tracing::info!(board = %key, id = %p.id, kind = %p.kind, state = %p.state, error = ?p.error, "set-up job finished");
            me.provision.lock().await.jobs.insert(p.id.clone(), p);
            if let Ok(b) = me.board(&key).await {
                if let Ok(snap) = me.refresh_board(&b, true).await {
                    me.events.snapshot(&key, &snap);
                }
            }
        });
    }

    pub async fn provision_job(&self, id: &str) -> Option<JobProgress> {
        self.provision.lock().await.jobs.get(id).cloned()
    }

    // ─────────────────────────── the camera ───────────────────────────

    pub async fn camera_software(&self, key: &str, bundled: Option<PathBuf>) -> Result<CameraSoftware> {
        let (s, _) = self.prov_link(key).await?;
        pv::camera_software(&s, &self.tool_store(bundled)).await
    }

    pub async fn camera_software_plan(&self, key: &str, bundled: Option<PathBuf>) -> Result<CameraPlan> {
        let (s, _) = self.prov_link(key).await?;
        let r = self.prov_report(key).await?;
        let restart = r.unit(SERVICE).is_some_and(|u| u.installed() && (u.is_active() || u.is_enabled() || u.active.as_deref() == Some("activating")));
        let plan = pv::plan_camera(&s, &self.tool_store(bundled), key, restart).await?;
        self.provision.lock().await.camera.insert(plan.id.clone(), plan.clone());
        Ok(plan)
    }

    pub async fn camera_software_start(self: &Arc<Self>, key: &str, plan_id: &str, sudo_password: Option<String>, use_login_password: bool) -> Result<String> {
        let sudo = self.prov_sudo(key, sudo_password, use_login_password).await?;
        self.job_free(key).await?;
        let plan = self.provision.lock().await.camera.remove(plan_id).ok_or_else(|| Error::NotFound(format!("plan {plan_id}")))?;
        let (s, _) = self.prov_link(key).await?;
        sudo.check(&s).await?;
        let id = plan.id.clone();
        let fut = pv::run_camera(self.prov_sessions(key), plan, sudo, self.job_report());
        self.spawn_job(key, &id, fut).await;
        Ok(id)
    }

    /// One frame from the camera (what holds it is stopped for that moment).
    pub async fn camera_capture_test(&self, key: &str, sudo_password: Option<String>, use_login_password: bool) -> Result<Capture> {
        let sudo = self.prov_sudo(key, sudo_password, use_login_password).await?;
        let (s, _) = self.prov_link(key).await?;
        sudo.check(&s).await?;
        let r = self.prov_report(key).await?;
        let user = r.identity.as_ref().and_then(|i| i.user.clone()).unwrap_or_else(|| s.target.user.clone());
        let holders: Vec<String> = ["basir-hil.service", "camera_logger.service"]
            .iter()
            .filter(|u| r.unit(u).is_some_and(|x| x.is_active() || x.active.as_deref() == Some("activating")))
            .map(|u| u.to_string())
            .collect();
        if self.camera_running(key).await.is_some() {
            return Err(Error::Coded("capture.camera_page", "the camera page holds the camera".into()));
        }
        pv::capture(&s, &user, &holders, &sudo).await
    }

    // ─────────────────────────── BASIR built on the board ───────────────────────────

    /// The local repository's branches and commits (default `/home/jabbari/BASIR_HIL`).
    pub async fn code_info(&self, repo: Option<String>) -> RepoInfo {
        let repo = PathBuf::from(repo.filter(|r| !r.trim().is_empty()).unwrap_or_else(|| gitsrc::DEFAULT_REPO.into()));
        tokio::task::spawn_blocking(move || gitsrc::info(&repo, gitsrc::SUBDIR)).await.unwrap_or_default()
    }

    /// The plan for building `rev` (the tip of `main` when None) on the board, switching to it after when asked.
    pub async fn build_plan(&self, key: &str, repo: Option<String>, rev: Option<String>, switch_after: bool, bundled: Option<PathBuf>) -> Result<BuildPlan> {
        let (s, _) = self.prov_link(key).await?;
        let r = self.prov_report(key).await?;
        let repo = PathBuf::from(repo.filter(|r| !r.trim().is_empty()).unwrap_or_else(|| gitsrc::DEFAULT_REPO.into()));
        let rev = rev.filter(|r| !r.trim().is_empty()).unwrap_or_else(|| gitsrc::DEFAULT_BRANCH.into());
        let commit = {
            let (repo, rev) = (repo.clone(), rev.clone());
            tokio::task::spawn_blocking(move || gitsrc::resolve(&repo, &rev)).await.map_err(|e| Error::Other(e.to_string()))??
        };
        let id = r.identity.as_ref();
        let home = id.and_then(|i| i.home.clone()).unwrap_or_else(|| format!("/home/{}", s.target.user));
        let user = id.and_then(|i| i.user.clone()).unwrap_or_else(|| s.target.user.clone());
        let a = derive::active_build(&r);
        let old = a.as_ref().and_then(|a| a.unit_build.as_deref()).and_then(|n| r.build(n)).map(|b| OldBuild {
            name: b.name.clone(),
            dir: b.real.clone().unwrap_or_else(|| b.path.clone()),
            commit: b.commit(),
            ld_paths: b.run_script.as_ref().map(|rs| rs.ld_paths.clone()).unwrap_or_default(),
        });
        let moj = old
            .as_ref()
            .and_then(|o| o.dir.rsplit_once('/').map(|(d, _)| d.to_string()))
            .unwrap_or_else(|| format!("{}/Desktop/moj", home.trim_end_matches('/')));
        let name = format!("Basir_HIL_{}", commit.short);
        let existing = r.build(&name).map(|b| {
            let active = a.as_ref().and_then(|a| a.unit_build.as_deref()) == Some(name.as_str());
            (active, b.deployed_commit.clone().or_else(|| b.commit()), b.main_binary().is_some_and(|x| x.exec && x.size > 0))
        });
        let units_list: Vec<crate::model::Unit> = UNITS.iter().filter_map(|u| r.unit(u).cloned()).collect();
        let inp = BuildInputs {
            key: key.into(),
            repo,
            commit,
            old,
            moj: moj.clone(),
            user,
            existing,
            units: units_of(&r),
            logs: pv::service_logs(&units_list, &link_dir(&r, &moj)),
            switch_after,
            jobs: 5,
            cache_dir: self.data_dir().join("build-src"),
            store: Some(self.tool_store(bundled)),
            // the new build ends with two configs: its flight config and the serial-HIL config made from it
            configs: crate::configs::build_inputs(&r),
        };
        let plan = pv::plan_build(&s, inp).await?;
        self.provision.lock().await.build.insert(plan.id.clone(), plan.clone());
        Ok(plan)
    }

    pub async fn build_start(self: &Arc<Self>, key: &str, plan_id: &str, sudo_password: Option<String>, use_login_password: bool) -> Result<String> {
        let sudo = self.prov_sudo(key, sudo_password, use_login_password).await?;
        self.job_free(key).await?;
        let plan = self.provision.lock().await.build.get(plan_id).cloned().ok_or_else(|| Error::NotFound(format!("plan {plan_id}")))?;
        if !plan.problems.is_empty() {
            return Err(Error::Coded("plan.blocked", plan.problems.iter().map(|p| p.code.clone()).collect::<Vec<_>>().join(",")));
        }
        let (s, _) = self.prov_link(key).await?;
        sudo.check(&s).await?;
        self.provision.lock().await.build.remove(plan_id);
        let id = plan.id.clone();
        tracing::info!(board = key, commit = %plan.commit.short, state = %plan.state, "board build started");
        let fut = pv::run_build(self.prov_sessions(key), plan, sudo, self.job_report());
        self.spawn_job(key, &id, fut).await;
        Ok(id)
    }

    /// The plan for making the service run `to_build` (another build, or back to the one before).
    pub async fn switch_plan(&self, key: &str, to_build: &str) -> Result<SwitchPlan> {
        let r = self.prov_report(key).await?;
        let (s, _) = self.prov_link(key).await?;
        let a = derive::active_build(&r).ok_or_else(|| Error::NotFound("basir-hil.service".into()))?;
        let b = r.build(to_build).ok_or_else(|| Error::NotFound(format!("build {to_build}")))?;
        let mut problems = Vec::new();
        if a.unit_build.as_deref() == Some(to_build) {
            problems.push(provision::note("switch.already", serde_json::json!({"build": to_build})));
        }
        if !b.main_binary().is_some_and(|x| x.exec && x.size > 0) {
            problems.push(provision::note("switch.no_binary", serde_json::json!({"build": to_build})));
        }
        if a.via_symlink.is_none() {
            problems.push(provision::note("switch.not_symlink", serde_json::json!({"dir": a.unit_dir})));
        }
        let to_dir = b.real.clone().unwrap_or_else(|| b.path.clone());
        let moj = to_dir.rsplit_once('/').map(|(d, _)| d.to_string()).unwrap_or_default();
        let units_list: Vec<crate::model::Unit> = UNITS.iter().filter_map(|u| r.unit(u).cloned()).collect();
        let units = units_of(&r);
        let logs = pv::service_logs(&units_list, &link_dir(&r, &moj));
        let id = r.identity.as_ref();
        let mut notes = Vec::new();
        if units.iter().any(|u| u == "basir-bridge.service") && pv::bridge_fast_on_board(&s, &to_dir).await == Some(false) {
            notes.push(provision::note("build.bridge_slow_stop", serde_json::json!({"build": to_build})));
        }
        let mut restart = Vec::new();
        if units.iter().any(|u| u == "basir-bridge.service") {
            restart.push(provision::bridge_restart_cmd("basir-bridge.service"));
        }
        let others: Vec<&str> = units.iter().map(|u| u.as_str()).filter(|u| *u != "basir-bridge.service").collect();
        if !others.is_empty() {
            restart.push(format!("systemctl restart {}", others.join(" ")));
        }
        let plan = SwitchPlan {
            id: crate::fleet::new_id(),
            key: key.into(),
            commands: vec![
                format!("touch {to_build}/{} (as the user)", logs.join(" ")),
                format!("ln -s {to_build} Basir_HIL.station-new && mv -T Basir_HIL.station-new Basir_HIL"),
                format!("sudo sh -c '{}'", restart.join("; ")),
                "readlink /proc/$(systemctl show -p MainPID --value basir-hil)/exe".into(),
            ],
            notes,
            moj,
            from: a.unit_build.clone(),
            to: to_build.into(),
            to_dir,
            units,
            logs,
            user: id.and_then(|i| i.user.clone()).unwrap_or_else(|| s.target.user.clone()),
            home: id.and_then(|i| i.home.clone()).unwrap_or_default(),
            note: "switched by BASIR Station".into(),
            problems,
        };
        self.provision.lock().await.switch.insert(plan.id.clone(), plan.clone());
        Ok(plan)
    }

    pub async fn switch_start(self: &Arc<Self>, key: &str, plan_id: &str, sudo_password: Option<String>, use_login_password: bool) -> Result<String> {
        let sudo = self.prov_sudo(key, sudo_password, use_login_password).await?;
        self.job_free(key).await?;
        let plan = self.provision.lock().await.switch.remove(plan_id).ok_or_else(|| Error::NotFound(format!("plan {plan_id}")))?;
        let (s, _) = self.prov_link(key).await?;
        sudo.check(&s).await?;
        let id = plan.id.clone();
        let fut = pv::run_switch(self.prov_sessions(key), plan, sudo, self.job_report());
        self.spawn_job(key, &id, fut).await;
        Ok(id)
    }

    /// Restart BASIR's services and follow them up (the final check's fix).
    pub async fn services_restart(self: &Arc<Self>, key: &str, sudo_password: Option<String>, use_login_password: bool) -> Result<String> {
        let sudo = self.prov_sudo(key, sudo_password, use_login_password).await?;
        self.job_free(key).await?;
        let r = self.prov_report(key).await?;
        let (s, _) = self.prov_link(key).await?;
        sudo.check(&s).await?;
        let expect = derive::active_build(&r).and_then(|a| a.unit_build).and_then(|n| r.build(&n).map(|b| b.real.clone().unwrap_or_else(|| b.path.clone())));
        let id = crate::fleet::new_id();
        let fut = pv::run_restart(self.prov_sessions(key), id.clone(), units_of(&r), expect, sudo, self.job_report());
        self.spawn_job(key, &id, fut).await;
        Ok(id)
    }

    /// CMake into ~/tools on the board without a build (the build job does it by itself when it needs it).
    pub async fn cmake_install(&self, key: &str, bundled: Option<PathBuf>) -> Result<(String, String)> {
        let (s, _) = self.prov_link(key).await?;
        pv::install_cmake(&s, &self.tool_store(bundled)).await
    }

    // ─────────────────────────── after the restore ───────────────────────────

    pub async fn cleanup_plan(&self, key: &str) -> Result<CleanupPlan> {
        let (s, _) = self.prov_link(key).await?;
        let plan = pv::plan_cleanup(&s, key).await?;
        self.provision.lock().await.cleanup.insert(plan.id.clone(), plan.clone());
        Ok(plan)
    }

    pub async fn cleanup_run(&self, key: &str, plan_id: &str, only: Option<Vec<String>>, sudo_password: Option<String>, use_login_password: bool) -> Result<CleanupOutcome> {
        let sudo = self.prov_sudo(key, sudo_password, use_login_password).await?;
        let plan = self.provision.lock().await.cleanup.remove(plan_id).ok_or_else(|| Error::NotFound(format!("plan {plan_id}")))?;
        let (s, _) = self.prov_link(key).await?;
        let out = pv::run_cleanup(&s, &plan, only.as_deref(), &sudo).await?;
        if let Ok(b) = self.board(key).await {
            if let Ok(snap) = self.refresh_board(&b, true).await {
                self.events.snapshot(key, &snap);
            }
        }
        Ok(out)
    }

    pub async fn owners_check(&self, key: &str) -> Result<Vec<NotOwned>> {
        let (s, _) = self.prov_link(key).await?;
        let r = self.prov_report(key).await?;
        let user = r.identity.as_ref().and_then(|i| i.user.clone()).unwrap_or_else(|| s.target.user.clone());
        pv::not_owned(&s, &user).await
    }

    pub async fn owners_fix(&self, key: &str, paths: Vec<String>, sudo_password: Option<String>, use_login_password: bool) -> Result<Vec<NotOwned>> {
        let sudo = self.prov_sudo(key, sudo_password, use_login_password).await?;
        let (s, _) = self.prov_link(key).await?;
        let r = self.prov_report(key).await?;
        let user = r.identity.as_ref().and_then(|i| i.user.clone()).unwrap_or_else(|| s.target.user.clone());
        pv::fix_owners(&s, &user, &paths, &sudo).await
    }

    // ─────────────────────────── maps, DEM, the final check ───────────────────────────

    pub async fn config_paths(&self, key: &str) -> Result<PathsView> {
        let r = self.prov_report(key).await?;
        Ok(PathsView { paths: provision::config_paths(&r), restart_loop: provision::restart_loop(&r) })
    }

    /// The board looked at afresh, its camera software and folders read, every item judged.
    pub async fn final_check(&self, key: &str, expect: Option<String>) -> Result<FinalCheck> {
        let b = self.board(key).await?;
        let snap = self.refresh_board(&b, true).await?;
        self.events.snapshot(key, &snap);
        let r = self.prov_report(key).await?;
        let (camera, not_owned) = match self.prov_link(key).await {
            Ok((s, _)) => {
                let user = r.identity.as_ref().and_then(|i| i.user.clone()).unwrap_or_else(|| s.target.user.clone());
                let cam = pv::camera_software(&s, &self.tool_store(None)).await.ok().map(|c| c.facts);
                let no = pv::not_owned(&s, &user).await.ok();
                (cam, no)
            }
            Err(_) => (None, None),
        };
        let items = provision::final_check(&r, camera.as_ref(), not_owned.as_deref(), expect.as_deref().filter(|e| !e.is_empty()), crate::probe::now_unix());
        Ok(FinalCheck { ready: provision::ready(&items), restart_loop: provision::restart_loop(&r), not_owned: not_owned.unwrap_or_default(), camera, items })
    }
}
