//! BASIR Station HIL end to end, on a loopback SSH server and a fake board (`fixtures/make_field_board.py`): the
//! login tries this computer's keys, then each candidate password (dummy ones here); the board's datasets are listed
//! and judged (a missing map or DEM refused); the switch writes only the serial-HIL config's data-source keys, keeps
//! the old text in the config archive, writes the audit line and restarts BASIR; a board on its flight config is
//! shown read-only and never written. The server runs `sh`, so these tests run on Unix only.
#![cfg(unix)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use russh::server::{self, Auth, Msg, Server as _, Session};
use russh::{Channel, ChannelId};
use station_core::field::{self, FieldConfig, Mode, SwitchRequest, SWITCH_KEYS};
use station_core::snapshot::Snapshot;
use station_core::ssh::Credential;
use station_core::station::{BoardEvent, Events, Secrets, Station};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;

const M: &str = "/home/vns/Desktop/moj";
const B: &str = "/home/vns/Desktop/moj/Basir_HIL_7948b22";
const HIL: &str = "/home/vns/Desktop/moj/Basir_HIL_7948b22/config/serial_hil_dataset.cfg";
const FLIGHT: &str = "/home/vns/Desktop/moj/Basir_HIL_7948b22/config/serial_hil_imx_flight.cfg";
/// The field build's own dummies (src-tauri/build.rs), never a board's real password.
const DUMMY: [&str; 2] = ["basir-field-dummy-1", "basir-field-dummy-2"];

#[derive(Clone, Default)]
struct Board {
    stdins: Arc<Mutex<HashMap<ChannelId, tokio::process::ChildStdin>>>,
    /// The passwords this "board" takes.
    passwords: Vec<String>,
    /// The public key it takes, if any.
    key: Option<russh::keys::PublicKey>,
    /// Every way a client tried to log in, in order: `key`, `password:<pw>`.
    tried: Arc<StdMutex<Vec<String>>>,
}

impl server::Server for Board {
    type Handler = Self;
    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self {
        self.clone()
    }
}

impl server::Handler for Board {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        self.tried.lock().unwrap().push(format!("password:{password}"));
        Ok(if user == "vns" && self.passwords.iter().any(|p| p == password) { Auth::Accept } else { Auth::reject() })
    }

    async fn auth_publickey(&mut self, user: &str, key: &russh::keys::PublicKey) -> Result<Auth, Self::Error> {
        self.tried.lock().unwrap().push("key".into());
        Ok(if user == "vns" && self.key.as_ref() == Some(key) { Auth::Accept } else { Auth::reject() })
    }

    async fn channel_open_session(&mut self, _c: Channel<Msg>, reply: server::ChannelOpenHandle, _s: &mut Session) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn exec_request(&mut self, channel: ChannelId, data: &[u8], session: &mut Session) -> Result<(), Self::Error> {
        let cmd = String::from_utf8_lossy(data).to_string();
        let mut child = tokio::process::Command::new("sh").arg("-c").arg(&cmd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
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
}

async fn serve(board: Board) -> u16 {
    let key = russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519).unwrap();
    let config = Arc::new(server::Config {
        auth_rejection_time: Duration::from_millis(10),
        auth_rejection_time_initial: Some(Duration::from_millis(0)),
        keys: vec![key],
        ..Default::default()
    });
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = socket.local_addr().unwrap().port();
    let mut srv = board;
    tokio::spawn(async move {
        let _ = srv.run_on_socket(config, &socket).await;
    });
    port
}

struct Quiet;
impl Events for Quiet {
    fn snapshot(&self, _k: &str, _s: &Snapshot) {}
    fn board_event(&self, _e: &BoardEvent) {}
    fn scan_progress(&self, _d: usize, _t: usize) {}
    fn live(&self, _k: &str, _v: &station_core::live::LiveView) {}
    fn download(&self, _p: &station_core::download::Progress) {}
}

/// The field edition keeps nothing in a keyring.
struct NoVault;
impl Secrets for NoVault {
    fn get(&self, _id: &str) -> Option<String> {
        None
    }
    fn set(&self, _id: &str, _s: &str) -> Result<(), String> {
        Err("the field edition keeps no password".into())
    }
    fn delete(&self, _id: &str) {}
}

fn tmp(what: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("station-field-{what}-{}-{}", std::process::id(), station_core::fleet::new_id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The fake board's files.
fn fake_board() -> PathBuf {
    let root = tmp("board");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/make_field_board.py");
    let st = std::process::Command::new("python3").arg(script).arg(&root).status().unwrap();
    assert!(st.success(), "make_field_board.py");
    root
}

fn read(root: &Path, p: &str) -> String {
    std::fs::read_to_string(root.join(p.trim_start_matches('/'))).unwrap_or_default()
}

/// A key file of this "computer" that the board does not know.
fn stranger_key(dir: &Path) -> Credential {
    let k = russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519).unwrap();
    let path = dir.join("id_ed25519");
    std::fs::write(&path, k.to_openssh(russh::keys::ssh_key::LineEnding::LF).unwrap().as_bytes()).unwrap();
    Credential::KeyFile { path, passphrase: None }
}

fn config(port: u16, passwords: &[&str], keys: Vec<Credential>, root: &Path) -> FieldConfig {
    FieldConfig {
        hosts: vec![std::net::Ipv4Addr::LOCALHOST],
        port,
        passwords: passwords.iter().map(|s| s.to_string()).collect(),
        // a loopback board: no wired 10.0.0.x port to go out through
        wired_only: false,
        keys: Some(keys),
        root: Some(root.display().to_string()),
        dry_sudo: true,
    }
}

async fn station(cfg: FieldConfig) -> Arc<Station> {
    let st = Station::new(tmp("data"), Arc::new(Quiet), Arc::new(NoVault));
    st.field_configure(cfg).await;
    st
}

/// Wait until the board's datasets are read.
async fn listed(st: &Arc<Station>) -> field::FieldView {
    for _ in 0..200 {
        let v = st.field_state().await.expect("connected");
        if !v.datasets_loading && !v.datasets.is_empty() {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the datasets were never read: {:?}", st.field_state().await.map(|v| v.datasets_error));
}

#[tokio::test]
async fn the_keys_first_then_each_candidate_password() {
    let root = fake_board();
    let keys = tmp("keys");
    let tried = Arc::new(StdMutex::new(Vec::new()));
    let port = serve(Board { passwords: vec![DUMMY[1].into()], tried: tried.clone(), ..Default::default() }).await;
    let st = station(config(port, &DUMMY, vec![stranger_key(&keys)], &root)).await;
    let found = st.field_search(true).await.unwrap();
    assert!(found.searched);
    assert_eq!(found.boards.len(), 1, "{:?}", found.boards);
    let b = &found.boards[0];
    assert_eq!((b.ip.as_str(), b.auth, b.error.is_none()), ("127.0.0.1", Some("password"), true), "{b:?}");
    assert!(b.hostname.is_some(), "named by the board itself");
    let v = found.connected.expect("the only board that let it in is connected");
    assert_eq!(v.board.ip, "127.0.0.1");
    assert_eq!(*tried.lock().unwrap(), vec!["key".to_string(), format!("password:{}", DUMMY[0]), format!("password:{}", DUMMY[1])], "this computer's key, then the passwords in order");
    // searching again while connected: that board, nothing tried again
    let n = tried.lock().unwrap().len();
    let again = st.field_search(true).await.unwrap();
    assert!(again.connected.is_some() && !again.searched);
    assert_eq!(tried.lock().unwrap().len(), n);
    st.field_disconnect().await;
    assert!(st.field_state().await.is_none());

    // a key the board knows: no password is tried at all
    let k = russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519).unwrap();
    let kp = keys.join("id_known");
    std::fs::write(&kp, k.to_openssh(russh::keys::ssh_key::LineEnding::LF).unwrap().as_bytes()).unwrap();
    let tried2 = Arc::new(StdMutex::new(Vec::new()));
    let port2 = serve(Board { key: Some(k.public_key().clone()), tried: tried2.clone(), ..Default::default() }).await;
    let st2 = station(config(port2, &DUMMY, vec![Credential::KeyFile { path: kp, passphrase: None }], &root)).await;
    let v = st2.field_connect(std::net::Ipv4Addr::LOCALHOST).await.unwrap();
    assert_eq!(v.board.auth, Some("key"));
    assert_eq!(*tried2.lock().unwrap(), vec!["key".to_string()]);
    st2.field_disconnect().await;

    // neither key nor password: found, said why, not connected
    let port3 = serve(Board { passwords: vec!["the-real-one".into()], ..Default::default() }).await;
    let st3 = station(config(port3, &DUMMY, vec![stranger_key(&keys)], &root)).await;
    let found = st3.field_search(true).await.unwrap();
    assert!(found.connected.is_none());
    assert_eq!(found.boards[0].error.as_ref().map(|e| e.code), Some("field.login_refused"));
    // only the field addresses: any other is refused before anything is sent
    let e = st3.field_connect(std::net::Ipv4Addr::new(10, 0, 0, 9)).await.unwrap_err();
    assert_eq!(e.code(), "field.not_a_board_address");
    let v = st3.field_connect_with_password(std::net::Ipv4Addr::LOCALHOST, Some("the-real-one".into())).await.unwrap();
    assert_eq!(v.board.auth, Some("password"));
    assert_eq!(v.board.ip, "127.0.0.1");
    st3.field_disconnect().await;
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&keys);
}

#[tokio::test]
async fn the_datasets_on_the_board_each_with_its_map_and_dem() {
    let root = fake_board();
    let port = serve(Board { passwords: vec![DUMMY[0].into()], ..Default::default() }).await;
    let st = station(config(port, &DUMMY, vec![], &root)).await;
    st.field_connect(std::net::Ipv4Addr::LOCALHOST).await.unwrap();
    let v = listed(&st).await;
    assert_eq!((v.mode, v.read_only), (Mode::SerialHil, None), "BASIR's run script starts the serial-HIL config");
    assert_eq!(v.hil_config.as_deref(), Some(HIL));
    assert_eq!(v.build.as_deref(), Some("Basir_HIL_7948b22"));
    let cur = v.current.as_ref().unwrap();
    assert_eq!((cur.name.as_deref(), cur.area.as_ref().map(|a| a.en.as_str()), cur.frames), (Some("Kashan_2"), Some("Kashan"), Some(60)));
    assert_eq!(cur.area.as_ref().and_then(|a| a.fa.as_deref()), Some("کاشان"));
    let by = |n: &str| v.datasets.iter().find(|d| d.name == n).unwrap_or_else(|| panic!("{n}: {:?}", v.datasets.iter().map(|d| &d.name).collect::<Vec<_>>()));
    let kashan = by("Kashan_2");
    assert!(kashan.usable && kashan.current, "{kashan:?}");
    assert_eq!(kashan.tiles_root.as_deref(), Some(format!("{M}/data/map/kashan").as_str()));
    let abyek = by("Abyek_1");
    assert!(abyek.usable && !abyek.current, "{abyek:?}");
    assert_eq!((abyek.tiles_root.as_deref(), abyek.dem_path.as_deref()), (Some(format!("{M}/data/map/Sattlite/merged_all").as_str()), Some(format!("{M}/data/map/DEM/tehran_abyek_dem.tif").as_str())));
    assert_eq!((abyek.map_pct, abyek.dem_pct, abyek.frames, abyek.images), (Some(100.0), Some(100.0), 60, 30));
    assert_eq!(abyek.area.as_ref().and_then(|a| a.fa.as_deref()), Some("آبیک"));
    // short coverage is a warning, not a refusal: MOHAJER replays its own navigation in a serial HIL
    let (varamin, hadi) = (by("Varamin_3"), by("Hadi_1"));
    assert!(varamin.usable && varamin.warnings == vec!["no_dem"], "no DEM under Varamin: warned, {varamin:?}");
    assert!(hadi.usable && hadi.warnings == vec!["no_map"], "no map under Hadi: warned, {hadi:?}");
    let empty = by("Empty_1");
    assert!(!empty.usable && empty.problems[0] == "no_images", "{:?}", empty.problems);
    let session = by("15_2023-11-21_20-57-20");
    assert!(session.usable && session.area.is_none() && session.kind == "logger", "{session:?}");
    assert_eq!(session.serial_full_file.as_deref(), Some("/home/vns/Camera_logger/15_2023-11-21_20-57-20/serial_full.txt"));
    st.field_disconnect().await;
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn a_switch_writes_the_data_source_keys_only_keeps_the_old_text_and_restarts() {
    let root = fake_board();
    let port = serve(Board { passwords: vec![DUMMY[1].into()], ..Default::default() }).await;
    let st = station(config(port, &DUMMY, vec![], &root)).await;
    st.field_connect(std::net::Ipv4Addr::LOCALHOST).await.unwrap();
    let v = listed(&st).await;
    let abyek = v.datasets.iter().find(|d| d.name == "Abyek_1").unwrap().clone();
    let (hil0, flight0) = (read(&root, HIL), read(&root, FLIGHT));
    let req = |d: &field::Dataset| SwitchRequest { data_file: d.id.clone(), tiles_root: d.tiles_root.clone(), dem_path: d.dem_path.clone() };

    // refused, nothing written: a dataset BASIR cannot replay, one not on the list, a map the list did not show
    let empty = v.datasets.iter().find(|d| d.name == "Empty_1").unwrap();
    assert_eq!(st.field_switch(req(empty)).await.unwrap_err().code(), "field.dataset_unusable");
    assert_eq!(st.field_switch(SwitchRequest { data_file: format!("{M}/data/nowhere/timestamps.txt"), ..Default::default() }).await.unwrap_err().code(), "field.dataset_unknown");
    let wrong = SwitchRequest { tiles_root: Some(format!("{M}/data/map/kashan")), ..req(&abyek) };
    assert_eq!(st.field_switch(wrong).await.unwrap_err().code(), "field.board_changed");
    assert_eq!(read(&root, HIL), hil0);

    // Kashan to Abyek
    let out = st.field_switch(req(&abyek)).await.unwrap();
    assert!(out.ok && out.restarted, "{out:?}");
    assert_eq!((out.from.as_deref(), out.to.as_str(), out.name.as_str()), (Some(format!("{M}/data/Kashan_2/timestamps.txt").as_str()), abyek.id.as_str(), "Abyek_1"));
    let hil1 = read(&root, HIL);
    let changed = field::changed_keys(&hil0, &hil1);
    assert_eq!(changed, vec!["data.file", "data.images_dir", "map.dem_path", "map.tiles_root"], "the four that differ between the two datasets");
    assert!(changed.iter().all(|k| SWITCH_KEYS.contains(&k.as_str())));
    let kv = station_core::cfg::parse(&hil1).kv;
    assert_eq!(kv["data.file"], abyek.data_file);
    assert_eq!(kv["data.images_dir"], abyek.images_dir);
    assert_eq!(kv["map.tiles_root"], format!("{M}/data/map/Sattlite/merged_all"));
    assert_eq!(kv["map.dem_path"], format!("{M}/data/map/DEM/tehran_abyek_dem.tif"));
    assert_eq!((kv["data.format"].as_str(), kv["data.min_frame_index"].as_str(), kv["hil_camera_serial.enabled"].as_str()), ("new", "0", "false"));
    // every other line as it was: comments, the header, the layout
    let lines = |t: &str| t.lines().filter(|l| !["file", "images_dir", "tiles_root", "dem_path"].iter().any(|k| l.trim_start().starts_with(k))).map(String::from).collect::<Vec<_>>();
    assert_eq!(lines(&hil0), lines(&hil1));
    assert_eq!(read(&root, FLIGHT), flight0, "the flight config is never written");
    // the old text in the config archive, the config folder still its two configs, the audit line
    let backup = out.backup.clone().expect("a backup");
    assert!(backup.starts_with(&format!("{M}/.config_archive/Basir_HIL_7948b22_backups/serial_hil_dataset.cfg.")), "{backup}");
    assert_eq!(read(&root, &backup), hil0);
    let mut names: Vec<String> = std::fs::read_dir(root.join(format!("{B}/config").trim_start_matches('/'))).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
    names.sort();
    assert_eq!(names, vec!["serial_hil_dataset.cfg", "serial_hil_imx_flight.cfg"]);
    let audit = read(&root, &format!("{M}/basir_station_audit.log"));
    assert!(audit.contains("station-hil@") && audit.contains("\"switch_hil_dataset\"") && audit.contains("Abyek_1") && audit.trim_end().ends_with(" ok"), "{audit}");
    // the list says so once read again
    let v = loop {
        let v = listed(&st).await;
        if v.datasets.iter().any(|d| d.name == "Abyek_1" && d.current) {
            break v;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(v.current.as_ref().and_then(|c| c.area.as_ref()).map(|a| a.en.as_str()), Some("Abyek"));
    // the same dataset again: nothing to write
    let abyek = v.datasets.iter().find(|d| d.name == "Abyek_1").unwrap();
    assert_eq!(st.field_switch(req(abyek)).await.unwrap_err().code(), "field.already");
    // and on to the logger session; its MOHAJER log is not a key of this config, so none is added
    let session = v.datasets.iter().find(|d| d.kind == "logger").unwrap();
    let out = st.field_switch(req(session)).await.unwrap();
    assert!(out.ok);
    let kv = station_core::cfg::parse(&read(&root, HIL)).kv;
    assert_eq!(kv["data.file"], session.data_file);
    assert!(!kv.contains_key("data.serial_full_file"));
    st.field_disconnect().await;
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn a_board_on_its_flight_config_is_shown_read_only() {
    let root = fake_board();
    let script = root.join(format!("{B}/run_basir_hil.sh").trim_start_matches('/'));
    let text = std::fs::read_to_string(&script).unwrap().replace("serial_hil_dataset.cfg", "serial_hil_imx_flight.cfg");
    std::fs::write(&script, text).unwrap();
    let port = serve(Board { passwords: vec![DUMMY[0].into()], ..Default::default() }).await;
    let st = station(config(port, &DUMMY, vec![], &root)).await;
    st.field_connect(std::net::Ipv4Addr::LOCALHOST).await.unwrap();
    let v = listed(&st).await;
    assert_eq!((v.mode, v.read_only), (Mode::Flight, Some("flight_active")));
    assert_eq!(v.running_config.as_deref(), Some("serial_hil_imx_flight.cfg"));
    assert!(!v.basir_runs_it);
    // it still shows what the serial-HIL config would replay
    assert_eq!(v.current.as_ref().and_then(|c| c.name.as_deref()), Some("Kashan_2"));
    let (hil0, flight0, script0) = (read(&root, HIL), read(&root, FLIGHT), std::fs::read_to_string(&script).unwrap());
    let abyek = v.datasets.iter().find(|d| d.name == "Abyek_1").unwrap();
    let e = st.field_switch(SwitchRequest { data_file: abyek.id.clone(), tiles_root: abyek.tiles_root.clone(), dem_path: abyek.dem_path.clone() }).await.unwrap_err();
    assert_eq!(e.code(), "field.read_only");
    assert_eq!((read(&root, HIL), read(&root, FLIGHT), std::fs::read_to_string(&script).unwrap()), (hil0, flight0, script0), "nothing written: not the configs, not the run script");
    assert!(!root.join(format!("{M}/basir_station_audit.log").trim_start_matches('/')).exists(), "no audit line: nothing was done");
    st.field_disconnect().await;
    let _ = std::fs::remove_dir_all(&root);
}
