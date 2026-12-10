//! BASIR Station HIL (`field`): the board found on 10.0.0.2–4 and opened by itself, its datasets read in the
//! background, and the one switch. The board it opens is an ordinary board of the station (key `FIELD_KEY`): the
//! same refresh loop, reconnects and probes as every board; only what the field edition may do with it is narrower.

use std::net::Ipv4Addr;

use super::*;
use crate::configs;
use crate::discovery::{BoardNet, Iface};
use crate::field::{self, Area, FieldBoard, FieldConfig, FieldView, SwitchRequest};
use crate::model::HilDatasets;

/// The station's key for the field edition's board.
pub const FIELD_KEY: &str = "field";

#[derive(Default)]
pub(crate) struct FieldOps {
    cfg: Option<FieldConfig>,
    board: Option<FieldBoard>,
    /// The datasets read on the board, with the serial of the board they were read on.
    datasets: Option<(Option<String>, HilDatasets)>,
    datasets_error: Option<ErrorInfo>,
    /// Reads of the datasets started and finished (a newer read replaces an older one).
    started: u64,
    finished: u64,
    switching: bool,
    /// One search at a time: a second one waits for the first, then finds its board connected.
    search: Arc<Mutex<()>>,
}

/// What a search found.
#[derive(Debug, Clone, Serialize)]
pub struct FieldSearch {
    /// The wired Ethernet links on 10.0.0.0/24 it went out through; none: nothing was tried.
    pub links: Vec<LocalNet>,
    /// This computer's interfaces, judged (why there was no search).
    pub ifaces: Vec<Iface>,
    pub searched: bool,
    /// The addresses it tries.
    pub hosts: Vec<String>,
    /// Every SSH server that answered there, opened or not.
    pub boards: Vec<FieldBoard>,
    /// The board it opened: the only one that answered and let it in.
    pub connected: Option<FieldView>,
}

/// How a switch went.
#[derive(Debug, Clone, Serialize)]
pub struct SwitchOutcome {
    /// The serial-HIL config was written and BASIR restarted.
    pub ok: bool,
    pub from: Option<String>,
    pub to: String,
    pub name: String,
    pub area: Option<Area>,
    /// Where the config's old text was kept.
    pub backup: Option<String>,
    /// basir-hil was restarted (with sudo) after the write.
    pub restarted: bool,
    /// BASIR came up again on the new dataset; none: not waited for.
    pub verified: Option<bool>,
    pub frames_loaded: Option<u64>,
    /// BASIR's last error line when it did not come up.
    pub basir_error: Option<String>,
    pub error: Option<ErrorInfo>,
    pub view: Option<FieldView>,
}

fn who() -> String {
    format!("station-hil@{}", std::env::var("HOSTNAME").or_else(|_| std::env::var("COMPUTERNAME")).unwrap_or_else(|_| "pc".into()))
}

impl Station {
    /// The addresses and passwords BASIR Station HIL tries (the field build gives them once, at start).
    pub async fn field_configure(&self, cfg: FieldConfig) {
        self.field.lock().await.cfg = Some(cfg);
    }

    async fn field_cfg(&self) -> Result<FieldConfig> {
        self.field.lock().await.cfg.clone().ok_or_else(|| Error::Coded("field.not_configured", "BASIR Station HIL was given no board addresses".into()))
    }

    /// This computer's wired Ethernet links on 10.0.0.0/24 (none asked for in a loopback test).
    pub async fn field_net(&self) -> Result<BoardNet> {
        let cfg = self.field_cfg().await?;
        Ok(Self::field_links(&cfg).await)
    }

    async fn field_links(cfg: &FieldConfig) -> BoardNet {
        if !cfg.wired_only {
            return BoardNet::default();
        }
        tokio::task::spawn_blocking(discovery::board_net).await.unwrap_or_default()
    }

    /// Look for the board: SSH on 10.0.0.2–4 through the wired port, each answering server opened with this
    /// computer's keys, then the candidate passwords, and named. With `auto`, the board is connected when it is the
    /// only one that let the station in. Connected already: that board, nothing searched.
    pub async fn field_search(self: &Arc<Self>, auto: bool) -> Result<FieldSearch> {
        let cfg = self.field_cfg().await?;
        let one = self.field.lock().await.search.clone();
        let _one = one.lock().await;
        let hosts = cfg.hosts.iter().map(|h| h.to_string()).collect();
        if let Some(v) = self.field_state().await {
            return Ok(FieldSearch { links: vec![], ifaces: vec![], searched: false, hosts, boards: vec![v.board.clone()], connected: Some(v) });
        }
        let net = Self::field_links(&cfg).await;
        let mut out = FieldSearch { links: net.links.clone(), ifaces: net.ifaces.clone(), searched: false, hosts, boards: vec![], connected: None };
        let jobs: Vec<(Ipv4Addr, Option<LocalNet>)> = if cfg.wired_only {
            field::targets(&cfg.hosts, &net.links).into_iter().map(|(ip, l)| (ip, Some(l))).collect()
        } else {
            cfg.hosts.iter().map(|ip| (*ip, None)).collect()
        };
        if jobs.is_empty() {
            return Ok(out);
        }
        out.searched = true;
        let (_keep, rx) = watch::channel(false);
        let found = discovery::scan_targets(jobs.clone(), cfg.port, Duration::from_millis(900), 3, |_, _| {}, rx).await;
        let keys = cfg.keys();
        let opts = field::login_options();
        let tries = found.iter().filter(|f| f.banner.is_some()).map(|f| {
            let via = jobs.iter().find(|(ip, _)| *ip == f.ip).and_then(|(_, l)| l.clone());
            let (keys, passwords, opts) = (&keys, &cfg.passwords, &opts);
            async move {
                let mut b = FieldBoard { ip: f.ip.to_string(), port: f.port, ..Default::default() };
                match field::login(f.ip, f.port, via.as_ref(), keys, passwords, opts).await {
                    Ok((s, cred)) => {
                        let (hostname, serial, model) = field::identify(&s).await;
                        b.hostname = hostname;
                        b.serial = serial;
                        b.model = model;
                        b.auth = Some(field::auth_name(&cred));
                        (b, Some((s, cred)))
                    }
                    Err(e) => {
                        tracing::info!(ip = %f.ip, "field: an SSH server that does not let the station in: {e}");
                        b.error = Some(e.info());
                        (b, None)
                    }
                }
            }
        });
        let mut opened = Vec::new();
        for (b, s) in futures::future::join_all(tries).await {
            out.boards.push(b.clone());
            if let Some((s, cred)) = s {
                opened.push((b, s, cred));
            }
        }
        out.boards.sort_by_key(|b| b.ip.parse::<Ipv4Addr>().map(u32::from).unwrap_or(0));
        if auto && opened.len() == 1 {
            let (b, s, cred) = opened.pop().expect("one board");
            match self.field_attach(b.clone(), s, cred, &cfg).await {
                Ok(v) => out.connected = Some(v),
                Err(e) => {
                    for x in out.boards.iter_mut().filter(|x| x.ip == b.ip) {
                        x.error = Some(e.info());
                    }
                }
            }
        } else {
            for (_, s, _) in opened {
                s.close().await;
            }
        }
        Ok(out)
    }

    /// Open the board at `ip` (one of the field addresses only): keys first, then the candidate passwords.
    pub async fn field_connect(self: &Arc<Self>, ip: Ipv4Addr) -> Result<FieldView> {
        self.field_connect_with_password(ip, None).await
    }

    /// Use the operator's password for this connection and its reconnects.
    pub async fn field_connect_with_password(self: &Arc<Self>, ip: Ipv4Addr, password: Option<String>) -> Result<FieldView> {
        let search = self.field.lock().await.search.clone();
        let _guard = search.lock().await;
        let cfg = self.field_cfg().await?;
        if !cfg.hosts.contains(&ip) {
            let list: Vec<String> = cfg.hosts.iter().map(|h| h.to_string()).collect();
            return Err(Error::Coded("field.not_a_board_address", format!("{ip} is not a board address ({})", list.join(", "))));
        }
        let via = if cfg.wired_only {
            let net = Self::field_links(&cfg).await;
            let t = field::targets(&[ip], &net.links).into_iter().next().map(|(_, l)| l);
            Some(t.ok_or_else(|| Error::Coded("field.no_link", "no wired Ethernet port of this computer has an address in 10.0.0.0/24".into()))?)
        } else {
            None
        };
        let (keys, passwords) = match password {
            Some(password) => (vec![], vec![password]),
            None => (cfg.keys(), cfg.passwords.clone()),
        };
        let (s, cred) = field::login(ip, cfg.port, via.as_ref(), &keys, &passwords, &field::login_options()).await?;
        let (hostname, serial, model) = field::identify(&s).await;
        let b = FieldBoard { ip: ip.to_string(), port: cfg.port, hostname, serial, model, auth: Some(field::auth_name(&cred)), error: None };
        self.field_attach(b, s, cred, &cfg).await
    }

    /// The opened board becomes the station's `FIELD_KEY` board: a full look (no hashing), the refresh loop, and the
    /// datasets read in the background.
    async fn field_attach(self: &Arc<Self>, board: FieldBoard, session: ssh::Session, cred: Credential, cfg: &FieldConfig) -> Result<FieldView> {
        let mut req = Request::full();
        req.deep = false;
        req.root = cfg.root.clone();
        req.budget_s = 30.0;
        let out = match probe::run(&session, &req).await {
            Ok(o) => o,
            Err(e) => {
                session.close().await;
                return Err(e);
            }
        };
        self.disconnect(FIELD_KEY).await;
        let target = session.target.clone();
        let snap = snapshot::build(out.report.clone(), None, out.station_mid_unix);
        let b = self.insert_board(FIELD_KEY, Link::Ssh { session: Arc::new(session), target, cred }, out.report, snap, cfg.root.clone()).await;
        self.spawn_refresher(b);
        {
            let mut f = self.field.lock().await;
            f.board = Some(board.clone());
            f.datasets = None;
            f.datasets_error = None;
        }
        tracing::info!(ip = %board.ip, hostname = ?board.hostname, serial = ?board.serial, auth = ?board.auth, "field: connected");
        self.field_load_datasets().await;
        self.field_state().await.ok_or_else(|| Error::NotConnected(FIELD_KEY.into()))
    }

    /// Read the board's datasets again, in the background (`FieldView::datasets_loading` meanwhile).
    async fn field_load_datasets(self: &Arc<Self>) {
        let n = {
            let mut f = self.field.lock().await;
            f.started += 1;
            f.started
        };
        let me = self.clone();
        tokio::spawn(async move {
            let mut req = Request::extras();
            req.sections = ["identity", "services", "builds", "data", "runs", "hil_datasets"].iter().map(|s| s.to_string()).collect();
            req.budget_s = 120.0;
            let r = me.extras(FIELD_KEY, req).await;
            let mut f = me.field.lock().await;
            if f.started != n {
                return;
            }
            f.finished = n;
            match r {
                Ok(r) => {
                    let n_ds = r.hil_datasets.as_ref().map(|h| h.datasets.len()).unwrap_or(0);
                    tracing::info!(datasets = n_ds, "field: the board's datasets read");
                    f.datasets = Some((r.identity.and_then(|i| i.serial), r.hil_datasets.unwrap_or_default()));
                    f.datasets_error = r.errors.get("hil_datasets").map(|e| ErrorInfo { code: "probe.failed", message: e.clone() });
                }
                Err(e) => {
                    tracing::warn!("field: the datasets could not be read: {e}");
                    f.datasets_error = Some(e.info());
                }
            }
        });
    }

    /// The connected board as the field edition shows it; none: no board.
    pub async fn field_state(self: &Arc<Self>) -> Option<FieldView> {
        let b = self.boards.read().await.get(FIELD_KEY).cloned()?;
        let merged = b.data.lock().await.merged.clone()?;
        let (v, stale) = {
            let f = self.field.lock().await;
            let board = f.board.clone()?;
            let serial = merged.identity.as_ref().and_then(|i| i.serial.clone());
            // datasets read on another board (swapped onto the address since) are not this one's
            let own = f.datasets.as_ref().filter(|(s, _)| s.is_none() || serial.is_none() || *s == serial);
            let mut v = field::view(&merged, own.map(|(_, h)| h), board, b.link_state());
            v.datasets_loading = f.started != f.finished;
            v.datasets_error = f.datasets_error.clone();
            v.switching = f.switching;
            (v, f.datasets.is_some() && own.is_none() && f.started == f.finished)
        };
        if stale {
            self.field_load_datasets().await;
        }
        Some(v)
    }

    /// Look at the board again now, and read its datasets again.
    pub async fn field_refresh(self: &Arc<Self>) -> Result<FieldView> {
        let b = self.board(FIELD_KEY).await?;
        let snap = self.refresh_board(&b, true).await?;
        self.events.snapshot(FIELD_KEY, &snap);
        self.field_load_datasets().await;
        self.field_state().await.ok_or_else(|| Error::NotConnected(FIELD_KEY.into()))
    }

    /// Only the current Flight process's read-only frame index is eligible.
    pub async fn field_frame(&self, previous: &str) -> Result<serde_json::Value> {
        let b = self.board(FIELD_KEY).await?;
        let session = match &*b.link.lock().await {
            Link::Ssh { session, .. } => session.clone(),
            _ => return Ok(serde_json::Value::Null),
        };
        let flight = {
            let data = b.data.lock().await;
            let Some(report) = &data.merged else { return Ok(serde_json::Value::Null) };
            if field::mode(report).0 != field::Mode::Flight {
                return Ok(serde_json::Value::Null);
            }
            configs::board_roles(report).and_then(|r| r.flight).map(|f| f.path)
        };
        let Some(path) = flight else { return Ok(serde_json::Value::Null) };
        if previous.len() > 256 { return Ok(serde_json::Value::Null); }
        let cmd = format!("python3 -B - {} {}", ssh::shell_quote(&path), ssh::shell_quote(previous));
        let script = include_bytes!("../../../../probe/field_frame.py");
        let reply = session.exec(&cmd, Some(script), Duration::from_secs(6)).await?;
        serde_json::from_slice(&reply.stdout).map_err(|e| Error::Other(e.to_string()))
    }

    /// Let the board go (back to searching).
    pub async fn field_disconnect(&self) {
        self.disconnect(FIELD_KEY).await;
        let mut f = self.field.lock().await;
        f.board = None;
        f.datasets = None;
        f.datasets_error = None;
    }

    /// The one function: point the serial-HIL config at `req`'s dataset and restart BASIR on it (`field` module
    /// documentation). Read-only boards and unusable datasets are refused before anything is written; sudo's
    /// password is known before the config is written.
    pub async fn field_switch(self: &Arc<Self>, req: SwitchRequest) -> Result<SwitchOutcome> {
        let cfg = self.field_cfg().await?;
        let b = self.board(FIELD_KEY).await?;
        {
            let mut f = self.field.lock().await;
            if f.switching {
                return Err(Error::Coded("field.busy", "a switch is running".into()));
            }
            f.switching = true;
        }
        let r = self.field_switch_on(&cfg, &b, &req).await;
        self.field.lock().await.switching = false;
        if let Err(e) = &r {
            tracing::warn!(dataset = %req.data_file, "field: switch refused or failed: {e}");
        }
        r
    }

    async fn field_switch_on(self: &Arc<Self>, cfg: &FieldConfig, b: &Arc<Board>, req: &SwitchRequest) -> Result<SwitchOutcome> {
        let (session, cred) = match &*b.link.lock().await {
            Link::Ssh { session, cred, .. } => (session.clone(), cred.clone()),
            Link::Demo(_) => return Err(Error::Other("a demo board cannot be changed".into())),
        };
        let prev = b.data.lock().await.merged.clone().ok_or_else(|| Error::NotConnected(FIELD_KEY.into()))?;
        let listed = self.field_state().await.and_then(|v| v.datasets.into_iter().find(|d| d.id == req.data_file.trim()));
        // a fresh look: the service, the configs with the serial-HIL config's text and md5, the dataset measured again
        let q = field::switch_lookup(&prev, req, listed.as_ref(), cfg.root.clone());
        let fresh = probe::run(&session, &q).await?.report;
        let now = probe::now_unix();
        let action = Action::SwitchHilDataset { data_file: req.data_file.trim().to_string(), images_dir: None, tiles_root: req.tiles_root.clone(), dem_path: req.dem_path.clone() };
        let plan = actions::plan(&fresh, &action, fresh.files.as_deref().unwrap_or(&[]), now)?;
        // sudo's password before anything is written: the login password, else the candidate sudo takes
        let pw = if cfg.dry_sudo { None } else { Some(field_sudo(&session, &cred, &cfg.passwords).await?) };
        let hil = configs::board_roles(&fresh).and_then(|x| x.hil).map(|h| h.path).unwrap_or_default();
        let old_pid = fresh.unit(derive::SERVICE).map(|u| u.main_pid).unwrap_or(0);
        let note = plan.notes.iter().find(|n| n.code == "field.switch");
        let param = |k: &str| note.and_then(|n| n.params.get(k)).and_then(|v| v.as_str()).map(String::from);
        let (from, name) = (param("from"), param("name").unwrap_or_default());
        let to = match &plan.action {
            Action::SwitchHilDataset { data_file, .. } => data_file.clone(),
            _ => req.data_file.clone(),
        };
        let area = listed.as_ref().and_then(|d| d.area.clone());
        tracing::info!(config = %hil, from = ?from, to = %to, "field: switching the serial HIL's dataset");
        let opts = actions::RunOptions { root: cfg.root.clone(), dry_sudo: cfg.dry_sudo, progress: None };
        let out = actions::run(&session, &plan, pw.as_deref(), now, &who(), &opts).await;
        if out.error.as_deref() == Some("sudo.rejected") {
            return Err(Error::SudoRejected);
        }
        let backup = out.results.iter().find_map(|r| r.detail.get("backup").and_then(|v| v.as_str()).map(String::from));
        let restart = actions::restart_command(derive::SERVICE);
        let restarted = out.results.iter().any(|r| r.ok && r.detail.get("command").and_then(|c| c.as_str()) == Some(restart.as_str()));
        let mut res = SwitchOutcome { ok: out.ok, from, to, name, area, backup, restarted, verified: None, frames_loaded: None, basir_error: None, error: None, view: None };
        if !out.ok {
            res.error = Some(Error::Coded("field.switch_failed", out.error.unwrap_or_default()).info());
            res.view = self.field_state().await;
            return Ok(res);
        }
        tracing::info!(backup = ?res.backup, "field: the serial-HIL config written, BASIR restarted");
        if let Ok(snap) = self.refresh_board(b, true).await {
            self.events.snapshot(FIELD_KEY, &snap);
        }
        self.field_load_datasets().await;
        if !cfg.dry_sudo {
            let (ok, frames, err) = self.field_verify(b, &hil, old_pid, Duration::from_secs(75)).await;
            tracing::info!(ok, frames = ?frames, err = ?err, "field: BASIR on the new dataset");
            res.verified = Some(ok);
            res.frames_loaded = frames;
            res.basir_error = err;
        }
        res.view = self.field_state().await;
        Ok(res)
    }

    /// After the restart: wait for BASIR to run again (a new process) on the serial-HIL config with its frames loaded.
    async fn field_verify(&self, b: &Board, hil: &str, old_pid: i64, wait: Duration) -> (bool, Option<u64>, Option<String>) {
        let deadline = Instant::now() + wait;
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let late = Instant::now() >= deadline;
            let snap = match self.refresh_board(b, false).await {
                Ok(s) => s,
                Err(_) if !late => continue,
                Err(_) => return (false, None, None),
            };
            self.events.snapshot(FIELD_KEY, &snap);
            let r = &snap.report;
            let up = r.unit(derive::SERVICE).is_some_and(|u| u.is_active() && u.main_pid > 0 && u.main_pid != old_pid);
            let rt = r.runtime.as_ref();
            let on_it = rt.and_then(|x| x.config.as_deref()).is_some_and(|c| derive::resolve_alias(c, r.builds()) == hil);
            let frames = rt.and_then(|x| x.frames_loaded);
            let errors = rt.map(|x| x.errors).unwrap_or(0);
            if up && on_it && frames.is_some() {
                return (true, frames, None);
            }
            if (up && errors > 0) || late {
                return (false, frames, rt.and_then(|x| x.last_error.clone()));
            }
        }
    }
}

/// The password sudo takes on the board: the login password first, then the other candidates (`sudo -k`, so a
/// cached sudo never answers for a wrong one). Asked before anything is written.
async fn field_sudo(s: &ssh::Session, cred: &Credential, passwords: &[String]) -> Result<String> {
    let mut order: Vec<&str> = Vec::new();
    if let Credential::Password(p) = cred {
        order.push(p);
    }
    for p in passwords {
        if !order.contains(&p.as_str()) {
            order.push(p);
        }
    }
    for pw in order {
        let out = s.exec("sudo -k -S -p '' true", Some(format!("{pw}\n").as_bytes()), Duration::from_secs(20)).await?;
        if out.ok() {
            return Ok(pw.to_string());
        }
        let err = out.stderr_text();
        if !(err.contains("incorrect password") || err.contains("Sorry, try again") || err.contains("no password was provided") || err.contains("a password is required")) {
            return Err(Error::Other(format!("sudo: {}", err.trim())));
        }
    }
    Err(Error::SudoRejected)
}
