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

/// Finding boards: the host key comes from the key exchange alone, the same one a login sees.
#[tokio::test]
async fn host_key_without_logging_in() {
    let port = start_server().await;
    let k = ssh::Session::host_key(&target(port), Duration::from_secs(3)).await.expect("host key");
    let s = ssh::Session::connect(&target(port), &Credential::Password("test-pass".into()), &Options::default()).await.unwrap();
    assert_eq!(k.fingerprint, s.host_key.fingerprint);
    s.close().await;
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    assert!(ssh::Session::host_key(&target(closed), Duration::from_secs(2)).await.is_err());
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

    /// Boards swapped on one address: the board at a saved board's address is named by its host key (the
    /// key exchange alone), and the saved board there is "not here" when the key is another board's, or an
    /// unknown device's.
    #[tokio::test]
    async fn the_host_key_says_which_board_answers() {
        use station_core::discovery::Found;
        use station_core::fleet::{FleetData, KnownBoard};
        use std::net::Ipv4Addr;
        let (pa, pb) = (start_server().await, start_server().await);
        let key = |port: u16| async move { ssh::Session::host_key(&target(port), Duration::from_secs(3)).await.unwrap().fingerprint };
        let ka = key(pa).await;
        assert_ne!(ka, key(pb).await, "two servers, two keys");
        let dir = std::env::temp_dir().join(format!("station-keys-{}-{}", std::process::id(), station_core::fleet::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let known = |serial: &str, hostname: &str, fp: &str| (serial.to_string(), KnownBoard { serial: serial.into(), hostname: Some(hostname.into()), fingerprints: vec![fp.into()], ..Default::default() });
        let saved = |id: &str, host: &str, port: u16, serial: &str| Profile { id: id.into(), name: id.into(), host: host.into(), port, user: "vns".into(), last_serial: Some(serial.into()), ..Default::default() };
        let fleet = FleetData {
            version: 1,
            // vns-04's key is the one server A shows; vns-03 and vns-05 have keys of their own
            boards: [known("1423125014304", "vns-04", &ka), known("1423125010225", "vns-03", "SHA256:vns-03-key"), known("1423125015555", "vns-05", "SHA256:vns-05-key")].into(),
            profiles: vec![saved("p03", "127.0.0.1", pa, "1423125010225"), saved("p04", "10.0.0.3", 22, "1423125014304"), saved("p05", "127.0.0.1", pb, "1423125015555")],
            ..Default::default()
        };
        std::fs::write(dir.join("boards.json"), serde_json::to_vec(&fleet).unwrap()).unwrap();
        let st = Station::new(&dir, Arc::new(Rec::default()), Arc::new(Vault::default()));
        let lo = Ipv4Addr::LOCALHOST;
        let found = |port: u16| Found { ip: lo, port, banner: Some("SSH-2.0-OpenSSH_9.6p1 Ubuntu-3ubuntu13".into()), rtt_ms: 1, via: String::new() };
        let (boards, presence) = st.identify_hosts(vec![found(pa), found(pb)], false, &[(lo, pa), (lo, pb)]).await;
        let a = boards.iter().find(|b| b.found.port == pa).unwrap();
        assert_eq!((a.known_hostname.as_deref(), a.known_by, a.profile_id.as_deref(), a.jetson), (Some("vns-04"), Some("host_key"), Some("p04"), true));
        let b = boards.iter().find(|b| b.found.port == pb).unwrap();
        assert!(b.known_serial.is_none() && b.profile_id.is_none() && !b.jetson, "an unknown key is no board and no Jetson");
        let of = |id: &str| presence.iter().find(|p| p.profile_id == id).unwrap().clone();
        let v03 = of("p03");
        assert_eq!((v03.state, v03.other_hostname.as_deref(), v03.other_profile_id.as_deref()), ("other_board", Some("vns-04"), Some("p04")), "vns-03's address answers with vns-04's key");
        assert_eq!(of("p05").state, "unknown_device");
        let v04 = of("p04");
        assert_eq!((v04.state, v04.seen_at.as_deref()), ("not_searched", Some("127.0.0.1")), "vns-04 was saved elsewhere and answered here");
        let _ = std::fs::remove_dir_all(&dir);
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
        let opts = RunOptions { root: Some(root.display().to_string()), dry_sudo: true, ..Default::default() };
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
    /// A plan says which step runs now, so the UI shows "stopping BASIR → shutting down", not a bare spinner.
    #[tokio::test]
    async fn a_plan_reports_each_step_as_it_starts() {
        let root = tree();
        let port = start_server().await;
        let s = ssh::Session::connect(&target(port), &Credential::Password("test-pass".into()), &Options::default()).await.unwrap();
        let r = probe_sections(&root, "services,builds", &[]);
        let mut r = r;
        // basir-hil runs on the test tree: the power plan stops it first, then powers off
        for u in r.services.as_mut().unwrap().units.iter_mut() {
            if u.name.as_deref() == Some("basir-hil.service") {
                u.active = Some("active".into());
            }
        }
        let plan = actions::plan(&r, &Action::Power { op: "poweroff".into() }, &[], 0.0).unwrap();
        assert_eq!(plan.steps.len(), 2);
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        let opts = RunOptions {
            root: Some(root.display().to_string()),
            dry_sudo: true,
            progress: Some(actions::StepProgress(Arc::new(move |i, n| log.lock().unwrap().push((i, n))))),
        };
        let out = actions::run(&s, &plan, None, 0.0, "test", &opts).await;
        assert!(out.ok, "{:?}", out.error);
        assert_eq!(*seen.lock().unwrap(), vec![(0, 2), (1, 2)]);
        assert!(out.results[0].detail["command"].as_str().unwrap().contains("timeout 5 systemctl stop basir-bridge.service") || !plan_has_bridge(&plan));
        s.close().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    fn plan_has_bridge(p: &actions::Plan) -> bool {
        p.steps.iter().any(|s| matches!(s, Step::Sudo { command, .. } if command.contains("basir-bridge")))
    }

    /// Removing things, end to end: an old recording is deleted, one written seconds ago is left alone,
    /// a config goes into a `.deleted_<time>` folder beside the others, the running config stays.
    #[tokio::test]
    async fn deleting_recordings_and_configs_end_to_end() {
        let root = tree();
        let runs = format!("{M}/Basir_HIL_aaaaaaa/run_outputs");
        let old = format!("{runs}/run_20260101_000000_1");
        let fresh = format!("{runs}/run_20260101_000000_2");
        w(&root, &format!("{old}/frames_log.tsv"), "h\n");
        w(&root, &format!("{old}/frames/frame_000001.jpg"), "jpeg");
        w(&root, &format!("{fresh}/basir.log"), "x");
        let hour_ago = format!("@{}", station_core::probe::now_unix() as i64 - 3600);
        let st = std::process::Command::new("find").arg(root.join(old.trim_start_matches('/'))).args(["-exec", "touch", "-h", "-d", &hour_ago, "{}", "+"]).status().unwrap();
        assert!(st.success());
        let port = start_server().await;
        let s = ssh::Session::connect(&target(port), &Credential::Password("test-pass".into()), &Options::default()).await.unwrap();
        let opts = RunOptions { root: Some(root.display().to_string()), dry_sudo: true, ..Default::default() };

        let mut cmd = std::process::Command::new("python3");
        cmd.args(["-I", "-B", "-", "--root"]).arg(&root).args(["--sections", "services,builds,runs,runtime", "--size", &old, "--size", &fresh]);
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        use std::io::Write;
        child.stdin.take().unwrap().write_all(station_core::probe::SCRIPT.as_bytes()).unwrap();
        let r = ProbeReport::parse(&child.wait_with_output().unwrap().stdout).expect("probe JSON");
        let listed: Vec<&str> = r.runs.iter().flatten().flat_map(|x| x.runs.iter()).map(|e| e.path.as_str()).collect();
        assert!(listed.contains(&old.as_str()) && listed.contains(&fresh.as_str()), "{listed:?}");
        let sz = r.sizes.as_ref().unwrap();
        assert_eq!((sz[0].bytes, sz[0].files, sz[0].images), (6, 2, 1));

        let plan = actions::plan(&r, &Action::DeleteRecordings { paths: vec![old.clone(), fresh.clone()] }, &[], 0.0).unwrap();
        assert_eq!(plan.steps.len(), 1, "the folder written a moment ago is left out");
        assert!(plan.notes.iter().any(|n| n.code == "delete.skipped_recent"));
        let out = actions::run(&s, &plan, None, 0.0, "test", &opts).await;
        assert!(out.ok, "{:?}", out.error);
        assert!(!root.join(old.trim_start_matches('/')).exists());
        assert!(root.join(fresh.trim_start_matches('/')).join("basir.log").exists());

        // configs: the one the service runs is refused, another is set aside in the config archive beside the builds
        let one = format!("{M}/Basir_HIL_aaaaaaa/config/one.cfg");
        let two = format!("{M}/Basir_HIL_aaaaaaa/config/two.cfg");
        assert!(actions::plan(&r, &Action::DeleteConfigs { configs: vec![one.clone()] }, &[], 0.0).is_err());
        let plan = actions::plan(&r, &Action::DeleteConfigs { configs: vec![two.clone()] }, &[], 1_792_600_000.0).unwrap();
        let out = actions::run(&s, &plan, None, 1_792_600_000.0, "test", &opts).await;
        assert!(out.ok, "{:?}", out.error);
        assert!(!root.join(two.trim_start_matches('/')).exists());
        let kept = root.join(format!("{M}/.config_archive/Basir_HIL_aaaaaaa_20261021-162640/two.cfg").trim_start_matches('/'));
        assert_eq!(std::fs::read_to_string(kept).unwrap(), "[map]\nlens_cx = 745.5\n");
        let names: Vec<String> = std::fs::read_dir(root.join(format!("{M}/Basir_HIL_aaaaaaa/config").trim_start_matches('/'))).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
        assert_eq!(names, vec!["one.cfg"], "nothing new in the config folder");
        let audit = std::fs::read_to_string(root.join("home/vns/Desktop/moj/basir_station_audit.log")).unwrap();
        assert!(audit.contains("delete_configs") && audit.contains(" ok"), "{audit}");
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
        let opts = RunOptions { root: Some(root.display().to_string()), dry_sudo: true, ..Default::default() };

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

        let action = Action::SetConfigValues { config: cfg_path.clone(), changes: view.changes.clone(), restart: Some(false), sync: None };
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
        // the copy of the old text goes to the config archive: the config folder keeps only configs
        let cdir = root.join(format!("{M}/Basir_HIL_aaaaaaa/config").trim_start_matches('/'));
        assert!(std::fs::read_dir(&cdir).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".station.bak")));
        let dir = root.join(format!("{M}/.config_archive/Basir_HIL_aaaaaaa_backups").trim_start_matches('/'));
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
        let opts = RunOptions { root: Some(root.display().to_string()), dry_sudo: true, ..Default::default() };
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

/// A board's two configs end to end, on a fake board (vns-04 as it was found): the flight config the service runs,
/// a serial HIL config made by hand, git's experiment configs, an old copy and a `.deleted_<time>` folder. The
/// probe names the two; a clean-up sets the rest aside and a restore brings it back; a settings write and a
/// calibration go into both configs (the serial HIL config keeps its recording); a re-sync and a new recording
/// remake the serial HIL config from the flight config, every path checked on the board first.
mod two_configs_e2e {
    use super::*;
    use station_core::actions::{self, Action, Calibration, KeyChange, RunOptions, Step};
    use station_core::configs::{self, FLIGHT_NAME, HIL_NAME};
    use station_core::model::ProbeReport;
    use std::path::Path;

    const M: &str = "/home/vns/Desktop/moj";
    const B: &str = "/home/vns/Desktop/moj/Basir_HIL_7948b22";
    const FLIGHT: &str = "# Camera calibration TAKI_2026-10-18_HADI1 (calibrated 2026-10-18): this board's own camera.\n[data]\nfile = /home/vns/Desktop/moj/data/Kashan_2/timestamps.txt\nimages_dir = /home/vns/Desktop/moj/data/Kashan_2\nheading_offset_deg = 180.0\n\n[map]\ntiles_root = /home/vns/Desktop/moj/data/map/flight_area\ndem_path = /home/vns/Desktop/moj/data/map/DEM/esfahan.tif\nlens_cx = 745.47\nlens_cy = 579.29\n\n[poori]\nenabled = false\n\n[hil_camera_serial]\nenabled = true\nframe_log = true\n\n[ground_speed]\nenabled = true\nfx = 950.48\nfy = 948.10\n";

    fn w(root: &Path, p: &str, text: &str) {
        let f = root.join(p.trim_start_matches('/'));
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, text).unwrap();
    }

    fn read(root: &Path, p: &str) -> String {
        std::fs::read_to_string(root.join(p.trim_start_matches('/'))).unwrap()
    }

    fn names(root: &Path, dir: &str) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(root.join(dir.trim_start_matches('/'))).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
        v.sort();
        v
    }

    fn board() -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("station-two-{}-{}", std::process::id(), station_core::fleet::new_id()));
        w(&root, &format!("{B}/build/basir"), "\0basir\0");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(root.join(format!("{B}/build/basir").trim_start_matches('/')), std::fs::Permissions::from_mode(0o755)).unwrap();
        w(&root, &format!("{B}/run_basir_hil.sh"), &format!("#!/bin/bash\nBASE_DIR=\"{M}/Basir_HIL\"\nCONFIG=\"$BASE_DIR/config/{FLIGHT_NAME}\"\nexec \"$BASE_DIR/build/basir\" \"$CONFIG\" >> /dev/null 2>&1\n"));
        w(&root, &format!("{B}/config/{FLIGHT_NAME}"), FLIGHT);
        // the serial HIL config made by hand on vns-04: the flight config with the recording's keys
        let mut hil = FLIGHT.replace("file = /home/vns/Desktop/moj/data/Kashan_2/timestamps.txt", "file = /home/vns/Desktop/moj/data/poori_hil/timestamps_rebased.txt");
        hil = hil.replace("tiles_root = /home/vns/Desktop/moj/data/map/flight_area", "tiles_root = /home/vns/Desktop/moj/data/map/kashan");
        hil = hil.replace("[hil_camera_serial]\nenabled = true", "[hil_camera_serial]\nenabled = false");
        w(&root, &format!("{B}/config/{HIL_NAME}"), &format!("# serial HIL: the flight config with recorded frames (made by hand)\n{hil}"));
        for n in ["kashan_loma_nano.cfg", "kashan2_gps_north.cfg", "hil_camera_serial.cfg"] {
            w(&root, &format!("{B}/config/{n}"), "[map]\nlens_cx = 1\n");
        }
        w(&root, &format!("{B}/config/serial_hil_imx_flight.cfg.orig"), "old\n");
        w(&root, &format!("{B}/config/.deleted_20261101-101010/two.cfg"), "[old]\n");
        std::os::unix::fs::symlink("Basir_HIL_7948b22", root.join("home/vns/Desktop/moj/Basir_HIL")).unwrap();
        // the recording, the kashan tiles and the DEM
        let mut rows = String::from("frame_index\tcamera_unix\tmatchbox_frame_counter\tfus_lat\tfus_lon\tfus_alt\n");
        for i in 0..40 {
            rows.push_str(&format!("{i}\t{}.0\t{}\t0.591700\t0.899700\t1650\n", 1049 + i, 162646 + 10 * i));
        }
        w(&root, &format!("{M}/data/poori_hil/timestamps_rebased.txt"), &rows);
        w(&root, &format!("{M}/data/Kashan_2/timestamps.txt"), &rows);
        w(&root, &format!("{M}/data/Kashan_2/frame_000000.jpg"), "jpeg");
        // the tile under the track at z18 and the ring around it
        let (lat, lon) = (0.5917f64.to_degrees(), 0.8997f64.to_degrees());
        let n = 2f64.powi(18);
        let x = ((lon + 180.0) / 360.0 * n) as i64;
        let y = ((1.0 - lat.to_radians().tan().asinh() / std::f64::consts::PI) / 2.0 * n) as i64;
        for dx in -4..=4 {
            for dy in -4..=4 {
                w(&root, &format!("{M}/data/map/kashan/18/{}/{}.png", x + dx, y + dy), "png");
            }
        }
        w(&root, &format!("{M}/data/map/flight_area/18/1/1.png"), "png");
        w(&root, &format!("{M}/data/map/DEM/esfahan.tif"), "not a real tiff");
        w(&root, "/_cmd/systemctl_show.txt", &format!("Id=basir-hil.service\nLoadState=loaded\nActiveState=active\nSubState=running\nUnitFileState=enabled\nMainPID=0\nWorkingDirectory={M}/Basir_HIL\nExecStart={{ path={M}/Basir_HIL/run_basir_hil.sh ; argv[]={M}/Basir_HIL/run_basir_hil.sh ; }}\nFragmentPath=/etc/systemd/system/basir-hil.service\n\nId=basir-bridge.service\nLoadState=not-found\n"));
        w(&root, "/_cmd/id.txt", "user=vns home=/home/vns groups=vns\n");
        root
    }

    fn probe(root: &Path, extra: &[&str]) -> ProbeReport {
        let mut cmd = std::process::Command::new("python3");
        cmd.args(["-I", "-B", "-", "--root"]).arg(root).args(["--sections", "identity,services,builds,runs"]).args(extra);
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        use std::io::Write;
        child.stdin.take().unwrap().write_all(station_core::probe::SCRIPT.as_bytes()).unwrap();
        ProbeReport::parse(&child.wait_with_output().unwrap().stdout).expect("probe JSON")
    }

    /// The probe of the board with the files a plan of `a` reads.
    fn probe_for(root: &Path, a: &Action) -> ProbeReport {
        let r = probe(root, &[]);
        let mut extra: Vec<String> = Vec::new();
        for f in actions::files_needed(&r, a) {
            extra.push("--file".into());
            extra.push(f);
        }
        if let Action::MakeSerialHil { recording, data_file, images_dir, tiles_root, dem_path, .. } = a {
            let req = configs::HilRequest { recording: recording.as_deref(), data_file: data_file.as_deref(), images_dir: images_dir.as_deref(), tiles_root: tiles_root.as_deref(), dem_path: dem_path.as_deref(), activate: false };
            let (stats, cov) = configs::make_hil_lookups(&r, &req);
            for st in stats {
                extra.push("--stat".into());
                extra.push(st);
            }
            if let Some((t, tiles, dem)) = cov {
                extra.extend(["--coverage".to_string(), t, "--tiles-root".into(), tiles, "--dem-path".into(), dem]);
            }
        }
        let refs: Vec<&str> = extra.iter().map(|s| s.as_str()).collect();
        probe(root, &refs)
    }

    async fn go(s: &ssh::Session, root: &Path, a: Action, unix: f64) -> actions::Plan {
        let r = probe_for(root, &a);
        let plan = actions::plan(&r, &a, r.files.as_deref().unwrap_or(&[]), unix).unwrap_or_else(|e| panic!("{a:?}: {e}"));
        let opts = RunOptions { root: Some(root.display().to_string()), dry_sudo: true, ..Default::default() };
        let out = actions::run(s, &plan, None, unix, "test", &opts).await;
        assert!(out.ok, "{a:?}: {:?}", out.error);
        plan
    }

    #[tokio::test]
    async fn two_configs_on_a_board() {
        let root = board();
        let port = start_server().await;
        let s = ssh::Session::connect(&target(port), &Credential::Password("test-pass".into()), &Options::default()).await.unwrap();
        let flight = format!("{B}/config/{FLIGHT_NAME}");
        let hil = format!("{B}/config/{HIL_NAME}");

        // 1. which is which: both read whole, in step, three configs, a copy and a folder too many
        let v = configs::view(&probe(&root, &[]));
        let (f, h) = (v.flight.as_ref().unwrap(), v.hil.as_ref().unwrap());
        assert_eq!((f.name.as_str(), f.by, f.active, f.camera), (FLIGHT_NAME, configs::FoundBy::RunScript, true, true));
        assert_eq!((h.name.as_str(), h.by, h.active, h.camera), (HIL_NAME, configs::FoundBy::Name, false, false));
        assert_eq!(h.data_file.as_deref(), Some("/home/vns/Desktop/moj/data/poori_hil/timestamps_rebased.txt"));
        assert_eq!((f.label.as_deref(), f.calibrated.as_deref()), (Some("TAKI_2026-10-18_HADI1"), Some("2026-10-18")));
        assert!(v.sync.as_ref().unwrap().differ.is_empty(), "{:?}", v.sync);
        assert!(v.tidy);
        assert_eq!(v.extras.len(), 5, "{:?}", v.extras);

        // 2. the clean-up: two configs left, the rest in the archive, nothing deleted
        go(&s, &root, Action::TidyConfigs { builds: vec![] }, 1_792_600_000.0).await;
        assert_eq!(names(&root, &format!("{B}/config")), vec![HIL_NAME, FLIGHT_NAME]);
        let arch = format!("{M}/.config_archive/Basir_HIL_7948b22_20261021-162640");
        assert_eq!(names(&root, &arch), vec![".deleted_20261101-101010", "hil_camera_serial.cfg", "kashan2_gps_north.cfg", "kashan_loma_nano.cfg", "serial_hil_imx_flight.cfg.orig"]);
        assert_eq!(read(&root, &format!("{arch}/.deleted_20261101-101010/two.cfg")), "[old]\n");
        assert!(read(&root, &format!("{M}/basir_station_audit.log")).contains("tidy_configs"));
        let v = configs::view(&probe(&root, &[]));
        assert!(!v.tidy && v.extras.is_empty(), "{:?}", v.extras);
        assert_eq!(v.archives.len(), 1);
        assert_eq!((v.archives[0].kind, v.archives[0].configs, v.archives[0].build.as_deref()), ("set_aside", 3, Some("Basir_HIL_7948b22")));

        // 3. and back again: every name returns, the empty archive folder goes
        go(&s, &root, Action::RestoreConfigs { archive: arch.clone() }, 0.0).await;
        assert_eq!(names(&root, &format!("{B}/config")).len(), 7);
        assert!(!root.join(arch.trim_start_matches('/')).exists());
        go(&s, &root, Action::TidyConfigs { builds: vec!["Basir_HIL".into()] }, 1_792_700_000.0).await;
        assert_eq!(names(&root, &format!("{B}/config")), vec![HIL_NAME, FLIGHT_NAME]);

        // 4. the settings form writes the flight config: the same keys go into the serial HIL config, its recording stays
        let changes = vec![
            KeyChange { key: "map.lens_cx".into(), value: "744.10".into() },
            KeyChange { key: "classical.gate_c".into(), value: "120".into() },
            KeyChange { key: "data.file".into(), value: "/home/vns/Desktop/moj/data/Kashan_2/timestamps.txt".into() },
        ];
        let plan = go(&s, &root, Action::SetConfigValues { config: flight.clone(), changes, restart: Some(false), sync: None }, 1_792_800_000.0).await;
        assert_eq!(plan.steps.iter().filter(|st| matches!(st, Step::EditFile { .. })).count(), 2);
        let (fk, hk) = (station_core::cfg::parse(&read(&root, &flight)).kv, station_core::cfg::parse(&read(&root, &hil)).kv);
        assert_eq!((fk["map.lens_cx"].as_str(), hk["map.lens_cx"].as_str(), hk["classical.gate_c"].as_str()), ("744.10", "744.10", "120"));
        assert_eq!(hk["data.file"], "/home/vns/Desktop/moj/data/poori_hil/timestamps_rebased.txt");
        assert_eq!(hk["map.tiles_root"], "/home/vns/Desktop/moj/data/map/kashan");
        assert!(configs::sync_diff(&fk, &hk).is_empty());
        // the copies of both old texts are in the archive, the config folder holds the two configs only
        assert_eq!(names(&root, &format!("{B}/config")), vec![HIL_NAME, FLIGHT_NAME]);
        assert_eq!(names(&root, &format!("{M}/.config_archive/Basir_HIL_7948b22_backups")).len(), 2);

        // 5. a calibration of the camera: both configs
        let c = Calibration { fx: 951.2, fy: 950.9, cx: 744.4, cy: 580.3, dist: vec![0.07, -0.09, 0.0, 0.0, 0.03], rms: 0.27, fov_x: 74.9, fov_y: 59.6, method: "ro".into(), views: 31, width: 1456, height: 1088, sigma_px: Some(1.1), date: "2026-11-08".into() };
        go(&s, &root, Action::ApplyCalibration { config: flight.clone(), label: "TAKI_2026-11-08_HADI3".into(), calibration: c }, 1_792_900_000.0).await;
        let (fk, hk) = (station_core::cfg::parse(&read(&root, &flight)).kv, station_core::cfg::parse(&read(&root, &hil)).kv);
        assert_eq!((fk["map.lens_cx"].as_str(), hk["map.lens_cx"].as_str(), hk["ground_speed.fx"].as_str()), ("744.40", "744.40", "951.20"));
        assert!(configs::sync_diff(&fk, &hk).is_empty());
        let v = configs::view(&probe(&root, &[]));
        assert_eq!(v.hil.as_ref().unwrap().label.as_deref(), Some("TAKI_2026-11-08_HADI3"), "the serial HIL config carries the new label too");

        // 6. edited by hand on the board: the drift shows, a re-sync puts it back, its recording kept
        let drifted = read(&root, &hil).replace("gate_c", "gate_c_old");
        w(&root, &hil, &drifted);
        let v = configs::view(&probe(&root, &[]));
        assert_eq!(v.sync.as_ref().unwrap().differ.len(), 2, "{:?}", v.sync);
        let resync = Action::MakeSerialHil { recording: None, data_file: None, images_dir: None, tiles_root: None, dem_path: None, activate: false };
        go(&s, &root, resync, 1_793_000_000.0).await;
        let v = configs::view(&probe(&root, &[]));
        assert!(v.sync.as_ref().unwrap().differ.is_empty() && v.hil.as_ref().unwrap().data_file.as_deref() == Some("/home/vns/Desktop/moj/data/poori_hil/timestamps_rebased.txt"));
        assert!(read(&root, &hil).starts_with("# BASIR Station: serial HIL config, made from serial_hil_imx_flight.cfg"));

        // 7. another recording: every path checked on the board, the map's coverage measured; a missing one refused
        let other = Action::MakeSerialHil { recording: None, data_file: Some(format!("{M}/data/Kashan_2/timestamps.txt")), images_dir: Some(format!("{M}/data/Kashan_2")), tiles_root: Some(format!("{M}/data/map/kashan")), dem_path: None, activate: true };
        let plan = go(&s, &root, other, 1_793_100_000.0).await;
        assert!(plan.notes.iter().any(|n| n.code == "hil.coverage_ok"), "{:?}", plan.notes.iter().map(|n| n.code).collect::<Vec<_>>());
        let hk = station_core::cfg::parse(&read(&root, &hil)).kv;
        assert_eq!(hk["data.file"], format!("{M}/data/Kashan_2/timestamps.txt"));
        assert!(read(&root, &format!("{B}/run_basir_hil.sh")).contains(&format!("CONFIG=\"{hil}\"")), "made active");
        let v = configs::view(&probe(&root, &[]));
        assert!(v.hil.as_ref().unwrap().active && !v.flight.as_ref().unwrap().active);
        assert_eq!(v.flight.as_ref().unwrap().by, configs::FoundBy::MadeFrom, "while the serial HIL config runs, its header names the flight config");
        let missing = Action::MakeSerialHil { recording: None, data_file: Some(format!("{M}/data/nowhere/timestamps.txt")), images_dir: None, tiles_root: None, dem_path: None, activate: false };
        let r = probe_for(&root, &missing);
        let e = actions::plan(&r, &missing, r.files.as_deref().unwrap_or(&[]), 0.0).unwrap_err().to_string();
        assert!(e.contains("not on the board") && e.contains("nowhere"), "{e}");
        let far = Action::MakeSerialHil { recording: None, data_file: None, images_dir: None, tiles_root: Some(format!("{M}/data/map/flight_area")), dem_path: None, activate: false };
        let r = probe_for(&root, &far);
        let e = actions::plan(&r, &far, r.files.as_deref().unwrap_or(&[]), 0.0).unwrap_err().to_string();
        assert!(e.contains("covers only 0 %"), "a map that is not under the recording: {e}");
        s.close().await;
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// A real 256x256 JPEG tile (fixtures/tiles), made unique by a comment segment after SOI.
fn tile(x: u32, y: u32) -> Vec<u8> {
    let base = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/tiles/18_ok_jpeg.png")).unwrap();
    let text = format!("tile {x} {y}");
    let mut v = base[..2].to_vec();
    v.extend_from_slice(&[0xFF, 0xFE]);
    v.extend_from_slice(&((text.len() + 2) as u16).to_be_bytes());
    v.extend_from_slice(text.as_bytes());
    v.extend_from_slice(&base[2..]);
    v
}

/// Tiles from this computer to a board, board to board, and back, each the safe way (checked at
/// both ends, md5-verified, renamed into place whole); bad tiles at the source are refused with
/// their reason and never arrive; the board's own script reads the result, the derived
/// metadata.json passes the BASIR-style check, and the comparison then finds nothing missing.
#[tokio::test]
async fn map_tiles_travel_both_ways() {
    use station_core::maps::{self, CfgZoom, Region};
    use station_core::maptransfer::{self, Mode, Side, Spec, MAPS_SCRIPT};

    let port = start_server().await;
    let s = Arc::new(ssh::Session::connect(&target(port), &Credential::Password("test-pass".into()), &Options::default()).await.unwrap());
    let base = std::env::temp_dir().join(format!("map_e2e_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let pc = base.join("pc/merged_all");
    for x in 100..140u32 {
        for y in 7..(7 + x % 9) {
            let d = pc.join(format!("18/{x}"));
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join(format!("{y}.png")), tile(x, y)).unwrap();
        }
    }
    // what a downloader leaves behind: an error page and a cut-off tile, both named like tiles
    std::fs::create_dir_all(pc.join("18/140")).unwrap();
    std::fs::write(pc.join("18/140/7.png"), b"<!DOCTYPE html><html><body>429 Too Many Requests</body></html>").unwrap();
    let t = tile(140, 8);
    std::fs::write(pc.join("18/140/8.png"), &t[..t.len() / 2]).unwrap();
    std::fs::write(pc.join("metadata.json"), br#"{"minzoom": 16, "maxzoom": 19, "attribution": "kept", "tilesize": "256"}"#).unwrap();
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
    let good = local.n - 2;

    let (_c, rx) = tokio::sync::watch::channel(false);
    let send = |src: Side, dst: Side, files: Vec<String>| Spec { id: "m".into(), src, dst, files, est_bytes: 0, fix_meta: true, meta_zooms: None, mode: Mode::Tiles, overwrite: false };
    let board = |root: &std::path::Path| Side::Board { session: s.clone(), root: root.display().to_string() };

    let p = maptransfer::run(send(Side::Local(pc.clone()), board(&board_a), files.clone()), rx.clone(), &|_| {}).await;
    assert_eq!((p.state.as_str(), p.files_done), ("done", local.n), "{:?}", p.error);
    assert_eq!((p.sent, p.verified, p.rejected_source, p.rejected_target, p.mismatched, p.lost), (good, good, 2, 0, 0, 0), "{:?}", p.problems);
    let reasons: Vec<&str> = p.problems.iter().map(|x| x.reason.as_str()).collect();
    assert_eq!(reasons, vec!["html", "truncated"]);
    let a = inventory(&board_a).await;
    assert_eq!(a.index.n, good);
    assert!(a.meta_faults.is_empty(), "derived metadata must match the tiles: {:?}", a.meta_faults);
    assert_eq!(a.index.meta.as_ref().unwrap()["minzoom"], 18, "metadata is derived on the board, never copied");
    assert_eq!(a.index.meta.as_ref().unwrap()["tilesize"], 256, "an integer BASIR can read");
    let bad: std::collections::BTreeSet<String> = p.refused_source.iter().cloned().collect();
    let flight = CfgZoom { min_zoom: Some(18), max_zoom: Some(18), default_zoom: Some(18), classical_tiles: None };
    let v = maps::verify_target(&local, &a.index, &Region::All, &[18], Some(&flight), &bad);
    assert!(v.ok, "{v:?}");
    assert_eq!((v.present, v.missing, v.missing_bad_source, v.basir_zoom), (good, 0, 2, Some([18, 18])));
    // the same copy again: nothing new, the two bad ones are refused again and nothing breaks
    let again = maps::missing_paths(&local, Some(&a.index), &[], &Region::All);
    assert_eq!(again.len(), 2);
    for f in &files {
        if !again.contains(f) {
            assert_eq!(std::fs::read(pc.join(f)).unwrap(), std::fs::read(board_a.join(f)).unwrap(), "{f}");
        }
    }

    // board to board, only a box of it, through the board's own sender; a tile that went bad on
    // board A meanwhile is refused there
    let bbox = [maps::tile2lon(110.0, 18), maps::tile2lat(12.0, 18), maps::tile2lon(120.0, 18), maps::tile2lat(7.0, 18)];
    let part = maps::missing_paths(&a.index, None, &[], &Region::Box { bbox });
    assert!(!part.is_empty() && (part.len() as u64) < good);
    std::fs::write(board_a.join(&part[0]), b"").unwrap();
    let p = maptransfer::run(send(board(&board_a), board(&board_b), part.clone()), rx.clone(), &|_| {}).await;
    assert_eq!(p.state, "done", "{:?}", p.error);
    let n = part.len() as u64 - 1;
    assert_eq!((p.sent, p.verified, p.rejected_source, p.mismatched, p.lost), (n, n, 1, 0, 0), "{:?}", p.problems);
    assert_eq!(p.problems[0].reason, "empty");
    let b = inventory(&board_b).await;
    assert_eq!(b.index.n, n);
    let v = maps::verify_target(&a.index, &b.index, &Region::Box { bbox }, &[18], Some(&flight), &p.refused_source.iter().cloned().collect());
    assert!(v.ok && v.missing == 0 && v.missing_bad_source == 1, "{v:?}");
    std::fs::write(board_a.join(&part[0]), std::fs::read(pc.join(&part[0])).unwrap()).unwrap();

    // board to this computer, byte for byte
    let all = maps::missing_paths(&a.index, None, &[], &Region::All);
    let p = maptransfer::run(send(board(&board_a), Side::Local(back.clone()), all.clone()), rx.clone(), &|_| {}).await;
    assert_eq!(p.state, "done", "{:?}", p.error);
    assert_eq!((p.verified, p.rejected_source), (all.len() as u64, 0), "{:?}", p.problems);
    for f in &all {
        assert_eq!(std::fs::read(pc.join(f)).unwrap(), std::fs::read(back.join(f)).unwrap(), "{f}");
    }

    // a copy cut in the middle (the station killed, the cable pulled): the board's receiver keeps
    // the whole verified tiles and nothing of the tile it was receiving
    let board_c = base.join("board_c/merged_all");
    let mut stream = Vec::new();
    let names: Vec<String> = (0..4).map(|i| format!("18/300/{i}.png")).collect();
    for (i, n) in names.iter().enumerate() {
        let d = tile(300, i as u32);
        let mut member = |name: &str, data: &[u8]| {
            stream.extend_from_slice(&maptransfer::tar_header(name, data.len() as u64));
            stream.extend_from_slice(data);
            stream.resize(stream.len() + (512 - data.len() % 512) % 512, 0);
        };
        member(n, &d);
        member(".basir-md5", format!("{:x}", md5::compute(&d)).as_bytes());
    }
    let cut = stream.len() - 3000; // inside the last tile
    let cmd = format!("python3 -c {} --recv {}", ssh::shell_quote(maptransfer::TILES_IO), ssh::shell_quote(&board_c.display().to_string()));
    let mut proc = s.spawn(&cmd).await.unwrap();
    let mut w = proc.stdin();
    w.write_all(&stream[..cut]).await.unwrap();
    w.flush().await.unwrap();
    drop(w);
    tokio::time::sleep(Duration::from_millis(300)).await;
    proc.close_stdin().await.unwrap(); // the stream ends there, as when the link goes
    let mut out = Vec::new();
    while let Some(c) = proc.next_stdout().await {
        out.extend(c);
    }
    let text = String::from_utf8_lossy(&out);
    assert_eq!(proc.exit, Some(3), "{text}");
    assert_eq!(text.lines().filter(|l| l.starts_with("ok\t")).count(), 3, "{text}");
    let mut left: Vec<String> = std::fs::read_dir(board_c.join("18/300")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    left.sort();
    assert_eq!(left, vec!["0.png", "1.png", "2.png"], "no partial tile and no .part under the cut");
    let _ = std::fs::remove_dir_all(&base);
}

/// The map page's new way: a concave polygon with a hole, drawn over a folder on this computer (an
/// external disk), sent to a board the safe way, then checked as BASIR reads it; holes that neither
/// copy has come out exactly; and a copy of one level with metadata.json limited to it is read by
/// BASIR's rules as that level only (z18 then "hidden", the classical stage warned off).
#[tokio::test]
async fn a_polygon_region_goes_from_a_disk_to_a_board_and_is_verified() {
    use std::collections::BTreeSet;
    use station_core::maps::{self, CfgZoom, Region};
    use station_core::maptransfer::{self, Mode, Side, Spec, MAPS_SCRIPT};

    let port = start_server().await;
    let s = Arc::new(ssh::Session::connect(&target(port), &Credential::Password("test-pass".into()), &Options::default()).await.unwrap());
    let base = std::env::temp_dir().join(format!("map_poly_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let disk = base.join("usb/maps/merged_all");
    let (x0, y0) = (167_650u32, 105_600u32);
    for x in x0..x0 + 30 {
        for y in y0..y0 + 20 {
            let d = disk.join(format!("18/{x}"));
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join(format!("{y}.png")), tile(x, y)).unwrap();
        }
    }
    for x in x0 / 2..x0 / 2 + 15 {
        for y in y0 / 2..y0 / 2 + 10 {
            let d = disk.join(format!("17/{x}"));
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join(format!("{y}.png")), tile(x, y)).unwrap();
        }
    }
    // the operator picks the disk's folder, not the tile root
    assert_eq!(maps::find_tile_root(&base.join("usb")), disk);
    let local = maps::scan_local(&disk, &|_, _| {});
    // an L-shaped outline in tile units, reaching 8 columns past the disk's tiles, with a hole
    let ll = |x: f64, y: f64| [maps::tile2lat(y, 18), maps::tile2lon(x, 18)];
    let (fx, fy) = (f64::from(x0), f64::from(y0));
    let outline = vec![ll(fx + 2.3, fy + 1.6), ll(fx + 37.5, fy + 1.6), ll(fx + 37.5, fy + 8.4), ll(fx + 12.2, fy + 8.4), ll(fx + 12.2, fy + 18.7), ll(fx + 2.3, fy + 18.7)];
    let hole = vec![ll(fx + 4.5, fy + 10.5), ll(fx + 8.5, fy + 10.5), ll(fx + 8.5, fy + 14.5), ll(fx + 4.5, fy + 14.5)];
    let poly = Region::Polygon { rings: vec![outline, hole], buffer_km: 0.0 };
    let want = maps::region_tiles(&poly, 18).unwrap();
    let n = |m: &std::collections::BTreeMap<u32, maps::Runs>| m.values().map(|r| maps::rl_len(r)).sum::<u64>();
    let on_disk: u64 = want.iter().filter(|(x, _)| **x < x0 + 30).map(|(_, r)| maps::rl_len(&maps::rl_clip(r, y0, y0 + 19))).sum();
    assert!(on_disk > 100 && on_disk < 600, "{on_disk}");
    let files = maps::missing_paths(&local, None, &[18], &poly);
    assert_eq!(files.len() as u64, on_disk, "exactly the polygon's tiles the disk has");
    assert!(!files.contains(&format!("18/{}/{}.png", x0 + 6, y0 + 12)), "the hole stays out");
    assert!(!files.contains(&format!("18/{}/{}.png", x0 + 20, y0 + 15)), "the notch of the L stays out");

    let inventory = |root: &std::path::Path| {
        let s = s.clone();
        let cmd = format!("python3 - --inventory {}", ssh::shell_quote(&root.display().to_string()));
        async move {
            let out = s.exec(&cmd, Some(MAPS_SCRIPT.as_bytes()), Duration::from_secs(30)).await.unwrap();
            serde_json::from_slice::<maps::Inventory>(&out.stdout).unwrap()
        }
    };
    let board_root = base.join("board/merged_all");
    let board = Side::Board { session: s.clone(), root: board_root.display().to_string() };
    let (_c, rx) = tokio::sync::watch::channel(false);
    let spec = Spec { id: "p".into(), src: Side::Local(disk.clone()), dst: board.clone(), files: files.clone(), est_bytes: 0, fix_meta: true, meta_zooms: Some(vec![18]), mode: Mode::Tiles, overwrite: false };
    let p = maptransfer::run(spec, rx.clone(), &|_| {}).await;
    assert_eq!((p.state.as_str(), p.sent, p.verified, p.rejected_source, p.mismatched, p.lost), ("done", on_disk, on_disk, 0, 0, 0), "{:?}", p.error);
    let a = inventory(&board_root).await;
    assert_eq!(a.index.n, on_disk);
    for f in &files {
        assert_eq!(std::fs::read(disk.join(f)).unwrap(), std::fs::read(board_root.join(f)).unwrap(), "{f}");
    }
    let flight = CfgZoom { min_zoom: Some(18), max_zoom: Some(18), default_zoom: Some(18), classical_tiles: Some(true) };
    let v = maps::verify_target_with(&local, &a.index, &poly, &[18], Some(&flight), &BTreeSet::new(), Some(&[18]));
    assert!(v.ok && v.warnings.is_empty(), "{v:?}");
    assert_eq!((v.wanted, v.present, v.missing, v.basir_zoom), (on_disk, on_disk, 0, Some([18, 18])));
    // the coverage of the polygon on the board now: nothing missing that the disk has, and the
    // holes are exactly the polygon's tiles past the disk's edge
    let c = &maps::compare(&local, Some(&a.index), &poly)[1];
    assert_eq!((c.z, c.missing, c.wanted, c.nowhere), (18, 0, Some(n(&want)), Some(n(&want) - on_disk)));
    let holes = maps::holes(&poly, 18, &[&a.index, &local]).unwrap();
    assert_eq!(n(&holes), n(&want) - on_disk);
    assert!(holes.keys().all(|x| *x >= x0 + 30), "holes only past the disk's tiles");

    // z17 next, with metadata.json naming z17 only: the board's own script writes it (--zooms)
    let files17 = maps::missing_paths(&local, Some(&a.index), &[17], &poly);
    assert!(!files17.is_empty() && files17.iter().all(|f| f.starts_with("17/")));
    let spec = Spec { id: "q".into(), src: Side::Local(disk.clone()), dst: board.clone(), files: files17.clone(), est_bytes: 0, fix_meta: true, meta_zooms: Some(vec![17]), mode: Mode::Tiles, overwrite: false };
    let p = maptransfer::run(spec, rx.clone(), &|_| {}).await;
    assert_eq!((p.state.as_str(), p.verified), ("done", files17.len() as u64), "{:?}", p.error);
    let b = inventory(&board_root).await;
    let m = b.index.meta.as_ref().unwrap();
    assert_eq!((m["minzoom"].as_i64(), m["maxzoom"].as_i64()), (Some(17), Some(17)), "{m}");
    assert_eq!(maps::basir_meta_int(b.index.meta_raw.as_deref().unwrap(), "maxzoom"), 17);
    let cfg = CfgZoom { min_zoom: Some(17), max_zoom: Some(18), default_zoom: Some(18), classical_tiles: Some(true) };
    let v = maps::verify_target_with(&local, &b.index, &poly, &[17], Some(&cfg), &BTreeSet::new(), Some(&[17]));
    let codes: Vec<&str> = v.warnings.iter().map(|w| w.code.as_str()).collect();
    assert!(v.ok, "{v:?}");
    assert_eq!((v.basir_zoom, codes), (Some([17, 17]), vec!["hidden", "classical_off"]));
    // and re-derived from everything on the board, both levels count again
    let r = maptransfer::fix_meta(&board).await.unwrap();
    assert!(r.contains("minzoom=17 maxzoom=18"), "{r}");
    let c = inventory(&board_root).await;
    let v = maps::verify_target_with(&local, &c.index, &poly, &[17, 18], Some(&cfg), &BTreeSet::new(), None);
    assert!(v.ok && v.warnings.is_empty(), "{v:?}");
    s.close().await;
    let _ = std::fs::remove_dir_all(&base);
}

/// Speed of a copy to a board over SSH (loopback here), the old way (tar -x) against the safe way
/// (checked, md5-verified, synced, renamed): `cargo test -p station-core --test ssh_loopback
/// copy_speed -- --ignored --nocapture` (BASIR_SPEED_DIR picks the disk, BASIR_SPEED_N the count).
#[tokio::test]
#[ignore]
async fn copy_speed() {
    use station_core::maptransfer::{self, Mode, Side, Spec};
    let n: u32 = std::env::var("BASIR_SPEED_N").ok().and_then(|v| v.parse().ok()).unwrap_or(10_000);
    let port = start_server().await;
    let s = Arc::new(ssh::Session::connect(&target(port), &Credential::Password("test-pass".into()), &Options::default()).await.unwrap());
    let base = std::path::PathBuf::from(std::env::var("BASIR_SPEED_DIR").unwrap_or_else(|_| std::env::temp_dir().display().to_string())).join(format!("copy_speed_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let pc = base.join("pc");
    let mut files = Vec::new();
    for i in 0..n {
        let (x, y) = (160_000 + i / 300, 100_000 + i % 300);
        let rel = format!("18/{x}/{y}.png");
        std::fs::create_dir_all(pc.join(format!("18/{x}"))).unwrap();
        std::fs::write(pc.join(&rel), tile(x, y)).unwrap();
        files.push(rel);
    }
    let bytes: u64 = files.iter().map(|f| std::fs::metadata(pc.join(f)).unwrap().len()).sum();
    println!("{n} tiles, {:.1} MB, mean {} B", bytes as f64 / 1e6, bytes / u64::from(n));
    for (name, mode, board) in [("board, old: tar -x", Mode::Raw, true), ("board, safe: checked+md5+sync+rename", Mode::Tiles, true), ("folder here, safe", Mode::Tiles, false)] {
        let dst = base.join(format!("board_{mode:?}_{board}"));
        let (_c, rx) = tokio::sync::watch::channel(false);
        let dst = if board { Side::Board { session: s.clone(), root: dst.display().to_string() } } else { Side::Local(dst) };
        let spec = Spec { id: "s".into(), src: Side::Local(pc.clone()), dst, files: files.clone(), est_bytes: bytes, fix_meta: false, meta_zooms: None, mode, overwrite: false };
        let t0 = std::time::Instant::now();
        let p = maptransfer::run(spec, rx, &|_| {}).await;
        let dt = t0.elapsed().as_secs_f64();
        assert_eq!(p.state, "done", "{:?}", p.error);
        println!("{name:40} {dt:6.2} s  {:7.0} tiles/s  {:6.1} MB/s  verified {}", f64::from(n) / dt, bytes as f64 / 1e6 / dt, p.verified);
    }
    let _ = std::fs::remove_dir_all(&base);
}

/// BASIR from a full software copy on this computer onto a "board" (a folder here): md5 here,
/// upload resumed from a cut-off `.part`, the board's md5, the listing, what it replaces kept,
/// extraction without the old root agent, every file checked at its size, the `Basir_HIL` link;
/// then a second run finds the archive already there and does not send it again.
#[tokio::test]
async fn software_copy_from_a_local_archive() {
    use station_core::restore::{self, Root, Spec};
    use tokio::sync::watch;

    let port = start_server().await;
    let s = ssh::Session::connect(&target(port), &Credential::Password("test-pass".into()), &Options::default()).await.unwrap();
    let base = std::env::temp_dir().join(format!("restore_e2e_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    // the tree a full copy is made from, as on vns
    let src = base.join("src");
    let moj = src.join("home/vns/Desktop/moj");
    let put = |p: &std::path::Path, b: &[u8]| {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b).unwrap();
    };
    put(&moj.join("Basir_HIL_06314e5/run_basir_hil.sh"), b"#!/bin/bash\nBASE_DIR=\"/home/vns/Desktop/moj/Basir_HIL\"\nCONFIG=\"$BASE_DIR/config/serial_hil_imx_flight.cfg\"\nexec ./build/basir \"$CONFIG\" --no-viz\n");
    put(&moj.join("Basir_HIL_06314e5/build/basir"), &vec![7u8; 300_000]);
    let flight_cfg = "# TAKI_2026-10-18_HADI1\n[data]\nfile = /home/vns/Desktop/moj/data/Kashan_2/timestamps.txt\nimages_dir = /home/vns/Desktop/moj/data/Kashan_2\n\n[map]\nlens_cx = 713.6\ntiles_root = /home/vns/Desktop/moj/data/map/tiles\ndem_path = /home/vns/Desktop/moj/data/map/DEM/esfahan.tif\n\n[hil_camera_serial]\nenabled = true\n";
    put(&moj.join("Basir_HIL_06314e5/config/serial_hil_imx_flight.cfg"), flight_cfg.as_bytes());
    // what BASIR's git and the source board leave in a config folder
    put(&moj.join("Basir_HIL_06314e5/config/kashan_loma_nano.cfg"), b"[map]\nlens_cx = 1\n");
    put(&moj.join("Basir_HIL_06314e5/config/abyek_rgb_full.cfg"), b"[map]\nlens_cx = 2\n");
    put(&moj.join("Basir_HIL_06314e5/config/serial_hil_imx_flight.cfg.orig"), b"old\n");
    put(&moj.join("Basir_HIL_06314e5/config/.deleted_20261101-101010/old.cfg"), b"[old]\n");
    put(&moj.join("runtime_libs/libnvinfer.so.10"), &vec![1u8; 200_000]);
    put(&moj.join("switch_basir.sh"), b"#!/bin/bash\n");
    put(&moj.join("data/map/classical/old.bmos"), b"bmos");
    put(&src.join("etc/systemd/system/basir-hil.service"), b"[Service]\nExecStart=/home/vns/Desktop/moj/Basir_HIL/run_basir_hil.sh\n");
    put(&src.join("etc/systemd/system/basir-bridge.service"), b"[Service]\n");
    put(&src.join("etc/systemd/system/basir-agent.service"), b"[Service]\nUser=root\n");
    put(&src.join("opt/basir-agent/agent.py"), b"print('root')\n");
    std::fs::create_dir_all(src.join("etc/systemd/system/multi-user.target.wants")).unwrap();
    std::os::unix::fs::symlink("../basir-agent.service", src.join("etc/systemd/system/multi-user.target.wants/basir-agent.service")).unwrap();
    std::os::unix::fs::symlink("Basir_HIL_06314e5", moj.join("Basir_HIL")).unwrap();
    let local = base.join("artifacts");
    std::fs::create_dir_all(&local).unwrap();
    let archive = local.join("basir_full_06314e5_20261017.tar.zst");
    let st = std::process::Command::new("tar").arg("-I").arg("zstd").arg("-cf").arg(&archive).arg("-C").arg(&src).arg("home").arg("etc").arg("opt").status().unwrap();
    assert!(st.success());
    let md5 = format!("{:x}", md5::compute(std::fs::read(&archive).unwrap()));
    std::fs::write(local.join("README.md"), format!("`basir_full_06314e5_20261017.tar.zst` is small, md5 `{md5}`.\n")).unwrap();
    let a = restore::describe(&archive).unwrap();
    assert_eq!(a.expected_md5.as_deref(), Some(md5.as_str()));

    // the board: an older build of the same name and an interrupted upload
    let board = base.join("board");
    let bmoj = board.join("home/vns/Desktop/moj");
    put(&bmoj.join("Basir_HIL_06314e5/old.txt"), b"old build");
    put(&bmoj.join("data/map/DEM/esfahan.tif"), b"dem stays");
    // the recording the flight config names, and its map: the serial HIL config can be made on it
    put(&bmoj.join("data/Kashan_2/timestamps.txt"), b"frame_index\tcamera_unix\n0\t1.0\n");
    put(&bmoj.join("data/Kashan_2/frame_000000.jpg"), b"jpeg");
    put(&bmoj.join("data/map/tiles/18/1/1.png"), b"png");
    let incoming = board.join("home/vns/basir_incoming");
    let remote = incoming.join(&a.name);
    let bytes = std::fs::read(&archive).unwrap();
    put(&std::path::PathBuf::from(format!("{}.part", remote.display())), &bytes[..bytes.len() / 3]);

    let spec = |id: &str| Spec {
        id: id.into(),
        archive: a.clone(),
        remote_path: remote.display().to_string(),
        root: board.display().to_string(),
        user: "vns".into(),
        root_access: Root::AsUser,
        enable_units: false,
        delete_archive: false,
        stamp: "1700000000".into(),
    };
    let phases = std::sync::Mutex::new(Vec::<String>::new());
    let (_tx, rx) = watch::channel(false);
    let report = |p: &station_core::maptransfer::Progress| {
        let mut v = phases.lock().unwrap();
        if v.last() != Some(&p.phase) {
            v.push(p.phase.clone());
        }
    };
    let p = restore::run(&s, spec("r1"), rx.clone(), &report).await;
    assert_eq!(p.state, "done", "{:?}", p.error);
    assert_eq!(*phases.lock().unwrap(), vec!["md5", "upload", "board_md5", "list", "extract", "verify", "configs", "enable"]);
    assert_eq!(std::fs::read(&remote).unwrap(), bytes, "the resumed upload is the archive byte for byte");
    assert_eq!(std::fs::read(bmoj.join("Basir_HIL_06314e5/build/basir")).unwrap().len(), 300_000);
    assert!(bmoj.join("runtime_libs/libnvinfer.so.10").is_file());
    // what it replaced is kept; the data folder is merged into, never moved
    assert_eq!(std::fs::read_to_string(bmoj.join("Basir_HIL_06314e5.prev_1700000000/old.txt")).unwrap(), "old build");
    assert!(!bmoj.join("Basir_HIL_06314e5/old.txt").exists());
    assert_eq!(std::fs::read_to_string(bmoj.join("data/map/DEM/esfahan.tif")).unwrap(), "dem stays");
    assert!(bmoj.join("data/map/classical/old.bmos").is_file());
    // the old root agent and the boot links never arrive
    assert!(board.join("etc/systemd/system/basir-hil.service").is_file());
    assert!(!board.join("etc/systemd/system/basir-agent.service").exists());
    assert!(!board.join("opt/basir-agent").exists());
    assert!(!board.join("etc/systemd/system/multi-user.target.wants/basir-agent.service").exists());
    assert_eq!(std::fs::read_link(bmoj.join("Basir_HIL")).unwrap(), std::path::PathBuf::from("Basir_HIL_06314e5"));
    assert!(std::fs::read_to_string(bmoj.join("basir_symlink_history.txt")).unwrap().contains("Basir_HIL_06314e5"));
    let meta = p.meta.unwrap();
    assert!(meta.contains(&md5));
    // two configs left: the flight config and the serial HIL config made from it; the rest set aside, not deleted
    let cdir = bmoj.join("Basir_HIL_06314e5/config");
    let mut left: Vec<String> = std::fs::read_dir(&cdir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
    left.sort();
    assert_eq!(left, vec!["serial_hil_dataset.cfg", "serial_hil_imx_flight.cfg"], "{meta}");
    assert!(meta.contains("configs: serial_hil_imx_flight.cfg + serial_hil_dataset.cfg (made), 4 set aside"), "{meta}");
    assert_eq!(std::fs::read_to_string(cdir.join("serial_hil_imx_flight.cfg")).unwrap(), flight_cfg, "the flight config as it came");
    let hil = std::fs::read_to_string(cdir.join("serial_hil_dataset.cfg")).unwrap();
    let (fk, hk) = (station_core::cfg::parse(flight_cfg).kv, station_core::cfg::parse(&hil).kv);
    assert!(station_core::configs::sync_diff(&fk, &hk).is_empty() && hk["hil_camera_serial.enabled"] == "false", "{hil}");
    let arch: Vec<std::path::PathBuf> = std::fs::read_dir(bmoj.join(".config_archive")).unwrap().map(|e| e.unwrap().path()).collect();
    assert_eq!(arch.len(), 1);
    let mut kept: Vec<String> = std::fs::read_dir(&arch[0]).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
    kept.sort();
    assert_eq!(kept, vec![".deleted_20261101-101010", "abyek_rgb_full.cfg", "kashan_loma_nano.cfg", "serial_hil_imx_flight.cfg.orig"]);
    assert_eq!(std::fs::read_to_string(arch[0].join(".deleted_20261101-101010/old.cfg")).unwrap(), "[old]\n");
    assert!(std::fs::read_to_string(bmoj.join("basir_station_audit.log")).unwrap().contains("tidy_configs"));

    // again: the archive is on the board already (its md5 checked there), nothing is sent
    phases.lock().unwrap().clear();
    let p = restore::run(&s, spec("r2"), rx.clone(), &report).await;
    assert_eq!(p.state, "done", "{:?}", p.error);
    assert_eq!(p.kept, 1);
    assert!(!phases.lock().unwrap().contains(&"upload".to_string()));

    // a copy that is not what its README says is refused before anything leaves this computer
    let mut bad = a.clone();
    bad.expected_md5 = Some("0".repeat(32));
    let mut sp = spec("r3");
    sp.archive = bad;
    sp.remote_path = incoming.join("other.tar.zst").display().to_string();
    let p = restore::run(&s, sp, rx.clone(), &|_: &station_core::maptransfer::Progress| {}).await;
    assert_eq!(p.state, "failed");
    assert!(p.error.unwrap().starts_with("archive_md5:"));
    assert!(!incoming.join("other.tar.zst.part").exists());

    // an archive for another user is refused before it is extracted
    let mut sp = spec("r4");
    sp.user = "jetson".into();
    let p = restore::run(&s, sp, rx, &|_: &station_core::maptransfer::Progress| {}).await;
    assert_eq!(p.state, "failed");
    assert_eq!(p.error.as_deref(), Some("archive_user:vns:jetson"));
    s.close().await;
    let _ = std::fs::remove_dir_all(&base);
}

/// BASIR copied from one board to another (the Software page's copy, two folders of this computer here): the
/// source board's whole config folder arrives, and the target ends with its flight config and the serial-HIL
/// config made from it; the rest is set aside beside the builds, nothing deleted.
#[tokio::test]
async fn a_copy_from_another_board_ends_with_two_configs() {
    use station_core::configs::{FLIGHT_NAME, HIL_NAME};
    use station_core::restore::Root;
    use station_core::software_copy::{self, CopySpec};
    use tokio::sync::watch;

    let port = start_server().await;
    let src_s = Arc::new(ssh::Session::connect(&target(port), &Credential::Password("test-pass".into()), &Options::default()).await.unwrap());
    let dst_s = Arc::new(ssh::Session::connect(&target(port), &Credential::Password("test-pass".into()), &Options::default()).await.unwrap());
    let base = std::env::temp_dir().join(format!("copy_e2e_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let put = |p: &std::path::Path, b: &[u8]| {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b).unwrap();
    };
    // the source board: the build the service runs, with BASIR's git configs and what deletions left
    let (src, dst) = (base.join("src"), base.join("dst"));
    let smoj = src.join("home/vns/Desktop/moj");
    let b = smoj.join("Basir_HIL_06314e5");
    put(&b.join("run_basir_hil.sh"), b"#!/bin/bash\nBASE_DIR=\"/home/vns/Desktop/moj/Basir_HIL\"\nCONFIG=\"$BASE_DIR/config/serial_hil_imx_flight.cfg\"\nexec ./build/basir \"$CONFIG\" --no-viz\n");
    put(&b.join("build/basir"), &vec![7u8; 100_000]);
    let flight = "# TAKI_2026-10-18_HADI1\n[data]\nfile = /home/vns/Desktop/moj/data/Kashan_2/timestamps.txt\nimages_dir = /home/vns/Desktop/moj/data/Kashan_2\n\n[map]\ntiles_root = /home/vns/Desktop/moj/data/map/tiles\ndem_path = /home/vns/Desktop/moj/data/map/DEM/esfahan.tif\n\n[hil_camera_serial]\nenabled = true\n";
    put(&b.join(format!("config/{FLIGHT_NAME}")), flight.as_bytes());
    for i in 0..20 {
        put(&b.join(format!("config/kashan_{i}.cfg")), b"[map]\nlens_cx = 1\n");
    }
    put(&b.join("config/serial_hil_imx_flight.cfg.20261021-162640.station.bak"), b"old\n");
    put(&b.join("config/.deleted_20261101-101010/two.cfg"), b"[old]\n");
    put(&smoj.join("runtime_libs/libnvinfer.so.10"), &vec![1u8; 50_000]);
    // the target board: its own recording, map and DEM
    let dmoj = dst.join("home/vns/Desktop/moj");
    put(&dmoj.join("data/Kashan_2/timestamps.txt"), b"frame_index\tcamera_unix\n0\t1.0\n");
    put(&dmoj.join("data/Kashan_2/frame_000000.jpg"), b"jpeg");
    put(&dmoj.join("data/map/tiles/18/1/1.png"), b"png");
    put(&dmoj.join("data/map/DEM/esfahan.tif"), b"dem");
    let spec = CopySpec {
        id: "copy1".into(),
        src: src_s.clone(),
        dst: dst_s.clone(),
        src_moj: smoj.display().to_string(),
        dst_moj: dmoj.display().to_string(),
        build: "Basir_HIL_06314e5".into(),
        entries: vec!["Basir_HIL_06314e5".into(), "runtime_libs".into()],
        units: vec![],
        bytes: 150_000,
        replaces: false,
        root: Root::AsUser,
        src_fs: src.display().to_string(),
        dst_fs: dst.display().to_string(),
    };
    let (_tx, rx) = watch::channel(false);
    let p = software_copy::run(spec, rx, &|_: &station_core::maptransfer::Progress| {}).await;
    assert_eq!(p.state, "done", "{:?}", p.error);
    let meta = p.meta.clone().unwrap_or_default();
    assert!(meta.contains("configs: serial_hil_imx_flight.cfg + serial_hil_dataset.cfg (made), 22 set aside"), "{meta}");
    assert_eq!(std::fs::read_link(dmoj.join("Basir_HIL")).unwrap(), std::path::PathBuf::from("Basir_HIL_06314e5"));
    assert!(dmoj.join("runtime_libs/libnvinfer.so.10").is_file());
    let cdir = dmoj.join("Basir_HIL_06314e5/config");
    let mut left: Vec<String> = std::fs::read_dir(&cdir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
    left.sort();
    assert_eq!(left, vec![HIL_NAME, FLIGHT_NAME]);
    let (fk, hk) = (station_core::cfg::parse(flight).kv, station_core::cfg::parse(&std::fs::read_to_string(cdir.join(HIL_NAME)).unwrap()).kv);
    assert!(station_core::configs::sync_diff(&fk, &hk).is_empty() && hk["hil_camera_serial.enabled"] == "false");
    let arch: Vec<std::path::PathBuf> = std::fs::read_dir(dmoj.join(".config_archive")).unwrap().map(|e| e.unwrap().path()).collect();
    assert_eq!(arch.len(), 1);
    assert_eq!(std::fs::read_dir(&arch[0]).unwrap().count(), 22);
    assert_eq!(std::fs::read_to_string(arch[0].join(".deleted_20261101-101010/two.cfg")).unwrap(), "[old]\n");
    // the source board is left as it was
    assert_eq!(std::fs::read_dir(b.join("config")).unwrap().count(), 23);
    src_s.close().await;
    dst_s.close().await;
    let _ = std::fs::remove_dir_all(&base);
}

/// The camera driver's root steps on a "board" (a folder): the module and the overlay land with
/// their md5, extlinux.conf is edited only if it is still what was read, and what is replaced is kept.
#[tokio::test]
async fn camera_driver_files_go_in_place_checked() {
    use station_core::actions::{self, RunOptions, Step};
    use station_core::camera_driver::{self, BootFacts, FileFact, KERNEL};

    let port = start_server().await;
    let s = ssh::Session::connect(&target(port), &Credential::Password("test-pass".into()), &Options::default()).await.unwrap();
    let root = std::env::temp_dir().join(format!("camdrv_e2e_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let ext = "DEFAULT primary\n\nLABEL primary\n      MENU LABEL primary kernel\n      LINUX /boot/Image\n      FDT /boot/dtb/kernel_tegra234-p3768-0000+p3767-0005-nv-super.dtb\n      INITRD /boot/initrd\n      APPEND ${cbootargs} root=/dev/nvme0n1p1 rw\n";
    std::fs::create_dir_all(root.join("boot/extlinux")).unwrap();
    std::fs::write(root.join("boot/extlinux/extlinux.conf"), ext).unwrap();
    let facts = BootFacts {
        kernel: KERNEL.into(),
        extlinux: FileFact { path: "/boot/extlinux/extlinux.conf".into(), exists: true, text: Some(ext.into()), md5: Some(format!("{:x}", md5::compute(ext))) },
        dtbs: vec!["kernel_tegra234-p3768-0000+p3767-0005-nv-super.dtb".into()],
        ..Default::default()
    };
    let plan = camera_driver::plan(&Default::default(), "seeed_a603", &facts).unwrap();
    let opts = RunOptions { root: Some(root.display().to_string()), dry_sudo: true, ..Default::default() };
    let out = actions::run(&s, &plan, None, 1_700_000_000.0, "test", &opts).await;
    assert!(out.ok, "{:?}", out.error);
    let ko = std::fs::read(root.join(format!("lib/modules/{KERNEL}/extra/nv_imx296.ko"))).unwrap();
    assert_eq!(format!("{:x}", md5::compute(&ko)), camera_driver::MODULE_MD5);
    assert_eq!(std::fs::read_to_string(root.join("etc/modules-load.d/imx296.conf")).unwrap(), "nv_imx296\n");
    assert!(root.join("boot/tegra234-camera-imx296-a603-portA-pol0.dtbo").is_file());
    let new = std::fs::read_to_string(root.join("boot/extlinux/extlinux.conf")).unwrap();
    assert!(new.contains("DEFAULT basir-camera") && new.contains("OVERLAYS /boot/tegra234-camera-imx296-a603-portA-pol0.dtbo"));
    let kept: Vec<String> = std::fs::read_dir(root.join("boot/extlinux")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
    assert!(kept.iter().any(|n| n.starts_with("extlinux.conf.basir-")), "{kept:?}");
    assert!(plan.steps.iter().any(|st| matches!(st, Step::Sudo { what: "reboot", .. })));
    // a file changed on the board since it was read is refused, and left alone
    std::fs::write(root.join("boot/extlinux/extlinux.conf"), "DEFAULT other\n").unwrap();
    let out = actions::run(&s, &plan, None, 1_700_000_100.0, "test", &opts).await;
    assert!(!out.ok);
    assert!(out.error.unwrap_or_default().contains("changed since it was read"));
    assert_eq!(std::fs::read_to_string(root.join("boot/extlinux/extlinux.conf")).unwrap(), "DEFAULT other\n");
    s.close().await;
    let _ = std::fs::remove_dir_all(&root);
}
