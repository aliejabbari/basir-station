//! What both editions do the same way: the process environment set before Tauri starts, the station's own log
//! file, and a web view that comes back when its content process dies (Linux).

use std::path::Path;
use std::sync::OnceLock;
#[cfg(target_os = "linux")]
use std::time::{Duration, Instant};

/// WebKitGTK's DMA-BUF renderer. On some Linux PCs it kills the web content process (SIGSEGV) and the window
/// freezes: seen on Ubuntu 22.04, Xorg, an Intel iGPU with an NVIDIA RTX card driving the external monitor, with
/// the ground-control page open. With this set to 1 WebKit draws without it.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub(crate) const WEBKIT_DMABUF: &str = "WEBKIT_DISABLE_DMABUF_RENDERER";

/// The variable to set, given its value as the user left it: none when the user chose one (kept as it is).
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub(crate) fn webkit_env(current: Option<&std::ffi::OsStr>) -> Option<(&'static str, &'static str)> {
    current.is_none().then_some((WEBKIT_DMABUF, "1"))
}

/// The first thing `run` does: on Linux, turn WebKit's DMA-BUF renderer off before Tauri or WebKit starts, unless
/// the user set `WEBKIT_DISABLE_DMABUF_RENDERER` already. Elsewhere (WebView2 on Windows): nothing.
pub fn prepare_process_env() {
    #[cfg(target_os = "linux")]
    if let Some((k, v)) = webkit_env(std::env::var_os(WEBKIT_DMABUF).as_deref()) {
        // SAFETY: called first in `run`, before Tauri, WebKit or any other thread of this process starts
        unsafe { std::env::set_var(k, v) };
    }
}

static LOG_GUARD: OnceLock<tracing_appender::non_blocking::WorkerGuard> = OnceLock::new();

/// One log file a day in `dir`, fourteen kept (`BASIR_STATION_LOG` sets the filter); a panic is logged too.
pub fn init_logging(dir: &Path) {
    use tracing_subscriber::EnvFilter;
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let Ok(appender) = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("station")
        .filename_suffix("log")
        .max_log_files(14)
        .build(dir)
    else {
        return;
    };
    let (writer, guard) = tracing_appender::non_blocking(appender);
    let filter = EnvFilter::try_from_env("BASIR_STATION_LOG").unwrap_or_else(|_| EnvFilter::new("info,russh=warn,tao=warn,wry=warn"));
    if tracing_subscriber::fmt().with_writer(writer).with_ansi(false).with_target(false).with_env_filter(filter).try_init().is_ok() {
        let _ = LOG_GUARD.set(guard);
    }
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!("panic: {info}");
        default(info);
    }));
}

/// Reloads of the page after its content process died: at most three a minute, so a page that kills the process
/// at once is not loaded forever.
#[cfg(any(target_os = "linux", test))]
#[derive(Default)]
pub(crate) struct ReloadGate {
    times: Vec<std::time::Instant>,
}

#[cfg(any(target_os = "linux", test))]
impl ReloadGate {
    pub(crate) fn allow(&mut self, now: std::time::Instant) -> bool {
        self.times.retain(|t| now.duration_since(*t) < std::time::Duration::from_secs(60));
        if self.times.len() >= 3 {
            return false;
        }
        self.times.push(now);
        true
    }
}

/// Linux: when the web view's content process dies (a crash, its memory limit), the window would stay dead and
/// frozen; the page is loaded again instead, and it is logged. Elsewhere: nothing.
pub fn guard_web_process<R: tauri::Runtime>(w: &tauri::WebviewWindow<R>) {
    #[cfg(target_os = "linux")]
    {
        let label = w.label().to_string();
        let r = w.with_webview(move |pw| {
            use webkit2gtk::{WebProcessTerminationReason as Why, WebViewExt};
            let gate = std::sync::Mutex::new(ReloadGate::default());
            pw.inner().connect_web_process_terminated(move |wv, why| {
                let what = match why {
                    Why::Crashed => "crashed",
                    Why::ExceededMemoryLimit => "went over its memory limit",
                    Why::TerminatedByApi => "was ended by the app",
                    _ => "ended",
                };
                if matches!(why, Why::TerminatedByApi) {
                    tracing::info!(window = %label, "the web content process {what}");
                    return;
                }
                if gate.lock().map(|mut g| g.allow(Instant::now())).unwrap_or(false) {
                    tracing::error!(window = %label, "the web content process {what}; loading the page again");
                    wv.reload();
                } else {
                    tracing::error!(window = %label, "the web content process {what} again; not reloading more than 3 times in {:?}", Duration::from_secs(60));
                }
            });
        });
        if let Err(e) = r {
            tracing::warn!("cannot watch the web content process: {e}");
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = w;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webkit_dmabuf_is_turned_off_unless_the_user_chose() {
        assert_eq!(webkit_env(None), Some((WEBKIT_DMABUF, "1")));
        assert_eq!(webkit_env(Some(std::ffi::OsStr::new("0"))), None, "the user's own value stays");
        assert_eq!(webkit_env(Some(std::ffi::OsStr::new(""))), None);
    }

    /// The variable really is in the process environment afterwards (a child process: this test binary again, so
    /// the test threads never share a changing environment), and `run` sets it before anything else.
    #[test]
    fn the_webkit_variable_is_set_before_tauri_starts() {
        if std::env::var_os("BASIR_ENV_CHILD").is_some() {
            prepare_process_env();
            println!("WEBKIT=[{}]", std::env::var(WEBKIT_DMABUF).unwrap_or_default());
            return;
        }
        let exe = std::env::current_exe().unwrap();
        let child = |user: Option<&str>| {
            let mut c = std::process::Command::new(&exe);
            c.args(["--exact", "common::tests::the_webkit_variable_is_set_before_tauri_starts", "--nocapture", "--test-threads=1"]).env("BASIR_ENV_CHILD", "1").env_remove(WEBKIT_DMABUF);
            if let Some(v) = user {
                c.env(WEBKIT_DMABUF, v);
            }
            String::from_utf8_lossy(&c.output().unwrap().stdout).to_string()
        };
        if cfg!(target_os = "linux") {
            assert!(child(None).contains("WEBKIT=[1]"), "{}", child(None));
            assert!(child(Some("0")).contains("WEBKIT=[0]"), "the user's own value stays");
        } else {
            assert!(child(None).contains("WEBKIT=[]"), "nothing set outside Linux");
        }
        // `run` calls it first, before any Tauri builder exists
        let lib = include_str!("lib.rs");
        let body = lib.split("pub fn run() {").nth(1).expect("lib.rs has run()");
        let first = body.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with("//")).unwrap();
        assert_eq!(first, "common::prepare_process_env();");
    }

    #[test]
    fn a_dead_page_is_loaded_again_three_times_a_minute_at_most() {
        let t0 = std::time::Instant::now();
        let mut g = ReloadGate::default();
        assert!(g.allow(t0) && g.allow(t0 + std::time::Duration::from_secs(1)) && g.allow(t0 + std::time::Duration::from_secs(2)));
        assert!(!g.allow(t0 + std::time::Duration::from_secs(3)), "a fourth time in a minute: no");
        assert!(g.allow(t0 + std::time::Duration::from_secs(61)), "a minute later: yes");
    }
}
