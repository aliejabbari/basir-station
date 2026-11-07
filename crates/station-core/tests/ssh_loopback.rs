//! End-to-end: the station's SSH client against a tiny russh server that runs commands
//! on this machine, including the real probe script piped through stdin. The server runs `sh`, so
//! these tests run on Unix only.
#![cfg(unix)]

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use russh::server::{self, Auth, Msg, Server as _, Session};
use russh::{Channel, ChannelId};
use station_core::error::Error;
use station_core::probe::{self, Request};
use station_core::ssh::{self, Credential, Options, Target};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;

#[derive(Clone, Default)]
struct TestServer {
    stdins: Arc<Mutex<HashMap<ChannelId, tokio::process::ChildStdin>>>,
    /// HOME for the commands it runs (so a test never writes into the real home folder).
    home: Option<std::path::PathBuf>,
}

impl server::Server for TestServer {
    type Handler = Self;
    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self {
        self.clone()
    }
}

impl server::Handler for TestServer {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        Ok(if user == "vns" && password == "test-pass" { Auth::Accept } else { Auth::reject() })
    }

    async fn channel_open_session(&mut self, _c: Channel<Msg>, reply: server::ChannelOpenHandle, _s: &mut Session) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn exec_request(&mut self, channel: ChannelId, data: &[u8], session: &mut Session) -> Result<(), Self::Error> {
        let cmd = String::from_utf8_lossy(data).to_string();
        let mut command = tokio::process::Command::new("sh");
        if let Some(h) = &self.home {
            // keep this PC's own Python packages (OpenCV lives in the user site here)
            if let Some(real) = std::env::var_os("HOME") {
                command.env("PYTHONUSERBASE", std::path::Path::new(&real).join(".local"));
            }
            command.env("HOME", h);
        }
        let mut child = command
            .arg("-c")
            .arg(&cmd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        self.stdins.lock().await.insert(channel, child.stdin.take().unwrap());
        let mut out = child.stdout.take().unwrap();
        let mut err = child.stderr.take().unwrap();
        let h = session.handle();
        session.channel_success(channel)?;
        tokio::spawn(async move {
            let h2 = h.clone();
            let e = tokio::spawn(async move {
                let mut b = Vec::new();
                let _ = err.read_to_end(&mut b).await;
                if !b.is_empty() {
                    let _ = h2.extended_data(channel, 1, b).await;
                }
            });
            let mut buf = vec![0u8; 32768];
            loop {
                match out.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let _ = h.data(channel, buf[..n].to_vec()).await;
                    }
                }
            }
            let _ = e.await;
            let status = child.wait().await.map(|s| s.code().unwrap_or(1) as u32).unwrap_or(1);
            let _ = h.exit_status_request(channel, status).await;
            let _ = h.eof(channel).await;
            let _ = h.close(channel).await;
        });
        Ok(())
    }

    async fn data(&mut self, channel: ChannelId, data: &[u8], _s: &mut Session) -> Result<(), Self::Error> {
        if let Some(s) = self.stdins.lock().await.get_mut(&channel) {
            let _ = s.write_all(data).await;
        }
        Ok(())
    }

    async fn channel_eof(&mut self, channel: ChannelId, _s: &mut Session) -> Result<(), Self::Error> {
        self.stdins.lock().await.remove(&channel);
        Ok(())
    }

    async fn channel_close(&mut self, channel: ChannelId, _s: &mut Session) -> Result<(), Self::Error> {
        self.stdins.lock().await.remove(&channel);
        Ok(())
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        _oa: &str,
        _op: u32,
        reply: server::ChannelOpenHandle,
        _s: &mut Session,
    ) -> Result<(), Self::Error> {
        let Ok(mut tcp) = tokio::net::TcpStream::connect((host.to_string(), port as u16)).await else {
            reply.reject(russh::ChannelOpenFailure::ConnectFailed).await;
            return Ok(());
        };
        reply.accept().await;
        tokio::spawn(async move {
            let mut stream = channel.into_stream();
            let _ = tokio::io::copy_bidirectional(&mut stream, &mut tcp).await;
        });
        Ok(())
    }
}

async fn start_server() -> u16 {
    start_server_home(None).await
}

async fn start_server_home(home: Option<std::path::PathBuf>) -> u16 {
    let key = russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519).unwrap();
    let config = Arc::new(server::Config {
        auth_rejection_time: Duration::from_millis(10),
        auth_rejection_time_initial: Some(Duration::from_millis(0)),
        keys: vec![key],
        ..Default::default()
    });
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = socket.local_addr().unwrap().port();
    let mut srv = TestServer { home, ..Default::default() };
    tokio::spawn(async move {
        let _ = srv.run_on_socket(config, &socket).await;
    });
    port
}

fn target(port: u16) -> Target {
    Target { host: "127.0.0.1".into(), port, user: "vns".into() }
}

#[tokio::test]
async fn connect_exec_and_probe() {
    let port = start_server().await;
    let s = ssh::Session::connect(&target(port), &Credential::Password("test-pass".into()), &Options::default())
        .await
        .expect("connect");
    assert!(s.host_key.fingerprint.starts_with("SHA256:"), "{:?}", s.host_key);
    assert_eq!(s.host_key.algorithm, "ssh-ed25519");
    assert_eq!(s.auth_method, "password");

    let out = s.exec("tr a-z A-Z; echo done >&2; exit 3", Some(b"hello board"), Duration::from_secs(5)).await.unwrap();
    assert_eq!(out.stdout_text(), "HELLO BOARD");
    assert_eq!(out.stderr_text().trim(), "done");
    assert_eq!(out.exit_status, Some(3));

    // the real probe, piped through stdin exactly as on a board
    let o = probe::run(&s, &Request::quick()).await.expect("probe");
    let id = o.report.identity.as_ref().expect("identity");
    assert!(id.hostname.is_some());
    assert!(o.report.health.is_some() && o.report.services.is_some());
    assert!(o.report.errors.is_empty(), "{:?}", o.report.errors);
    assert!(o.bytes > 1000);

    // a command that outlives its timeout is cut, and the session stays usable
    let r = s.exec("sleep 5", None, Duration::from_millis(300)).await;
    assert!(matches!(r, Err(Error::Timeout { .. })), "{r:?}");
    let out = s.exec("echo still-here", None, Duration::from_secs(5)).await.unwrap();
    assert_eq!(out.stdout_text().trim(), "still-here");
    s.close().await;
}

#[tokio::test]
async fn wrong_password_is_rejected() {
    let port = start_server().await;
    let r = ssh::Session::connect(&target(port), &Credential::Password("nope".into()), &Options::default()).await;
    assert!(matches!(r, Err(Error::AuthRejected { .. })), "{:?}", r.err());
}

#[tokio::test]
async fn closed_port_is_refused() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    drop(l);
    let r = ssh::Session::connect(&target(port), &Credential::Password("x".into()), &Options::default()).await;
    let e = r.err().unwrap();
    assert_eq!(e.code(), "net.refused", "{e}");
}

// ───────────── the whole service: saved profile -> connect -> refresh loop ─────────────

mod service {
    use super::*;
    use station_core::fleet::{KeyVerdict, Profile};
    use station_core::snapshot::Snapshot;
    use station_core::station::{BoardEvent, Events, Secrets, Station};
    use std::sync::Mutex as StdMutex;

    #[derive(Default)]
    struct Rec(StdMutex<Vec<String>>);
    impl Events for Rec {
        fn snapshot(&self, k: &str, _s: &Snapshot) {
            self.0.lock().unwrap().push(format!("snap:{k}"));
        }
        fn board_event(&self, e: &BoardEvent) {
            self.0.lock().unwrap().push(format!("{}:{}", e.board_key, e.state));
        }
        fn scan_progress(&self, _d: usize, _t: usize) {}
        fn live(&self, _k: &str, _v: &station_core::live::LiveView) {}
        fn download(&self, _p: &station_core::download::Progress) {}
    }

    #[derive(Default)]
    struct Vault(StdMutex<std::collections::HashMap<String, String>>);
    impl Secrets for Vault {
        fn get(&self, id: &str) -> Option<String> {
            self.0.lock().unwrap().get(id).cloned()
        }
        fn set(&self, id: &str, s: &str) -> Result<(), String> {
            self.0.lock().unwrap().insert(id.into(), s.into());
            Ok(())
        }
        fn delete(&self, id: &str) {
            self.0.lock().unwrap().remove(id);
        }
    }

    #[tokio::test]
    async fn connect_through_the_service() {
        let port = start_server().await;
        let dir = std::env::temp_dir().join(format!("station-e2e-{}", std::process::id()));
        let rec = Arc::new(Rec::default());
        let st = Station::new(&dir, rec.clone(), Arc::new(Vault::default()));
        st.set_timing(Duration::from_secs(1), Duration::from_secs(300));
        let p = st
            .save_profile(Profile { name: "loopback".into(), host: "127.0.0.1".into(), port, user: "vns".into(), ..Default::default() }, Some("test-pass".into()))
            .await
            .unwrap();
        let r = st.connect(&p.id, None).await.expect("connect");
        assert!(r.host_key.as_ref().unwrap().fingerprint.starts_with("SHA256:"));
        let obs = r.observation.unwrap();
        // this PC has no Jetson serial, so the key cannot be tied to a board
        assert!(matches!(obs.key, KeyVerdict::NoSerial | KeyVerdict::NewBoard), "{obs:?}");
        assert!(r.snapshot.report.builds.is_some(), "the first probe is a full one");
        tokio::time::sleep(Duration::from_millis(2600)).await;
        let snaps = rec.0.lock().unwrap().iter().filter(|e| e.starts_with("snap:")).count();
        assert!(snaps >= 1, "refresh loop pushed nothing: {:?}", rec.0.lock().unwrap());
        let s = st.snapshot(&p.id).await.unwrap();
        assert!(s.health.cpu_pct.is_some());
        let profiles = st.list_profiles().await;
        let saved = profiles.iter().find(|v| v.profile.id == p.id).unwrap();
        assert!(saved.has_password);
        st.disconnect(&p.id).await;
        assert!(rec.0.lock().unwrap().iter().any(|e| e.ends_with(":closed")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The camera page end to end on the synthetic camera: the server goes up on the "board", is
    /// reached through a tunnel, captures views, and stops when the station closes it.
    #[tokio::test]
    async fn camera_server_through_a_tunnel() {
        use station_core::station::CameraOptions;
        // the camera server needs numpy and OpenCV in this computer's Python, as on a board
        let libs = std::process::Command::new("python3").args(["-c", "import numpy, cv2"]).status();
        if !libs.map(|s| s.success()).unwrap_or(false) {
            eprintln!("skipped: python3 here has no numpy/cv2");
            return;
        }
        let home = std::env::temp_dir().join(format!("station-cam-home-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let port = start_server_home(Some(home.clone())).await;
        let dir = std::env::temp_dir().join(format!("station-cam-{}", std::process::id()));
        let st = Station::new(&dir, Arc::new(Rec::default()), Arc::new(Vault::default()));
        let p = st.save_profile(Profile { name: "cam".into(), host: "127.0.0.1".into(), port, user: "vns".into(), ..Default::default() }, Some("test-pass".into())).await.unwrap();
        st.connect(&p.id, None).await.expect("connect");
        let ready = st.camera_start(&p.id, CameraOptions { fake: true, ..Default::default() }, None, false, None).await.expect("camera");
        assert!(ready.ready, "{ready:?}");
        assert!(ready.opencv, "{ready:?}");
        assert!(home.join(".basir_station/basir_camera.py").exists());
        let state: serde_json::Value = serde_json::from_slice(&st.camera_http(&p.id, "GET", "/state", None).await.unwrap().body).unwrap();
        assert_eq!(state["size"], serde_json::json!([1456, 1088]));
        let img = st.camera_http(&p.id, "GET", "/preview.jpg?w=480", None).await.unwrap();
        assert_eq!((img.status, img.content_type.as_str()), (200, "image/jpeg"));
        assert!(img.body.starts_with(&[0xff, 0xd8]));
        let r = st.camera_http(&p.id, "POST", "/mode", Some(br#"{"mode":"calib"}"#.to_vec())).await.unwrap();
        assert_eq!(r.status, 200);
        st.camera_http(&p.id, "POST", "/auto", Some(br#"{"on":true}"#.to_vec())).await.unwrap();
        let mut views = 0;
        for _ in 0..40 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let s: serde_json::Value = serde_json::from_slice(&st.camera_http(&p.id, "GET", "/state", None).await.unwrap().body).unwrap();
            views = s["views"]["count"].as_u64().unwrap_or(0);
            if views >= 2 {
                break;
            }
        }
        assert!(views >= 2, "auto capture took {views} views");
        st.camera_stop(&p.id).await.unwrap();
        assert!(st.camera_http(&p.id, "GET", "/state", None).await.is_err(), "the server is gone");
        let still = std::process::Command::new("pgrep").arg("-f").arg(home.join(".basir_station/basir_camera.py")).output().unwrap();
        assert!(still.stdout.is_empty(), "the camera server outlived its channel");
        st.disconnect(&p.id).await;
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A board whose saved password is refused (another board swapped onto the address, or a
    /// changed password) gets in with a password that opened another board, and keeps it.
    #[tokio::test]
    async fn a_refused_password_falls_back_to_the_known_ones() {
        let port = start_server().await;
        let dir = std::env::temp_dir().join(format!("station-pw-{}", std::process::id()));
        let vault = Arc::new(Vault::default());
        let st = Station::new(&dir, Arc::new(Rec::default()), vault.clone());
        let other = st.save_profile(Profile { name: "other".into(), host: "10.9.9.9".into(), port, user: "vns".into(), ..Default::default() }, Some("test-pass".into())).await.unwrap();
        let p = st.save_profile(Profile { name: "swapped".into(), host: "127.0.0.1".into(), port, user: "vns".into(), ..Default::default() }, Some("old-pass".into())).await.unwrap();
        st.connect(&p.id, None).await.expect("connects with the other board's password");
        assert_eq!(vault.get(&p.id).as_deref(), Some("test-pass"), "the working password is kept for this board");
        st.disconnect(&p.id).await;
        // a new board saved without any password gets in too
        let q = st.save_profile(Profile { name: "new".into(), host: "127.0.0.1".into(), port, user: "vns".into(), ..Default::default() }, None).await.unwrap();
        st.connect(&q.id, None).await.expect("no password needed");
        st.disconnect(&q.id).await;
        let _ = other;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A board saved by its address alone is named after the board itself once it has answered.
    #[tokio::test]
    async fn a_board_saved_by_address_gets_its_own_name() {
        let port = start_server().await;
        let dir = std::env::temp_dir().join(format!("station-name-{}", std::process::id()));
        let st = Station::new(&dir, Arc::new(Rec::default()), Arc::new(Vault::default()));
        let p = st.save_profile(Profile { host: "127.0.0.1".into(), port, user: "vns".into(), ..Default::default() }, Some("test-pass".into())).await.unwrap();
        assert_eq!(p.name, "127.0.0.1", "until the board has answered, the address is the name");
        let r = st.connect(&p.id, None).await.expect("connect");
        let hostname = r.snapshot.report.identity.as_ref().and_then(|i| i.hostname.clone()).expect("a hostname");
        let saved = st.list_profiles().await.into_iter().find(|v| v.profile.id == p.id).unwrap();
        assert!(saved.profile.name.starts_with(&hostname), "{} / {hostname}", saved.profile.name);
        assert_ne!(saved.profile.name, "127.0.0.1");
        st.disconnect(&p.id).await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// ───────────── actions, end to end: plan from a real probe, run over SSH, check the files ─────────────

mod actions_e2e {
    use super::*;
    use station_core::actions::{self, Action, RunOptions, Step};
    use station_core::model::ProbeReport;
    use std::path::Path;

    const M: &str = "/home/vns/Desktop/moj";

    fn w(root: &Path, p: &str, text: &str) {
        let f = root.join(p.trim_start_matches('/'));
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, text).unwrap();
    }

    fn tree() -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("station-act-{}-{}", std::process::id(), station_core::fleet::new_id()));
        for b in ["Basir_HIL_aaaaaaa", "Basir_HIL_bbbbbbb"] {
            w(&root, &format!("{M}/{b}/build/basir"), "\0basir\0");
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(root.join(format!("home/vns/Desktop/moj/{b}/build/basir")), std::fs::Permissions::from_mode(0o755)).unwrap();
            w(&root, &format!("{M}/{b}/config/one.cfg"), "[map]\nlens_cx = 713.6\n");
            w(&root, &format!("{M}/{b}/config/two.cfg"), "[map]\nlens_cx = 745.5\n");
            w(
                &root,
                &format!("{M}/{b}/run_basir_hil.sh"),
                "#!/bin/bash\nBASE_DIR=\"/home/vns/Desktop/moj/Basir_HIL\"\nBINARY=\"$BASE_DIR/build/basir\"\nCONFIG=\"$BASE_DIR/config/one.cfg\"\nexec \"$BINARY\" \"$CONFIG\" >> /dev/null 2>&1\n",
            );
        }
        std::os::unix::fs::symlink("Basir_HIL_aaaaaaa", root.join("home/vns/Desktop/moj/Basir_HIL")).unwrap();
        w(&root, "/_cmd/systemctl_show.txt", "Id=basir-hil.service\nLoadState=loaded\nActiveState=active\nSubState=running\nUnitFileState=enabled\nMainPID=0\nWorkingDirectory=/home/vns/Desktop/moj/Basir_HIL\nExecStart={ path=/home/vns/Desktop/moj/Basir_HIL/run_basir_hil.sh ; argv[]=/home/vns/Desktop/moj/Basir_HIL/run_basir_hil.sh ; }\nFragmentPath=/etc/systemd/system/basir-hil.service\n\nId=basir-bridge.service\nLoadState=not-found\n");
        w(&root, "/_cmd/id.txt", "user=vns home=/home/vns groups=vns\n");
        root
    }

    fn probe(root: &Path, files: &[&str]) -> ProbeReport {
        probe_sections(root, "services,builds", files)
    }

    fn probe_sections(root: &Path, sections: &str, files: &[&str]) -> ProbeReport {
        let mut cmd = std::process::Command::new("python3");
        cmd.args(["-I", "-B", "-", "--root"]).arg(root).args(["--sections", sections]);
        for f in files {
            cmd.args(["--file", f]);
        }
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        use std::io::Write;
        child.stdin.take().unwrap().write_all(station_core::probe::SCRIPT.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        ProbeReport::parse(&out.stdout).expect("probe JSON")
    }

    #[tokio::test]
    async fn select_config_then_switch_build() {
        let root = tree();
        let port = start_server().await;
        let s = ssh::Session::connect(&target(port), &Credential::Password("test-pass".into()), &Options::default()).await.unwrap();
        let opts = RunOptions { root: Some(root.display().to_string()), dry_sudo: true };
        let script = format!("{M}/Basir_HIL_aaaaaaa/run_basir_hil.sh");

        // 1. select two.cfg: the run script gets the build's real path, a backup is kept
        let r = probe(&root, &[&script]);
        let two = format!("{M}/Basir_HIL_aaaaaaa/config/two.cfg");
        let plan = actions::plan(&r, &Action::SelectConfig { build: "Basir_HIL_aaaaaaa".into(), config: two.clone() }, r.files.as_deref().unwrap_or(&[]), 1_792_600_000.0).unwrap();
        assert!(matches!(&plan.steps[0], Step::EditFile { diff, .. } if diff.iter().any(|d| d.op == '+' && d.text.contains("two.cfg"))));
        let out = actions::run(&s, &plan, None, 1_792_600_000.0, "test", &opts).await;
        assert!(out.ok, "{:?}", out.error);
        let text = std::fs::read_to_string(root.join(script.trim_start_matches('/'))).unwrap();
        assert!(text.contains(&format!("CONFIG=\"{two}\"")), "{text}");
        let backups: Vec<_> = std::fs::read_dir(root.join("home/vns/Desktop/moj/Basir_HIL_aaaaaaa")).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().ends_with(".station.bak")).collect();
        assert_eq!(backups.len(), 1);
        let audit = std::fs::read_to_string(root.join("home/vns/Desktop/moj/basir_station_audit.log")).unwrap();
        assert!(audit.contains("select_config") && audit.contains(" ok"), "{audit}");

        // 2. a stale plan is refused: the file changed after it was read
        let r = probe(&root, &[&script]);
        let plan = actions::plan(&r, &Action::AddNoViz { build: "Basir_HIL_aaaaaaa".into() }, r.files.as_deref().unwrap_or(&[]), 0.0).unwrap();
        std::fs::write(root.join(script.trim_start_matches('/')), format!("{text}# edited by hand\n")).unwrap();
        let out = actions::run(&s, &plan, None, 0.0, "test", &opts).await;
        assert!(!out.ok);
        assert!(out.error.as_deref().unwrap_or("").contains("changed on the board"), "{:?}", out.error);

        // 3. switch the service to the other build through the Basir_HIL symlink
        let r = probe(&root, &[]);
        let plan = actions::plan(&r, &Action::SwitchBuild { to_build: "Basir_HIL_bbbbbbb".into() }, &[], 0.0).unwrap();
        let out = actions::run(&s, &plan, None, 0.0, "test", &opts).await;
        assert!(out.ok, "{:?}", out.error);
        let link = std::fs::read_link(root.join("home/vns/Desktop/moj/Basir_HIL")).unwrap();
        assert_eq!(link.to_string_lossy(), "Basir_HIL_bbbbbbb");
        let hist = std::fs::read_to_string(root.join("home/vns/Desktop/moj/basir_symlink_history.txt")).unwrap();
        assert!(hist.contains("Basir_HIL_aaaaaaa -> Basir_HIL_bbbbbbb (BASIR Station)"), "{hist}");
        assert!(out.results.iter().any(|r| r.detail["command"] == "systemctl restart basir-hil.service"));
        s.close().await;
        let _ = std::fs::remove_dir_all(&root);
    }
    /// The settings form, end to end: the config read by the probe, the form's view of it, several
    /// changes planned as one action (a key added to a section the file lacks), run over SSH; the file
    /// keeps its comments, a backup holds the old text, and BASIR is not restarted until asked.
    #[tokio::test]
    async fn settings_form_change_end_to_end() {
        use station_core::actions::KeyChange;
        use station_core::cfg_settings;
        let root = tree();
        let cfg_path = format!("{M}/Basir_HIL_aaaaaaa/config/one.cfg");
        let original = "# Camera calibration TAKI_2026-10-18_HADI1\n[map]\nlens_cx = 713.6   # Kashan pp\nmin_zoom = 18\nmax_zoom = 18\n\n[hil_serial]\nenabled = true\ntx_rate_hz = 10.0\n\n[ground_speed]\nenabled = true\nfx = 951.9\nfy = 948.1\n\n[matcher.1]\nname = loma_trt\ntype = loma_trt\nenabled = true\n\n# camera\n[hil_camera_serial]\nenabled = true\nframe_log = true\n";
        w(&root, &cfg_path, original);
        let port = start_server().await;
        let s = ssh::Session::connect(&target(port), &Credential::Password("test-pass".into()), &Options::default()).await.unwrap();
        let opts = RunOptions { root: Some(root.display().to_string()), dry_sudo: true };

        // the form, from the probe's reading of the config
        let read = |root: &Path| {
            let mut cmd = std::process::Command::new("python3");
            cmd.args(["-I", "-B", "-", "--root"]).arg(root).args(["--sections", "identity,services,builds", "--config", &cfg_path, "--file", &cfg_path]);
            let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
            use std::io::Write;
            child.stdin.take().unwrap().write_all(station_core::probe::SCRIPT.as_bytes()).unwrap();
            ProbeReport::parse(&child.wait_with_output().unwrap().stdout).expect("probe JSON")
        };
        let r = read(&root);
        let c = r.configs.iter().flatten().find(|c| c.path == cfg_path && c.text.is_some()).expect("config read").clone();
        let wanted = vec![
            KeyChange { key: "hil_camera_serial.frame_log_every".into(), value: "2".into() },
            KeyChange { key: "classical.enabled".into(), value: "true".into() },
            KeyChange { key: "classical.mosaic_source".into(), value: "tiles".into() },
            KeyChange { key: "matcher.1.enabled".into(), value: "true".into() },
        ];
        let view = cfg_settings::evaluate(&r, &c, None, &wanted);
        assert!(view.active, "the run script runs one.cfg");
        assert!(view.errors.is_empty(), "{:?}", view.errors);
        let keys: Vec<&str> = view.changes.iter().map(|k| k.key.as_str()).collect();
        assert_eq!(keys, vec!["hil_camera_serial.frame_log_every", "classical.enabled", "classical.mosaic_source"], "matcher.1 is on already");

        let action = Action::SetConfigValues { config: cfg_path.clone(), changes: view.changes.clone(), restart: Some(false) };
        let plan = actions::plan(&r, &action, r.files.as_deref().unwrap_or(&[]), 1_792_600_000.0).unwrap();
        assert!(plan.steps.iter().all(|st| matches!(st, Step::EditFile { .. })), "no restart in the plan: {:?}", plan.steps);
        assert!(plan.notes.iter().any(|n| n.code == "config.restart_later"));
        let out = actions::run(&s, &plan, None, 1_792_600_000.0, "test", &opts).await;
        assert!(out.ok, "{:?}", out.error);

        let text = std::fs::read_to_string(root.join(cfg_path.trim_start_matches('/'))).unwrap();
        assert!(text.starts_with("# Camera calibration TAKI_2026-10-18_HADI1\n[map]\nlens_cx = 713.6   # Kashan pp\n"), "{text}");
        assert!(text.contains("# camera\n[hil_camera_serial]\nenabled = true\nframe_log = true\nframe_log_every   = 2\n"), "{text}");
        assert!(text.ends_with("\n[classical]\nenabled           = true\nmosaic_source     = tiles\n"), "{text}");
        let kv = station_core::cfg::parse(&text).kv;
        assert_eq!(kv.len(), station_core::cfg::parse(original).kv.len() + 3);
        let dir = root.join(format!("{M}/Basir_HIL_aaaaaaa/config").trim_start_matches('/'));
        let backups: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().ends_with(".station.bak")).collect();
        assert_eq!(backups.len(), 1, "one backup of one.cfg");
        assert!(backups[0].file_name().to_string_lossy().starts_with("one.cfg"));
        assert_eq!(std::fs::read_to_string(backups[0].path()).unwrap(), original, "the backup holds the old text");
        let audit = std::fs::read_to_string(root.join("home/vns/Desktop/moj/basir_station_audit.log")).unwrap();
        assert!(audit.contains("set_config_values") && audit.contains("\"restart\":false") && audit.contains(" ok"), "{audit}");
        assert!(!out.results.iter().any(|r| r.detail["command"].as_str().unwrap_or("").contains("restart")));

        // read again, the form shows the new values; the same plan again is refused (the file changed)
        let r2 = read(&root);
        let c2 = r2.configs.iter().flatten().find(|c| c.path == cfg_path && c.text.is_some()).unwrap().clone();
        let view2 = cfg_settings::evaluate(&r2, &c2, None, &wanted);
        assert!(view2.changes.is_empty(), "{:?}", view2.changes);
        let again = actions::run(&s, &plan, None, 0.0, "test", &opts).await;
        assert!(!again.ok && again.error.as_deref().unwrap_or("").contains("changed on the board"), "{:?}", again.error);

        // then the restart the form offers
        let plan = actions::plan(&r2, &Action::Service { unit: "basir-hil.service".into(), op: "restart".into() }, &[], 0.0).unwrap();
        let out = actions::run(&s, &plan, None, 0.0, "test", &opts).await;
        assert!(out.ok && out.results.iter().any(|r| r.detail["command"] == "systemctl restart basir-hil.service"), "{:?}", out.results);
        s.close().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A recorded BASIR run with images for most of its frames and a logger session, on a board with
    /// a calibrated flight config: a HIL is prepared on each, end to end.
    #[tokio::test]
    async fn prepare_hil_end_to_end() {
        let root = tree();
        // the calibrated flight config of the service build (live camera on, labelled)
        let flight = format!("{M}/Basir_HIL_aaaaaaa/config/serial_hil_imx_flight.cfg");
        w(&root, &flight, "# Camera calibration TAKI_2026-10-18_HADI1\n[data]\nfile = /nowhere/timestamps.txt\nimages_dir = /nowhere\n\n[map]\nlens_cx = 745.47\n\n[hil_camera_serial]\nenabled = true\nframe_log = true\n");
        // a camera-HIL run: 30 frames, images for 24 of them
        let run = format!("{M}/../Desktop/Important_temp/run_outputs/run_20260907_123456_170").replace("/Desktop/moj/../", "/");
        let run = run.replace("/home/vns/Desktop/Desktop/", "/home/vns/Desktop/");
        let mut log = String::from("mohajer_frame_counter\tt_capture_sec\twall_unix_sec\tpair_dt_ms\tfus_lat_deg\tfile\n");
        for i in 0..30 {
            log.push_str(&format!("{}\t{}.0\t{}.0\t1.0\t32.9\tframe_{:09}.jpg\n", 3000 + 10 * i, 1790000000 + i, 1790000000 + i, 3000 + 10 * i));
            if i % 5 != 4 {
                w(&root, &format!("{run}/frames/frame_{:09}.jpg", 3000 + 10 * i), "jpeg");
            }
        }
        w(&root, &format!("{run}/frames_log.tsv"), &log);
        w(&root, &format!("{run}/basir.log"), "x\n");
        // a logger session with a table and images
        let sess = "/home/vns/Camera_logger/15_2023-11-21_20-57-20";
        let mut tab = String::from("frame_index\tcamera_unix\tmatchbox_frame_counter\n");
        for i in 0..60 {
            tab.push_str(&format!("{i}\t{}.0\t{}\n", 1700600242 + i, 3689 + 10 * i));
        }
        w(&root, &format!("{sess}/timestamps.txt"), &tab);
        for i in 0..50 {
            w(&root, &format!("{sess}/frame_{i:06}.jpg"), "jpeg");
        }
        let port = start_server().await;
        let s = ssh::Session::connect(&target(port), &Credential::Password("test-pass".into()), &Options::default()).await.unwrap();
        let opts = RunOptions { root: Some(root.display().to_string()), dry_sudo: true };
        let script = format!("{M}/Basir_HIL_aaaaaaa/run_basir_hil.sh");
        let run_path = run.clone();

        // the BASIR run: the dataset is made on the board, the config created, the script pointed at it
        let r = probe_sections(&root, "identity,services,builds,runs", &[&script, &flight]);
        let action = Action::PrepareHil { recording: run_path.clone(), name: "HIL_TAKI_run170".into(), base_config: None };
        let plan = actions::plan(&r, &action, r.files.as_deref().unwrap_or(&[]), 1_792_600_000.0).unwrap();
        assert!(matches!(plan.steps[0], Step::MakeDataset { .. }) && matches!(plan.steps[1], Step::CreateFile { .. }), "{:?}", plan.steps);
        let out = actions::run(&s, &plan, None, 1_792_600_000.0, "test", &opts).await;
        assert!(out.ok, "{:?}", out.error);
        let ds = std::fs::read_to_string(root.join(format!("{}/timestamps_hil.txt", run_path.trim_start_matches('/')))).unwrap();
        assert_eq!(ds.lines().count(), 1 + 24, "header and the 24 frames that have an image");
        assert!(out.results[0].detail["without_image"] == 6, "{:?}", out.results[0].detail);
        let cfg_path = format!("{M}/Basir_HIL_aaaaaaa/config/HIL_TAKI_run170.cfg");
        let cfg_text = std::fs::read_to_string(root.join(cfg_path.trim_start_matches('/'))).unwrap();
        assert!(cfg_text.contains(&format!("file              = {run_path}/timestamps_hil.txt")) || cfg_text.contains(&format!("file = {run_path}/timestamps_hil.txt")), "{cfg_text}");
        assert!(cfg_text.contains("enabled = false") && cfg_text.contains("lens_cx = 745.47") && cfg_text.contains("TAKI_2026-10-18_HADI1"), "{cfg_text}");
        let sh = std::fs::read_to_string(root.join(script.trim_start_matches('/'))).unwrap();
        assert!(sh.contains(&format!("CONFIG=\"{cfg_path}\"")) && sh.contains("--no-viz"), "{sh}");
        let audit = std::fs::read_to_string(root.join("home/vns/Desktop/moj/basir_station_audit.log")).unwrap();
        assert!(audit.contains("prepare_hil") && audit.contains(" ok"), "{audit}");
        assert!(out.results.iter().any(|r| r.detail["command"] == "systemctl restart basir-hil.service"));

        // the new config shows up in the board's list, with the calibration label
        let r = probe_sections(&root, "identity,services,builds,runs", &[&script, &flight]);
        let b = r.build("Basir_HIL_aaaaaaa").unwrap();
        let made = b.configs.iter().find(|c| c.path == cfg_path).expect("listed");
        assert_eq!(made.label.as_deref(), Some("TAKI_2026-10-18_HADI1"));

        // the same name again is refused, and the logger session needs no dataset
        let r = probe_sections(&root, "identity,services,builds,runs", &[&script, &flight]);
        assert!(actions::plan(&r, &action, r.files.as_deref().unwrap_or(&[]), 0.0).is_err(), "a config is never overwritten");
        let action2 = Action::PrepareHil { recording: sess.into(), name: "HIL_TAKI_session15".into(), base_config: Some(flight.clone()) };
        let r = probe_sections(&root, "identity,services,builds,runs", &[&script, &flight]);
        let plan = actions::plan(&r, &action2, r.files.as_deref().unwrap_or(&[]), 0.0).unwrap();
        assert!(!plan.steps.iter().any(|st| matches!(st, Step::MakeDataset { .. })));
        let out = actions::run(&s, &plan, None, 0.0, "test", &opts).await;
        assert!(out.ok, "{:?}", out.error);
        let c2 = std::fs::read_to_string(root.join(format!("{M}/Basir_HIL_aaaaaaa/config/HIL_TAKI_session15.cfg").trim_start_matches('/'))).unwrap();
        assert!(c2.contains(&format!("{sess}/timestamps.txt")) && c2.contains(&format!("images_dir = {sess}")) || c2.contains(&format!("images_dir        = {sess}")), "{c2}");
        s.close().await;
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// Tiles from this computer to a board, board to board, and back, each over one tar stream; the
/// board's own script reads the result, and the comparison then finds nothing missing.
#[tokio::test]
async fn map_tiles_travel_both_ways() {
    use station_core::maps::{self, Region};
    use station_core::maptransfer::{self, Side, Spec, MAPS_SCRIPT};

    let port = start_server().await;
    let s = Arc::new(ssh::Session::connect(&target(port), &Credential::Password("test-pass".into()), &Options::default()).await.unwrap());
    let base = std::env::temp_dir().join(format!("map_e2e_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let pc = base.join("pc/merged_all");
    for x in 100..140u32 {
        for y in 7..(7 + x % 9) {
            let d = pc.join(format!("18/{x}"));
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join(format!("{y}.png")), format!("tile {x} {y} {}", "#".repeat((x * y % 900) as usize))).unwrap();
        }
    }
    std::fs::write(pc.join("metadata.json"), br#"{"minzoom": 16, "maxzoom": 19, "attribution": "kept"}"#).unwrap();
    let board_a = base.join("board_a/merged_all");
    let board_b = base.join("board_b/merged_all");
    let back = base.join("back/merged_all");

    let inventory = |root: &std::path::Path| {
        let s = s.clone();
        let cmd = format!("python3 - --inventory {}", ssh::shell_quote(&root.display().to_string()));
        async move {
            let out = s.exec(&cmd, Some(MAPS_SCRIPT.as_bytes()), Duration::from_secs(30)).await.unwrap();
            serde_json::from_slice::<maps::Inventory>(&out.stdout).unwrap()
        }
    };
    let local = maps::scan_local(&pc, &|_, _| {});
    let empty = inventory(&board_a).await;
    assert!(!empty.index.ok);
    let files = maps::missing_paths(&local, None, &[], &Region::All);
    assert_eq!(files.len() as u64, local.n);

    let (_c, rx) = tokio::sync::watch::channel(false);
    let send = |src: Side, dst: Side, files: Vec<String>| Spec { id: "m".into(), src, dst, files, est_bytes: 0, fix_meta: true };
    let board = |root: &std::path::Path| Side::Board { session: s.clone(), root: root.display().to_string() };

    let p = maptransfer::run(send(Side::Local(pc.clone()), board(&board_a), files), rx.clone(), &|_| {}).await;
    assert_eq!((p.state.as_str(), p.files_done), ("done", local.n), "{:?}", p.error);
    let a = inventory(&board_a).await;
    assert_eq!(a.index.zooms, local.zooms);
    assert!(a.meta_faults.is_empty(), "derived metadata must match the tiles: {:?}", a.meta_faults);
    assert_eq!(a.index.meta.as_ref().unwrap()["minzoom"], 18, "metadata is derived on the board, never copied");
    assert_eq!(maps::compare(&local, Some(&a.index), &Region::All)[0].missing, 0);

    // board to board, only a box of it
    let bbox = [maps::tile2lon(110.0, 18), maps::tile2lat(12.0, 18), maps::tile2lon(120.0, 18), maps::tile2lat(7.0, 18)];
    let part = maps::missing_paths(&a.index, None, &[], &Region::Box { bbox });
    assert!(!part.is_empty() && (part.len() as u64) < local.n);
    let p = maptransfer::run(send(board(&board_a), board(&board_b), part.clone()), rx.clone(), &|_| {}).await;
    assert_eq!(p.state, "done", "{:?}", p.error);
    let b = inventory(&board_b).await;
    assert_eq!(b.index.n, part.len() as u64);

    // board to this computer, byte for byte
    let all = maps::missing_paths(&a.index, None, &[], &Region::All);
    let p = maptransfer::run(send(board(&board_a), Side::Local(back.clone()), all.clone()), rx.clone(), &|_| {}).await;
    assert_eq!(p.state, "done", "{:?}", p.error);
    for f in &all {
        assert_eq!(std::fs::read(pc.join(f)).unwrap(), std::fs::read(back.join(f)).unwrap(), "{f}");
    }
    let _ = std::fs::remove_dir_all(&base);
}
