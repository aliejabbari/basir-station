//! The new-board wizard's set-up jobs end to end, over SSH to a tiny russh server on this machine that
//! runs every command in a fake board: its own HOME, stand-ins for systemctl, dpkg, gst-inspect and
//! gst-launch first in PATH. A BASIR commit is built "on the board" (a stand-in cmake, the real make)
//! next to the running build and switched to, the camera's plugins installed and checked, a frame
//! captured, what a restore left behind cleaned up. Unix only.
#![cfg(unix)]

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use russh::server::{self, Auth, Msg, Server as _, Session};
use russh::{Channel, ChannelId};
use station_core::board_tools::Store;
use station_core::gitsrc;
use station_core::provisioner::{self as pv, BuildInputs, OldBuild, Sudo, SwitchPlan};
use station_core::rootjob::JobProgress;
use station_core::ssh::{self, Credential, Options, Target};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;

#[derive(Clone)]
struct Board {
    stdins: Arc<Mutex<HashMap<ChannelId, tokio::process::ChildStdin>>>,
    home: PathBuf,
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
        Ok(if user == "vns" && password == "test-pass" { Auth::Accept } else { Auth::reject() })
    }

    async fn channel_open_session(&mut self, _c: Channel<Msg>, reply: server::ChannelOpenHandle, _s: &mut Session) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn exec_request(&mut self, channel: ChannelId, data: &[u8], session: &mut Session) -> Result<(), Self::Error> {
        let cmd = String::from_utf8_lossy(data).to_string();
        let path = format!("{}:{}", self.home.join("bin").display(), std::env::var("PATH").unwrap_or_default());
        let mut child = tokio::process::Command::new("sh")
            .arg("-c")
            .arg(&cmd)
            .env("HOME", &self.home)
            .env("PATH", path)
            .env("BASIR_PROVISION_ROOT", self.home.join("rootfs"))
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
}

async fn board(home: &Path) -> Arc<ssh::Session> {
    let key = russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519).unwrap();
    let config = Arc::new(server::Config { auth_rejection_time: Duration::from_millis(10), auth_rejection_time_initial: Some(Duration::from_millis(0)), keys: vec![key], ..Default::default() });
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = socket.local_addr().unwrap().port();
    let mut srv = Board { stdins: Default::default(), home: home.to_path_buf() };
    tokio::spawn(async move {
        let _ = srv.run_on_socket(config, &socket).await;
    });
    let t = Target { host: "127.0.0.1".into(), port, user: "vns".into() };
    Arc::new(ssh::Session::connect(&t, &Credential::Password("test-pass".into()), &Options::default()).await.unwrap())
}

fn put(p: &Path, text: &str, exec: bool) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
    if exec {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("prov-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// systemctl on the fake board: units are state files; basir-hil "runs" `Basir_HIL/build/basir 300`.
const SYSTEMCTL: &str = r#"#!/bin/sh
S="$HOME/state"; mkdir -p "$S"; echo "systemctl $*" >> "$S/calls"
case "$1" in
  show) shift
    while [ $# -gt 0 ]; do
      case "$1" in
        -p) shift 2 ;;
        *) u="$1"; shift
           pid=$(cat "$S/$u.pid" 2>/dev/null || echo 0)
           if [ "$pid" != 0 ] && kill -0 "$pid" 2>/dev/null; then a=active; sub=running; else a=inactive; sub=dead; pid=0; fi
           printf 'Id=%s\nLoadState=loaded\nActiveState=%s\nSubState=%s\nMainPID=%s\nNRestarts=0\n\n' "$u" "$a" "$sub" "$pid" ;;
      esac
    done ;;
  restart|start) shift; [ "$1" = --no-block ] && shift
    for u in "$@"; do
      old=$(cat "$S/$u.pid" 2>/dev/null); [ -n "$old" ] && kill "$old" 2>/dev/null
      if [ "$u" = basir-hil.service ]; then nohup "$HOME/Desktop/moj/Basir_HIL/build/basir" 300 >/dev/null 2>&1 & echo $! > "$S/$u.pid"; fi
      if [ "$u" = basir-bridge.service ]; then nohup sleep 300 >/dev/null 2>&1 & echo $! > "$S/$u.pid"; fi
    done ;;
  stop) shift
    for u in "$@"; do
      # an older bridge deadlocks on SIGTERM: its stop never returns by itself
      if [ "$u" = basir-bridge.service ] && [ -f "$S/bridge_hangs" ]; then sleep 30; fi
      old=$(cat "$S/$u.pid" 2>/dev/null); [ -n "$old" ] && kill "$old" 2>/dev/null; rm -f "$S/$u.pid"
    done ;;
  kill) u="$3"; old=$(cat "$S/$u.pid" 2>/dev/null); [ -n "$old" ] && kill -9 "$old" 2>/dev/null; rm -f "$S/$u.pid" ;;
  is-active) shift
    if [ $# -eq 0 ] || [ "$1" = nvargus-daemon.service ]; then echo active; else
      pid=$(cat "$S/$1.pid" 2>/dev/null || echo 0); if [ "$pid" != 0 ] && kill -0 "$pid" 2>/dev/null; then echo active; else echo inactive; fi
    fi ;;
  is-enabled) echo enabled ;;
esac
exit 0
"#;

/// The stand-in cmake: writes the cache it was given, GDAL in the flags, a Makefile that "links" basir
/// (a copy of /bin/sleep, so the running process has a real program to check).
const CMAKE: &str = r#"#!/usr/bin/env python3
import os, sys
a = sys.argv[1:]
if a == ["--version"]:
    print("cmake version 3.99.0"); sys.exit(0)
src = a[a.index("-S") + 1]; bdir = a[a.index("-B") + 1]
os.makedirs(os.path.join(bdir, "CMakeFiles", "basir_lib.dir"), exist_ok=True)
with open(os.path.join(bdir, "CMakeCache.txt"), "w") as f:
    for d in [x[2:] for x in a if x.startswith("-D")]:
        k, v = d.split("=", 1)
        f.write(("%s=%s\n" % (k, v)) if ":" in k else ("%s:STRING=%s\n" % (k, v)))
with open(os.path.join(bdir, "CMakeFiles", "basir_lib.dir", "flags.make"), "w") as f:
    f.write("CXX_DEFINES = -DBASIR_HAS_GDAL=1 -DBASIR_HAS_DEM=1\n")
with open(os.path.join(bdir, "Makefile"), "w") as f:
    f.write("all:\n\t@echo '[ 50%] Building CXX object src/main.cpp.o'\n\t@echo '[100%] Linking CXX executable basir'\n\t@cp /bin/sleep basir\n"
            "\t@printf '#!/bin/sh\\necho poori selftest passed\\n' > basir_poori_tool && chmod +x basir_poori_tool\n")
print("-- Configuring done (PATH starts with %s)" % os.environ["PATH"].split(":")[0])
"#;

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git").arg("-C").arg(dir).args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]).args(args).output().unwrap();
    assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

/// BASIR's repository: 06314e5-like first commit, then main with a new [poori] section in the flight config.
fn repo(dir: &Path) -> (String, String) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q", "-b", "main"]);
    let b = dir.join("moj/Basir_HIL");
    put(&b.join("CMakeLists.txt"), "project(basir)\n", false);
    put(&b.join("deploy/CMakeLists.jetson.txt"), "project(basir) # jetson\n", false);
    put(&b.join("run_basir_hil.sh"), "#!/bin/bash\nBASE_DIR=/home/vns/Desktop/moj/Basir_HIL\nCONFIG=\"$BASE_DIR/config/serial_hil_imx_flight.cfg\"\nexec \"$BASE_DIR/build/basir\" \"$CONFIG\"\n", true);
    put(&b.join("config/serial_hil_imx_flight.cfg"), "[map]\nlens_cx = 713.6\n\n[matcher.2]\ntype = lightglue\n", false);
    put(&b.join("config/serial_hil_python_like.cfg"), "[streamer]\nport = /dev/ttyTHS0\n", false);
    // one of BASIR's many experiment configs: a build on the board sets it aside
    put(&b.join("config/kashan_loma_nano.cfg"), "[map]\nlens_cx = 1\n", false);
    put(&b.join("src/main.cpp"), "int main() {}\n", false);
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "flight build"]);
    let a = git(dir, &["rev-parse", "HEAD"]);
    put(&b.join("config/serial_hil_imx_flight.cfg"), "[map]\nlens_cx = 713.6\n\n[matcher.2]\ntype = lightglue\n\n[poori]\nenabled = false\nbaud = 115200\n", false);
    put(&b.join("src/main.cpp"), "int main() { return 0; }\n", false);
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "poori protocol"]);
    (a, git(dir, &["rev-parse", "HEAD"]))
}

fn recorder() -> (pv::Report, Arc<StdMutex<Vec<JobProgress>>>) {
    let seen = Arc::new(StdMutex::new(Vec::new()));
    let s2 = seen.clone();
    (Arc::new(move |p: &JobProgress| s2.lock().unwrap().push(p.clone())), seen)
}

fn kill_basir(home: &Path) {
    if let Ok(pid) = std::fs::read_to_string(home.join("state/basir-hil.service.pid")) {
        let _ = Command::new("kill").arg(pid.trim()).status();
    }
}

/// The by-hand steps of the first A603, done by the Station: the running build copied without its outputs,
/// the commit's tree over it, the board's own files carried (the run script's CONFIG= moved to the new
/// build), the flight config merged with git's new [poori], CMake from ~/tools (sent by the Station) with
/// the old cache values and the private CUDA, GDAL checked, make, the self-test, the logs made first, the
/// link switched, basir running from the new build; then the rollback.
#[tokio::test]
async fn a_commit_built_on_the_board_and_switched_to() {
    if Command::new("git").arg("--version").output().is_err() || Command::new("make").arg("--version").output().is_err() {
        eprintln!("skipped: no git or make");
        return;
    }
    let base = tmp("build");
    let (old_sha, new_sha) = repo(&base.join("repo"));
    let home = base.join("home");
    let moj = home.join("Desktop/moj");
    let old_name = format!("Basir_HIL_{}", &old_sha[..7]);
    let old_dir = moj.join(&old_name);
    // the running build: the old commit's tree, the board's changes, a build with its cache
    let arc = Command::new("git").arg("-C").arg(base.join("repo")).args(["archive", "--format=tar", &format!("{old_sha}:moj/Basir_HIL")]).output().unwrap();
    std::fs::create_dir_all(&old_dir).unwrap();
    let mut tar = Command::new("tar").arg("-x").arg("-C").arg(&old_dir).stdin(Stdio::piped()).spawn().unwrap();
    tar.stdin.take().unwrap().write_all_sync(&arc.stdout);
    assert!(tar.wait().unwrap().success());
    std::fs::copy(old_dir.join("deploy/CMakeLists.jetson.txt"), old_dir.join("CMakeLists.txt")).unwrap();
    put(&old_dir.join("run_basir_hil.sh"), &format!("#!/bin/bash\nCONFIG=\"{}/config/serial_hil_python_like.cfg\"\nexec ./build/basir \"$CONFIG\" --no-viz\n", old_dir.display()), true);
    put(&old_dir.join("config/serial_hil_python_like.cfg"), "[streamer]\nport = /dev/ttyTHS1\n", false);
    put(&old_dir.join("config/serial_hil_imx_flight.cfg"), "# TAKI_2026-10-18_HADI1\n[map]\nlens_cx = 745.5\n\n[matcher.4]\ntype = loma_trt\n", false);
    // what earlier deletions and edits left in the config folder: not carried into the new build
    put(&old_dir.join("config/.deleted_20261101-101010/old.cfg"), "[old]\n", false);
    put(&old_dir.join("config/serial_hil_imx_flight.cfg.orig"), "old\n", false);
    put(&old_dir.join("models/loma.engine"), "engine", false);
    put(&old_dir.join("run_outputs/service_logs/basir_service.log"), "old run\n", false);
    std::fs::create_dir_all(old_dir.join("build")).unwrap();
    std::fs::copy("/bin/sleep", old_dir.join("build/basir")).unwrap();
    let opencv = moj.join("libs/opencv/lib/cmake/opencv4");
    std::fs::create_dir_all(&opencv).unwrap();
    let nvcc = home.join("hil_bench/trt/cuda-12.6/bin/nvcc");
    put(&nvcc, "#!/bin/sh\n", true);
    put(
        &old_dir.join("build/CMakeCache.txt"),
        &format!("OpenCV_DIR:PATH={}\nBASIR_ENABLE_REDI:BOOL=ON\nBASIR_ENABLE_EDM:BOOL=OFF\nCMAKE_CUDA_COMPILER:FILEPATH=/usr/local/cuda-12.6/bin/nvcc\nCUDAToolkit_ROOT:PATH=/usr/local/cuda-12.6\nCMAKE_CUDA_ARCHITECTURES:STRING=87\nCMAKE_BUILD_TYPE:STRING=Release\n", opencv.display()),
        false,
    );
    std::os::unix::fs::symlink(&old_name, moj.join("Basir_HIL")).unwrap();
    put(&home.join("bin/systemctl"), SYSTEMCTL, true);
    // this computer's board tools: a CMake the board lacks (not the release's, so unverified)
    let tools = base.join("tools");
    let cm = tools.join("src/cmake-3.99.0-linux-aarch64/bin/cmake");
    put(&cm, CMAKE, true);
    std::fs::create_dir_all(tools.join("bundled")).unwrap();
    assert!(Command::new("tar").arg("-czf").arg(tools.join("bundled/cmake-3.99.0-linux-aarch64.tar.gz")).arg("-C").arg(tools.join("src")).arg("cmake-3.99.0-linux-aarch64").status().unwrap().success());
    let store = Store { cache: tools.join("cache"), bundled: vec![tools.join("bundled")] };

    let s = board(&home).await;
    let commit = gitsrc::resolve(&base.join("repo"), "main").unwrap();
    assert_eq!(commit.commit, new_sha);
    let inp = |existing| BuildInputs {
        key: "b".into(),
        repo: base.join("repo"),
        commit: commit.clone(),
        old: Some(OldBuild { name: old_name.clone(), dir: old_dir.display().to_string(), commit: Some(old_sha[..7].to_string()), ld_paths: vec![] }),
        moj: moj.display().to_string(),
        user: "vns".into(),
        existing,
        units: vec!["basir-hil.service".into()],
        logs: vec!["run_outputs/service_logs/basir_service.log".into(), "run_outputs/service_logs/masih_bridge.log".into()],
        switch_after: true,
        jobs: 2,
        cache_dir: base.join("pc-cache"),
        store: Some(store.clone()),
        configs: Some(station_core::configs::BuildIn {
            flight: Some("serial_hil_imx_flight.cfg".into()),
            hil: None,
            run: Some("serial_hil_python_like.cfg".into()),
            source: Some(station_core::configs::DataSource {
                data_file: "/home/vns/Desktop/moj/data/poori_hil/timestamps_rebased.txt".into(),
                images_dir: "/home/vns/Desktop/moj/data/Kashan_2".into(),
                tiles_root: "/home/vns/Desktop/moj/data/map/kashan".into(),
                dem_path: "/home/vns/Desktop/moj/data/map/DEM/esfahan.tif".into(),
                ..Default::default()
            }),
            listing: vec!["serial_hil_imx_flight.cfg".into(), "serial_hil_python_like.cfg".into(), "kashan_loma_nano.cfg".into(), "serial_hil_imx_flight.cfg.orig".into(), ".deleted_20261101-101010".into()],
        }),
    };
    let plan = pv::plan_build(&s, inp(None)).await.expect("plan");
    assert!(plan.problems.is_empty(), "{:?}", plan.problems);
    assert_eq!(plan.state, "build");
    assert_eq!(plan.newer, Some(true));
    assert!(plan.old_known);
    let carried: Vec<&str> = plan.carry.iter().map(|c| c.rel.as_str()).collect();
    assert_eq!(carried, vec!["config/serial_hil_python_like.cfg", "run_basir_hil.sh"]);
    assert!(plan.carry.iter().find(|c| c.rel == "run_basir_hil.sh").unwrap().rewrite);
    assert_eq!(plan.regenerated, vec!["CMakeLists.txt"]);
    assert_eq!(plan.merges.len(), 1);
    assert_eq!(plan.merges[0].rel, "config/serial_hil_imx_flight.cfg");
    // git's sections the board's file lacks are appended (the rule); a matcher among them is pointed out
    assert_eq!(plan.merges[0].appended, vec!["matcher.2", "poori"]);
    assert!(plan.notes.iter().any(|n| n.code == "build.merge_matcher" && n.params["sections"] == serde_json::json!(["matcher.2"])), "{:?}", plan.notes);
    assert!(plan.merges[0].differing.iter().any(|d| d.key == "map.lens_cx" && d.board.as_deref() == Some("745.5")));
    let c = plan.cache.iter().find(|c| c.key == "CMAKE_CUDA_COMPILER").unwrap();
    assert_eq!(c.value.as_deref(), Some(nvcc.to_str().unwrap()), "the private CUDA tree, the old one is not on this board");
    assert!(plan.cmake_upload.is_some(), "the board has no cmake: the Station sends its own");
    assert_eq!(plan.steps.first().map(String::as_str), Some("clock"));
    assert_eq!(plan.steps.last().map(String::as_str), Some("verify"));
    // the plan says what the new config folder keeps and sets aside
    let pc = plan.configs.as_ref().expect("the configs in the plan");
    assert_eq!(pc.keep, vec!["serial_hil_dataset.cfg", "serial_hil_imx_flight.cfg", "serial_hil_python_like.cfg"]);
    assert_eq!(pc.archived, vec!["kashan_loma_nano.cfg"]);
    assert_eq!(pc.hil.as_deref(), Some("serial_hil_dataset.cfg"));
    assert!(plan.commands.iter().any(|c| c.starts_with("config/: keep ")), "{:?}", plan.commands);

    let (report, seen) = recorder();
    let p = pv::run_build(pv::fixed_session(s.clone()), plan.clone(), Sudo::AsUser, report).await;
    let log = p.lines.join("\n");
    kill_basir(&home);
    assert_eq!(p.state, "done", "{:?}\n{log}", p.error);
    let new_dir = moj.join(format!("Basir_HIL_{}", &new_sha[..7]));
    assert!(home.join("tools/cmake-3.99.0-linux-aarch64/bin/cmake").is_file(), "cmake unpacked into ~/tools");
    assert_eq!(std::fs::read_to_string(new_dir.join("DEPLOYED_COMMIT")).unwrap().trim(), new_sha);
    assert_eq!(std::fs::read_to_string(new_dir.join("CMakeLists.txt")).unwrap(), "project(basir) # jetson\n");
    assert_eq!(std::fs::read_to_string(new_dir.join("config/serial_hil_python_like.cfg")).unwrap(), "[streamer]\nport = /dev/ttyTHS1\n");
    assert!(std::fs::read_to_string(new_dir.join("run_basir_hil.sh")).unwrap().contains(&format!("CONFIG=\"{}/config/serial_hil_python_like.cfg\"", new_dir.display())));
    let flight = std::fs::read_to_string(new_dir.join("config/serial_hil_imx_flight.cfg")).unwrap();
    assert!(flight.starts_with("# TAKI_2026-10-18_HADI1\n[map]\nlens_cx = 745.5\n") && flight.contains("[poori]\nenabled = false"), "{flight}");
    assert_eq!(std::fs::read_to_string(new_dir.join("models/loma.engine")).unwrap(), "engine");
    // the new config folder: the flight config, the serial-HIL config made from it, the config the run script
    // starts; git's experiment config set aside beside the builds, the old copies and folders never copied
    let mut left: Vec<String> = std::fs::read_dir(new_dir.join("config")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
    left.sort();
    assert_eq!(left, vec!["serial_hil_dataset.cfg", "serial_hil_imx_flight.cfg", "serial_hil_python_like.cfg"]);
    let hil = std::fs::read_to_string(new_dir.join("config/serial_hil_dataset.cfg")).unwrap();
    let (fk, hk) = (station_core::cfg::parse(&flight).kv, station_core::cfg::parse(&hil).kv);
    assert!(station_core::configs::sync_diff(&fk, &hk).is_empty(), "made from the new flight config: {hil}");
    assert_eq!((hk["hil_camera_serial.enabled"].as_str(), hk["data.file"].as_str()), ("false", "/home/vns/Desktop/moj/data/poori_hil/timestamps_rebased.txt"));
    assert!(hk.contains_key("poori.enabled"), "git's new [poori] in it too");
    let arch: Vec<PathBuf> = std::fs::read_dir(moj.join(".config_archive")).unwrap().map(|e| e.unwrap().path()).collect();
    assert_eq!(arch.len(), 1);
    assert!(arch[0].file_name().unwrap().to_string_lossy().starts_with(&format!("Basir_HIL_{}_", &new_sha[..7])));
    assert_eq!(std::fs::read_to_string(arch[0].join("kashan_loma_nano.cfg")).unwrap(), "[map]\nlens_cx = 1\n");
    assert!(log.contains("config/: serial_hil_dataset.cfg, serial_hil_imx_flight.cfg, serial_hil_python_like.cfg; 1 set aside"), "{log}");
    assert_eq!(std::fs::read_to_string(new_dir.join("src/main.cpp")).unwrap(), "int main() { return 0; }\n", "git's source, not the board's old one");
    let cache = std::fs::read_to_string(new_dir.join("build/CMakeCache.txt")).unwrap();
    assert!(cache.contains("CMAKE_CUDA_ARCHITECTURES:STRING=87") && cache.contains(&format!("OpenCV_DIR:PATH={}", opencv.display())));
    assert!(log.contains("[100%] Linking CXX executable basir"), "{log}");
    assert!(log.contains("poori selftest passed"), "{log}");
    assert!(log.contains(&format!("PATH starts with {}", nvcc.parent().unwrap().display())), "{log}");
    // the switch: logs first, the link, basir from the new build
    assert!(new_dir.join("run_outputs/service_logs/masih_bridge.log").is_file());
    assert!(!new_dir.join("run_outputs/service_logs/basir_service.log").metadata().unwrap().len() > 0, "a fresh, empty log");
    assert_eq!(std::fs::read_link(moj.join("Basir_HIL")).unwrap(), PathBuf::from(format!("Basir_HIL_{}", &new_sha[..7])));
    assert!(std::fs::read_to_string(moj.join("basir_symlink_history.txt")).unwrap().contains(&format!("{old_name} -> Basir_HIL_{}", &new_sha[..7])));
    let real_new = std::fs::canonicalize(&new_dir).unwrap();
    assert!(log.contains(&format!("basir runs {}/build/basir", real_new.display())), "{log}");
    assert!(std::fs::read_to_string(moj.join("basir_station_audit.log")).unwrap().contains("build_on_board"));
    // progress: every step in order, the compile step with make's own percentage
    let steps: Vec<u32> = seen.lock().unwrap().iter().map(|p| p.step).collect();
    assert!(steps.windows(2).all(|w| w[0] <= w[1]), "{steps:?}");
    assert!(seen.lock().unwrap().iter().any(|p| p.label == "compile" && p.sub == Some(1.0)));
    // the old build is untouched, for the rollback
    assert_eq!(std::fs::read_to_string(old_dir.join("config/serial_hil_imx_flight.cfg")).unwrap(), "# TAKI_2026-10-18_HADI1\n[map]\nlens_cx = 745.5\n\n[matcher.4]\ntype = loma_trt\n");

    // done again: nothing to do (CMake is on the board now, a separate install finds it there)
    let again = pv::plan_build(&s, inp(Some((true, Some(new_sha.clone()), true)))).await.unwrap();
    assert_eq!(again.state, "current");
    assert!(again.steps.is_empty());
    assert!(again.carry.is_empty() && again.merges.is_empty(), "nothing is analysed when nothing is built");
    assert!(again.cmake_upload.is_none());
    let (path, version) = pv::install_cmake(&s, &store).await.unwrap();
    assert!(path.ends_with("/tools/cmake-3.99.0-linux-aarch64/bin/cmake") && version == "cmake version 3.99.0", "{path} {version}");

    // the rollback: back to the restored build
    let sp = SwitchPlan {
        id: "rollback".into(),
        key: "b".into(),
        moj: moj.display().to_string(),
        from: Some(format!("Basir_HIL_{}", &new_sha[..7])),
        to: old_name.clone(),
        to_dir: old_dir.display().to_string(),
        units: vec!["basir-hil.service".into()],
        logs: vec!["run_outputs/service_logs/basir_service.log".into()],
        user: "vns".into(),
        home: home.display().to_string(),
        note: "rollback".into(),
        commands: vec![],
        notes: vec![],
        problems: vec![],
    };
    // an older bridge that deadlocks on SIGTERM: given 5 s, then killed, started again
    std::fs::write(home.join("state/bridge_hangs"), "").unwrap();
    let sp = SwitchPlan { units: vec!["basir-bridge.service".into(), "basir-hil.service".into()], ..sp };
    let (report, _) = recorder();
    let t0 = std::time::Instant::now();
    let p = pv::run_switch(pv::fixed_session(s.clone()), sp, Sudo::AsUser, report).await;
    let calls = std::fs::read_to_string(home.join("state/calls")).unwrap();
    assert!(calls.contains("systemctl kill --signal=SIGKILL basir-bridge.service") && calls.contains("systemctl start --no-block basir-bridge.service"), "{calls}");
    assert!(t0.elapsed() < Duration::from_secs(60), "the stuck bridge did not hold the switch for 90 s");
    if let Ok(pid) = std::fs::read_to_string(home.join("state/basir-bridge.service.pid")) {
        let _ = Command::new("kill").arg(pid.trim()).status();
    }
    kill_basir(&home);
    assert_eq!(p.state, "done", "{:?}\n{}", p.error, p.lines.join("\n"));
    assert_eq!(std::fs::read_link(moj.join("Basir_HIL")).unwrap(), PathBuf::from(&old_name));
    assert_eq!(std::fs::read_to_string(old_dir.join("run_outputs/service_logs/basir_service.log")).unwrap(), "old run\n", "an existing log is kept");
    s.close().await;
    let _ = std::fs::remove_dir_all(&base);
}

trait WriteAll {
    fn write_all_sync(self, b: &[u8]);
}

impl WriteAll for std::process::ChildStdin {
    fn write_all_sync(mut self, b: &[u8]) {
        use std::io::Write;
        self.write_all(b).unwrap();
    }
}

/// The sample rootfs lacks nvidia-l4t-gstreamer: the package for the board's L4T is sent, its Depends
/// checked on the board, installed, the elements found, Argus restarted. A package whose Depends the
/// board cannot meet is refused before anything is installed; a board with no package for its L4T is told so.
#[tokio::test]
async fn the_camera_plugins_from_the_board_tools() {
    let base = tmp("camsw");
    let home = base.join("home");
    put(&home.join("rootfs/etc/nv_tegra_release"), "# R36 (release), REVISION: 4.3, GCID: 38968081, BOARD: generic, EABI: aarch64\n", false);
    put(&home.join("bin/systemctl"), SYSTEMCTL, true);
    let state = home.join("state");
    std::fs::create_dir_all(&state).unwrap();
    put(&home.join("bin/gst-inspect-1.0"), "#!/bin/sh\n[ -f \"$HOME/state/plugins\" ] || { echo \"No such element or plugin '$1'\" >&2; exit 1; }\necho \"Factory Details: $1\"\n", true);
    put(&home.join("bin/dpkg"), "#!/bin/sh\ncase \"$1\" in\n  -i) echo \"Unpacking $2\"; touch \"$HOME/state/plugins\" ;;\n  --print-architecture) echo arm64 ;;\n  *) exec /usr/bin/dpkg \"$@\" ;;\nesac\n", true);
    // dpkg-deb -f: the package's fields, from a file beside it
    put(&home.join("bin/dpkg-deb"), "#!/bin/sh\ncat \"$2.fields\"\n", true);
    let tools = base.join("tools");
    let deb = tools.join("bundled/nvidia-l4t-gstreamer_36.4.3-20990101000000_arm64.deb");
    put(&deb, "a package", false);
    let store = Store { cache: tools.join("cache"), bundled: vec![tools.join("bundled")] };
    let s = board(&home).await;
    let cs = pv::camera_software(&s, &store).await.unwrap();
    assert_eq!(cs.facts.l4t.as_deref(), Some("36.4.3"));
    assert!(!cs.ok && cs.deb.is_some());
    // the fields dpkg-deb reads: Depends that this computer (the "board") has
    let remote = home.join(".basir_station/tools/nvidia-l4t-gstreamer_36.4.3-20990101000000_arm64.deb");
    put(&PathBuf::from(format!("{}.fields", remote.display())), "Package: nvidia-l4t-gstreamer\nVersion: 36.4.3-20990101000000\nArchitecture: arm64\nDepends: coreutils (>= 1.0), sh-nothing | coreutils\n", false);
    let plan = pv::plan_camera(&s, &store, "b", false).await.unwrap();
    assert!(plan.problems.is_empty(), "{:?} {:?}", plan.problems, plan.check);
    assert_eq!(plan.check.depends.len(), 2);
    assert!(plan.notes.iter().any(|n| n.code == "camsw.unverified"));
    assert!(std::fs::read(&remote).unwrap() == b"a package", "sent and checked");
    let (report, _) = recorder();
    let p = pv::run_camera(pv::fixed_session(s.clone()), plan, Sudo::AsUser, report).await;
    assert_eq!(p.state, "done", "{:?}\n{}", p.error, p.lines.join("\n"));
    assert!(p.lines.iter().any(|l| l.contains("gst-inspect-1.0 nvarguscamerasrc: found")));
    let calls = std::fs::read_to_string(state.join("calls")).unwrap();
    assert!(calls.contains("restart nvargus-daemon.service"), "{calls}");
    assert!(pv::camera_software(&s, &store).await.unwrap().ok);
    // a package that wants what the board lacks
    std::fs::remove_file(state.join("plugins")).unwrap();
    put(&PathBuf::from(format!("{}.fields", remote.display())), "Package: nvidia-l4t-gstreamer\nVersion: 36.4.3-20990101000000\nArchitecture: arm64\nDepends: nvidia-l4t-core (>= 36.4)\n", false);
    let plan = pv::plan_camera(&s, &store, "b", false).await.unwrap();
    assert_eq!(plan.problems.iter().map(|p| p.code.as_str()).collect::<Vec<_>>(), vec!["camsw.depends_missing"]);
    let (report, _) = recorder();
    let p = pv::run_camera(pv::fixed_session(s.clone()), plan, Sudo::AsUser, report).await;
    assert_eq!(p.state, "failed");
    assert!(!state.join("plugins").exists(), "nothing installed");
    // another L4T: no package
    put(&home.join("rootfs/etc/nv_tegra_release"), "# R36 (release), REVISION: 4.4, GCID: 1\n", false);
    let e = pv::plan_camera(&s, &store, "b", false).await.unwrap_err();
    assert_eq!(e.code(), "tools.no_deb_for_l4t");
    assert!(e.to_string().contains("36.4.4") && e.to_string().contains("36.4.3"), "{e}");
    s.close().await;
    let _ = std::fs::remove_dir_all(&base);
}

/// A real capture through BASIR's pipeline (gst-launch-1.0 stands in): basir-hil is stopped for it and
/// started again.
#[tokio::test]
async fn a_frame_from_the_camera() {
    let base = tmp("capture");
    let home = base.join("home");
    put(&home.join("bin/systemctl"), SYSTEMCTL, true);
    // a 1456x1088 JPEG header is all the check reads
    let gst = r#"#!/usr/bin/env python3
import sys
loc = [a for a in sys.argv if a.startswith("location=")][0][9:]
jpg = bytes([0xff,0xd8,0xff,0xc0,0,17,8,0x04,0x40,0x05,0xb0,3,1,0x22,0,2,0x11,1,3,0x11,1]) + bytes(2000) + bytes([0xff,0xd9])
for i in range(3):
    open(loc % i, "wb").write(jpg)
"#;
    put(&home.join("bin/gst-launch-1.0"), gst, true);
    let s = board(&home).await;
    let c = pv::capture(&s, "vns", &["basir-hil.service".into()], &Sudo::AsUser).await.unwrap();
    assert!(c.ok, "{c:?}");
    assert_eq!((c.width, c.height), (Some(1456), Some(1088)));
    assert!(c.jpeg_b64.as_deref().unwrap().starts_with("/9j/"));
    let calls = std::fs::read_to_string(home.join("state/calls")).unwrap();
    assert!(calls.contains("stop basir-hil.service") && calls.contains("start --no-block basir-hil.service"), "{calls}");
    kill_basir(&home);
    // no camera: the reason comes back
    put(&home.join("bin/gst-launch-1.0"), "#!/bin/sh\necho 'No cameras available' >&2\nexit 1\n", true);
    let c = pv::capture(&s, "vns", &[], &Sudo::AsUser).await.unwrap();
    assert!(!c.ok);
    assert!(c.error.unwrap().contains("No cameras available"));
    s.close().await;
    let _ = std::fs::remove_dir_all(&base);
}

/// What a restore set aside, listed with sizes and removed in one go; nothing else is touched.
#[tokio::test]
async fn what_a_restore_left_behind() {
    let base = tmp("cleanup");
    let home = base.join("home");
    put(&home.join("Desktop/moj/Basir_HIL_06314e5.prev_1762500000/build/basir"), &"x".repeat(20000), false);
    put(&home.join("hil_bench.prev_1762500000/trt/lib.so"), "y", false);
    put(&home.join("Desktop/moj/Basir_HIL_06314e5/build/basir"), "keep", false);
    put(&home.join("hil_bench/trt/lib.so"), "keep", false);
    let s = board(&home).await;
    let plan = pv::plan_cleanup(&s, "b").await.unwrap();
    let paths: Vec<&str> = plan.items.iter().map(|i| i.path.as_str()).collect();
    assert_eq!(paths.len(), 2, "{paths:?}");
    assert!(plan.total >= 20000);
    let out = pv::run_cleanup(&s, &plan, None, &Sudo::AsUser).await.unwrap();
    assert_eq!(out.removed.len(), 2, "{out:?}");
    assert!(!home.join("hil_bench.prev_1762500000").exists());
    assert!(home.join("hil_bench/trt/lib.so").is_file() && home.join("Desktop/moj/Basir_HIL_06314e5/build/basir").is_file());
    let me = String::from_utf8(Command::new("id").arg("-un").output().unwrap().stdout).unwrap();
    assert!(pv::not_owned(&s, me.trim()).await.unwrap().is_empty());
    s.close().await;
    let _ = std::fs::remove_dir_all(&base);
}
