//! The camera page: focus and lens calibration on the board's own camera, through
//! `probe/basir_camera.py` running on the board.
//!
//! Argus gives the sensor to one process, and basir-hil holds it while it runs, so the server is
//! started inside a root shell that stops the BASIR units first and starts them again when the
//! server exits. The server exits when its stdin closes, which is when this computer closes the
//! channel, quits, or loses the link: a closed laptop can therefore never leave a board mute
//! (the old station learned this the hard way, FINDINGS #17).
//!
//! OpenCV's Python binding is not part of JetPack. The station carries an aarch64
//! `opencv-python-headless` wheel (and numpy) and unzips it into `~/.basir_station/py` on the
//! board the first time; nothing is installed system-wide.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::{Link, Station};
use crate::error::{Error, Result};
use crate::ssh::{shell_quote, Credential, Process, Session};

pub const CAMERA_SCRIPT: &str = include_str!("../../../../probe/basir_camera.py");
const DIR: &str = ".basir_station";
const LIBS_CHECK: &str = "import sys, json\nsys.path.insert(0, sys.argv[1])\nr = {'tag': 'cp%d%d' % sys.version_info[:2]}\ntry:\n    import numpy\n    r['numpy'] = numpy.__version__\nexcept Exception:\n    r['numpy'] = None\ntry:\n    import cv2\n    r['cv2'] = cv2.__version__\nexcept Exception as e:\n    r['cv2'] = None\n    r['cv2_error'] = str(e)[:200]\nprint(json.dumps(r))\n";
/// The units that may hold the camera (and the serial port) and are stopped while the page uses it.
const HOLDERS: [&str; 2] = ["basir-hil.service", "camera_logger.service"];
/// While this file exists the holders' drop-in keeps them from starting.
const CAMERA_FLAG: &str = "/run/basir_station_camera";

pub(super) struct CameraRun {
    proc: Process,
    port: u16,
    pub ready: CameraReady,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CameraReady {
    pub ready: bool,
    pub port: u16,
    pub opencv: bool,
    pub opencv_error: Option<String>,
    pub size: Vec<u32>,
    pub fake: Value,
    pub session: Option<String>,
    pub error: Option<String>,
    pub detail: Option<String>,
    /// Units the station stopped and will start again.
    pub stopped: Vec<String>,
    /// The config whose camera section the server opened.
    pub config: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct CameraOptions {
    /// `"1 4"`; empty = the server's default.
    pub gain: Option<String>,
    /// `"180 8000"`; empty = the config's range.
    pub exposure_us: Option<String>,
    /// Synthetic camera (tests, demos).
    #[serde(default)]
    pub fake: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct HttpReply {
    pub status: u16,
    pub content_type: String,
    #[serde(skip)]
    pub body: Vec<u8>,
}

/// GET or POST on the board's camera server, through an SSH tunnel (HTTP/1.0, one request per channel).
pub async fn http(session: &Session, port: u16, method: &str, path: &str, body: Option<&[u8]>) -> Result<HttpReply> {
    let mut s = session.tunnel("127.0.0.1", port).await?;
    let body = body.unwrap_or_default();
    let head = format!("{method} {path} HTTP/1.0\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    let io = |e: std::io::Error| Error::Ssh(format!("camera: {e}"));
    s.write_all(head.as_bytes()).await.map_err(io)?;
    s.write_all(body).await.map_err(io)?;
    s.flush().await.map_err(io)?;
    let mut buf = Vec::new();
    tokio::time::timeout(Duration::from_secs(20), s.read_to_end(&mut buf))
        .await
        .map_err(|_| Error::Timeout { what: format!("camera {path}"), addr: session.target.addr() })?
        .map_err(io)?;
    let split = buf.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(|| Error::Other("camera: bad reply".into()))?;
    let head = String::from_utf8_lossy(&buf[..split]).to_string();
    let status = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let content_type = head
        .lines()
        .find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("content-type")).map(|(_, v)| v.trim().to_string()))
        .unwrap_or_default();
    Ok(HttpReply { status, content_type, body: buf[split + 4..].to_vec() })
}

/// The wheels the station carries for the board (OpenCV, numpy), if it carries them.
/// Whether a wheel installs on the board's Python (tag "cp38" …): its own version, or abi3 from its
/// version on. All bundled wheels are manylinux aarch64, which every JetPack from 4 on runs.
pub fn wheel_fits(name: &str, tag: &str) -> bool {
    let parts: Vec<&str> = name.trim_end_matches(".whl").split('-').collect();
    if parts.len() < 5 {
        return false;
    }
    let (py, abi) = (parts[parts.len() - 3], parts[parts.len() - 2]);
    let ver = |t: &str| t.strip_prefix("cp").and_then(|v| v.get(1..)).and_then(|m| m.parse::<u32>().ok());
    match (ver(py), ver(tag)) {
        (Some(w), Some(b)) if abi == "abi3" => tag.starts_with("cp3") && py.starts_with("cp3") && w <= b,
        (Some(_), Some(_)) => py == tag,
        _ => false,
    }
}

/// The newest wheel of each package that fits the board's Python.
pub fn pick_wheels(wheels: &[PathBuf], tag: &str) -> Vec<PathBuf> {
    let mut best: std::collections::BTreeMap<String, PathBuf> = Default::default();
    for w in wheels {
        let name = w.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if !wheel_fits(&name, tag) {
            continue;
        }
        let pkg = name.split('-').next().unwrap_or_default().to_string();
        // file names sort by version within a package for the versions we ship
        let newer = best.get(&pkg).map(|b| version_key(&name) > version_key(&b.file_name().unwrap_or_default().to_string_lossy())).unwrap_or(true);
        if newer {
            best.insert(pkg, w.clone());
        }
    }
    best.into_values().collect()
}

fn version_key(name: &str) -> Vec<u32> {
    name.split('-').nth(1).unwrap_or_default().split('.').map(|p| p.parse().unwrap_or(0)).collect()
}

pub fn bundled_wheels(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "whl")).collect()).unwrap_or_default();
    v.sort();
    v
}

async fn libs_state(session: &Session, py: &str) -> Result<Value> {
    let o = session.exec(&format!("env OPENBLAS_CORETYPE=ARMV8 python3 - {}", shell_quote(py)), Some(LIBS_CHECK.as_bytes()), Duration::from_secs(60)).await?;
    Ok(serde_json::from_slice(&o.stdout).unwrap_or(Value::Null))
}

impl Station {
    /// Make sure the board can run the camera server: the script, and OpenCV + numpy for Python
    /// (unzipped from the bundled wheels into a private folder when the board lacks them).
    async fn camera_tools(session: &Session, wheels: &[PathBuf]) -> Result<(String, String, Value)> {
        let home = session.exec("printf %s \"$HOME\"", None, Duration::from_secs(10)).await?.stdout_text();
        let dir = format!("{home}/{DIR}");
        // one folder per Python version: a board may be reflashed to another JetPack
        let tag = session.exec("python3 -c \"import sys; print('cp%d%d' % sys.version_info[:2])\"", None, Duration::from_secs(20)).await?.stdout_text();
        let tag = tag.trim();
        let tag = if tag.starts_with("cp3") && tag.len() <= 6 { tag.to_string() } else { "cp3".to_string() };
        let py = format!("{dir}/py/{tag}");
        let out = session.exec(&format!("mkdir -p {d} && cat > {d}/basir_camera.py", d = shell_quote(&dir)), Some(CAMERA_SCRIPT.as_bytes()), Duration::from_secs(30)).await?;
        if !out.ok() {
            return Err(Error::Other(format!("camera script: {}", out.stderr_text().trim())));
        }
        let mut state = libs_state(session, &py).await?;
        let need = |state: &Value, k: &str| state.get(k).map(|v| v.is_null()).unwrap_or(true);
        if need(&state, "cv2") || need(&state, "numpy") {
            for w in &pick_wheels(wheels, &tag) {
                let name = w.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let is_np = name.starts_with("numpy");
                if (is_np && !need(&state, "numpy")) || (!is_np && !need(&state, "cv2")) {
                    continue;
                }
                let bytes = tokio::fs::read(w).await.map_err(|e| Error::Other(format!("{}: {e}", w.display())))?;
                let remote = format!("{dir}/{name}");
                let cmd = format!("cat > {r} && python3 -m zipfile -e {r} {p} && rm -f {r}", r = shell_quote(&remote), p = shell_quote(&py));
                let o = session.exec(&cmd, Some(&bytes), Duration::from_secs(600)).await?;
                if !o.ok() {
                    return Err(Error::Other(format!("{name}: {}", o.stderr_text().trim())));
                }
            }
            state = libs_state(session, &py).await?;
        }
        Ok((dir, py, state))
    }

    /// Start the camera server on the board (stopping basir-hil / camera_logger for as long as it runs).
    pub async fn camera_start(&self, key: &str, opts: CameraOptions, sudo_password: Option<String>, use_login_password: bool, wheel_dir: Option<PathBuf>) -> Result<CameraReady> {
        let b = self.board(key).await?;
        if let Some(run) = &*b.camera.lock().await {
            return Ok(run.ready.clone());
        }
        let (session, login_pw) = match &*b.link.lock().await {
            Link::Ssh { session, cred, .. } => (session.clone(), if let Credential::Password(p) = cred { Some(p.clone()) } else { None }),
            Link::Demo(_) => return Err(Error::Other("demo".into())),
        };
        let full = b.data.lock().await.merged.clone().ok_or_else(|| Error::NotConnected(key.into()))?;
        let config = crate::actions::pick_base_config(&full).or_else(|| crate::derive::active_build(&full).and_then(|a| a.config_path.clone()));
        // only what really holds the camera is stopped: basir-hil on a live-camera config, the logger;
        // a dataset HIL keeps running
        let active_cfg = crate::warnings::active_config(&full, crate::derive::active_build(&full).as_ref()).and_then(|c| c.kv.clone());
        let hil_on_camera = active_cfg.as_ref().map(|kv| crate::readiness::config_mode(kv) == "camera").unwrap_or(true);
        let active: Vec<String> = HOLDERS
            .iter()
            // a unit in its restart loop (activating / auto-restart) grabs the camera on every retry
            .filter(|u| full.unit(u).map(|x| x.is_active() || x.is_enabled() || x.active.as_deref() == Some("activating")).unwrap_or(false))
            .filter(|u| **u != "basir-hil.service" || hil_on_camera)
            .map(|u| u.trim_end_matches(".service").to_string())
            .collect();
        let pw = sudo_password.filter(|s| !s.is_empty()).or(if use_login_password { login_pw } else { None });
        if !active.is_empty() && pw.is_none() {
            return Err(Error::NeedSudo);
        }
        let wheels = wheel_dir.as_deref().map(bundled_wheels).unwrap_or_default();
        let (dir, pydir, libs) = Self::camera_tools(&session, &wheels).await?;
        let user = session.target.user.clone();
        let mut args = vec![format!("{dir}/basir_camera.py"), "--port".into(), "0".into(), "--pydir".into(), pydir];
        if opts.fake {
            args.push("--fake".into());
        } else if let Some(c) = &config {
            args.push("--config".into());
            args.push(c.clone());
        }
        if let Some(g) = opts.gain.filter(|g| !g.trim().is_empty()) {
            args.push("--gain".into());
            args.push(g);
        }
        if let Some(e) = opts.exposure_us.filter(|e| !e.trim().is_empty()) {
            args.push("--exposure-us".into());
            args.push(e);
        }
        // numpy's OpenBLAS dies with "Illegal instruction" on some Jetsons (Nano, JetPack 4) without it
        let py = format!("env OPENBLAS_CORETYPE=ARMV8 python3 -u {}", args.iter().map(|a| shell_quote(a)).collect::<Vec<_>>().join(" "));
        let mut proc = if active.is_empty() {
            session.spawn(&py).await?
        } else {
            // root shell: a runtime drop-in keeps the holders from starting while a flag file exists
            // (no restart loop or queued start can take the camera back; /run is gone after a reboot),
            // the server runs as the user, then the units are given back when it ends, unless another
            // camera server took over meanwhile and gives them back itself
            let units = active.iter().map(|u| format!("{u}.service")).collect::<Vec<_>>().join(" ");
            let script = format!(
                "for u in {units}; do mkdir -p /run/systemd/system/$u.d; \
                 printf \"[Unit]\\nConditionPathExists=!{flag}\\n\" > /run/systemd/system/$u.d/zz-basir-station-camera.conf; done; \
                 touch {flag}; systemctl daemon-reload; systemctl stop {units}; runuser -u {u} -- {py}; \
                 if ! pgrep -f '^python3 -u [^ ]*basir_camera[.]py' >/dev/null; then rm -f {flag}; systemctl start --no-block {units}; fi",
                flag = CAMERA_FLAG,
                u = shell_quote(&user)
            );
            let p = session.spawn(&format!("sudo -S -p '' -- sh -c {}", shell_quote(&script))).await?;
            let mut w = p.stdin();
            w.write_all(format!("{}\n", pw.unwrap_or_default()).as_bytes()).await.map_err(|e| Error::Ssh(e.to_string()))?;
            w.flush().await.map_err(|e| Error::Ssh(e.to_string()))?;
            p
        };
        // the first JSON line says ready or why not
        let mut line = Vec::new();
        let ready: CameraReady = loop {
            let chunk = tokio::time::timeout(Duration::from_secs(40), proc.next_stdout()).await;
            match chunk {
                Ok(Some(c)) => {
                    line.extend_from_slice(&c);
                    if let Some(pos) = line.iter().position(|&x| x == b'\n') {
                        let first = &line[..pos];
                        break serde_json::from_slice(first).unwrap_or(CameraReady { error: Some("bad_ready_line".into()), detail: Some(String::from_utf8_lossy(first).into()), ..Default::default() });
                    }
                }
                Ok(None) => {
                    let err = proc.stderr_text();
                    let code = if err.contains("incorrect password") || err.contains("try again") { "sudo_rejected" } else { "server_exited" };
                    break CameraReady { error: Some(code.into()), detail: Some(err.chars().rev().take(600).collect::<String>().chars().rev().collect()), ..Default::default() };
                }
                Err(_) => {
                    proc.kill().await;
                    break CameraReady { error: Some("start_timeout".into()), detail: Some(proc.stderr_text()), ..Default::default() };
                }
            }
        };
        let mut ready = CameraReady { stopped: active, config, ..ready };
        if ready.opencv_error.is_none() {
            ready.opencv_error = libs.get("cv2_error").and_then(|v| v.as_str()).map(String::from);
        }
        if !ready.ready {
            proc.kill().await;
            let _ = tokio::time::timeout(Duration::from_secs(10), proc.finish()).await;
            if ready.error.as_deref() == Some("sudo_rejected") {
                return Err(Error::SudoRejected);
            }
            return Ok(ready);
        }
        tracing::info!(board = key, port = ready.port, opencv = ready.opencv, stopped = ?ready.stopped, "camera server up");
        let port = ready.port;
        *b.camera.lock().await = Some(CameraRun { proc, port, ready: ready.clone() });
        Ok(ready)
    }

    /// Stop the camera server; the units it stopped come back (the root shell starts them).
    pub async fn camera_stop(&self, key: &str) -> Result<()> {
        let b = self.board(key).await?;
        let run = b.camera.lock().await.take();
        if let Some(mut run) = run {
            run.proc.close_stdin().await.ok();
            run.proc.kill().await;
            let _ = tokio::time::timeout(Duration::from_secs(20), run.proc.finish()).await;
            tracing::info!(board = key, "camera server stopped");
            if let Ok(snap) = self.refresh_board(&b, false).await {
                self.events.snapshot(key, &snap);
            }
        }
        Ok(())
    }

    /// A request to the running camera server.
    pub async fn camera_http(&self, key: &str, method: &str, path: &str, body: Option<Vec<u8>>) -> Result<HttpReply> {
        let b = self.board(key).await?;
        let port = b.camera.lock().await.as_ref().map(|r| r.port).ok_or_else(|| Error::Other("camera_off".into()))?;
        let session = match &*b.link.lock().await {
            Link::Ssh { session, .. } => session.clone(),
            Link::Demo(_) => return Err(Error::Other("demo".into())),
        };
        http(&session, port, method, path, body.as_deref()).await
    }

    pub async fn camera_running(&self, key: &str) -> Option<CameraReady> {
        let b = self.board(key).await.ok()?;
        let g = b.camera.lock().await;
        g.as_ref().map(|r| r.ready.clone())
    }
}

#[cfg(test)]
mod wheel_tests {
    use super::*;

    #[test]
    fn wheels_follow_the_boards_python() {
        let w: Vec<PathBuf> = [
            "numpy-1.19.5-cp36-cp36m-manylinux2014_aarch64.whl",
            "numpy-1.24.4-cp38-cp38-manylinux_2_17_aarch64.manylinux2014_aarch64.whl",
            "numpy-1.26.4-cp310-cp310-manylinux_2_17_aarch64.manylinux2014_aarch64.whl",
            "numpy-1.26.4-cp312-cp312-manylinux_2_17_aarch64.manylinux2014_aarch64.whl",
            "opencv_python_headless-4.6.0.66-cp36-abi3-manylinux_2_17_aarch64.manylinux2014_aarch64.whl",
            "opencv_python_headless-4.10.0.84-cp37-abi3-manylinux_2_17_aarch64.manylinux2014_aarch64.whl",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        let names = |tag: &str| pick_wheels(&w, tag).iter().map(|p| p.to_string_lossy().split('-').take(3).collect::<Vec<_>>().join("-")).collect::<Vec<_>>();
        assert_eq!(names("cp36"), ["numpy-1.19.5-cp36", "opencv_python_headless-4.6.0.66-cp36"]);
        assert_eq!(names("cp38"), ["numpy-1.24.4-cp38", "opencv_python_headless-4.10.0.84-cp37"]);
        assert_eq!(names("cp310"), ["numpy-1.26.4-cp310", "opencv_python_headless-4.10.0.84-cp37"]);
        assert_eq!(names("cp312"), ["numpy-1.26.4-cp312", "opencv_python_headless-4.10.0.84-cp37"]);
        assert!(names("cp39").iter().all(|n| !n.starts_with("numpy")));
    }
}
