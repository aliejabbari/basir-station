//! SSH to a board: connect, authenticate, run a command with stdin, open a tunnel.
//!
//! Pure Rust (russh), so the same code runs on Ubuntu and Windows with no OpenSSH install.
//! The server key is recorded during the handshake and judged afterwards, by the fleet
//! store, against the board's serial number: on the shared 10.0.0.3 slot a changed key is
//! normally a different board, and only a changed key for the same serial is suspicious.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use russh::client::{self, Handle};
use russh::keys::{self, HashAlg, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh::{ChannelMsg, Disconnect};
use serde::Serialize;
use tokio::io::AsyncWriteExt;

use crate::error::{Error, Result};

#[derive(Debug, Clone, Serialize, PartialEq, Eq, Hash)]
pub struct Target {
    pub host: String,
    pub port: u16,
    pub user: String,
}

impl Target {
    pub fn new(host: impl Into<String>, user: impl Into<String>) -> Self {
        Target { host: host.into(), port: 22, user: user.into() }
    }
    pub fn addr(&self) -> String {
        if self.host.contains(':') && !self.host.starts_with('[') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

/// How to prove who we are. Secrets live here only for the length of a connect.
#[derive(Clone)]
pub enum Credential {
    Password(String),
    KeyFile { path: PathBuf, passphrase: Option<String> },
    /// The running ssh-agent (or Pageant / the Windows OpenSSH agent).
    Agent,
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Credential::Password(_) => write!(f, "Password(***)"),
            Credential::KeyFile { path, .. } => write!(f, "KeyFile({})", path.display()),
            Credential::Agent => write!(f, "Agent"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Options {
    pub connect_timeout: Duration,
    pub auth_timeout: Duration,
    pub keepalive: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            connect_timeout: Duration::from_secs(6),
            auth_timeout: Duration::from_secs(12),
            keepalive: Duration::from_secs(5),
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct HostKey {
    pub algorithm: String,
    /// `SHA256:...`, as `ssh-keygen -l` prints it.
    pub fingerprint: String,
    pub openssh: String,
}

impl HostKey {
    fn from_key(k: &PublicKey) -> Self {
        HostKey {
            algorithm: k.algorithm().as_str().to_string(),
            fingerprint: k.fingerprint(HashAlg::Sha256).to_string(),
            openssh: k.to_openssh().unwrap_or_default(),
        }
    }
}

struct Recorder {
    seen: Arc<Mutex<Option<HostKey>>>,
}

impl client::Handler for Recorder {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> std::result::Result<bool, Self::Error> {
        let k = match key {
            PublicKeyOrCertificate::PublicKey { key, .. } => HostKey::from_key(key),
            PublicKeyOrCertificate::Certificate(c) => HostKey::from_key(&PublicKey::from(c.public_key().clone())),
        };
        if let Ok(mut s) = self.seen.lock() {
            *s = Some(k);
        }
        Ok(true)
    }
}

/// One authenticated SSH connection. Cheap to share: every call opens its own channel.
pub struct Session {
    handle: Handle<Recorder>,
    pub target: Target,
    pub host_key: HostKey,
    pub connected_at: Instant,
    /// The server's identification string (e.g. `SSH-2.0-OpenSSH_8.9p1 Ubuntu-3ubuntu0.13`).
    pub auth_method: &'static str,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ExecOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_status: Option<u32>,
    pub elapsed_ms: u64,
}

impl ExecOutput {
    pub fn ok(&self) -> bool {
        self.exit_status == Some(0)
    }
    pub fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
    pub fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }
}

fn map_connect_err(e: russh::Error, target: &Target) -> Error {
    match e {
        russh::Error::IO(io) => Error::from_io(io, &target.addr()),
        russh::Error::ConnectionTimeout | russh::Error::Elapsed(_) => Error::Timeout { what: "connect".into(), addr: target.addr() },
        other => Error::Ssh(other.to_string()),
    }
}

fn client_config(opts: &Options) -> Arc<client::Config> {
    Arc::new(client::Config {
        inactivity_timeout: None,
        keepalive_interval: Some(opts.keepalive),
        keepalive_max: 3,
        nodelay: true,
        ..Default::default()
    })
}

impl Session {
    pub async fn connect(target: &Target, cred: &Credential, opts: &Options) -> Result<Session> {
        let seen = Arc::new(Mutex::new(None));
        let fut = client::connect(client_config(opts), target.addr(), Recorder { seen: seen.clone() });
        Self::authenticated(fut, seen, target, cred, opts).await
    }

    /// `connect` over a TCP connection already made (one that leaves through a chosen interface).
    pub async fn connect_on(stream: tokio::net::TcpStream, target: &Target, cred: &Credential, opts: &Options) -> Result<Session> {
        let seen = Arc::new(Mutex::new(None));
        let fut = client::connect_stream(client_config(opts), stream, Recorder { seen: seen.clone() });
        Self::authenticated(fut, seen, target, cred, opts).await
    }

    async fn authenticated(
        fut: impl std::future::Future<Output = std::result::Result<Handle<Recorder>, russh::Error>>,
        seen: Arc<Mutex<Option<HostKey>>>,
        target: &Target,
        cred: &Credential,
        opts: &Options,
    ) -> Result<Session> {
        let addr = target.addr();
        let mut handle = match tokio::time::timeout(opts.connect_timeout, fut).await {
            Err(_) => return Err(Error::Timeout { what: "connect".into(), addr }),
            Ok(Err(e)) => return Err(map_connect_err(e, target)),
            Ok(Ok(h)) => h,
        };
        let host_key = seen.lock().ok().and_then(|s| s.clone()).ok_or_else(|| Error::Ssh("no host key".into()))?;
        let method = match tokio::time::timeout(opts.auth_timeout, authenticate(&mut handle, target, cred)).await {
            Err(_) => return Err(Error::Timeout { what: "auth".into(), addr: target.addr() }),
            Ok(r) => r?,
        };
        Ok(Session { handle, target: target.clone(), host_key, connected_at: Instant::now(), auth_method: method })
    }

    /// The server's host key, from a key exchange only: nothing is sent to authenticate (finding boards
    /// on the network matches it against the boards seen before).
    pub async fn host_key(target: &Target, timeout: Duration) -> Result<HostKey> {
        let addr = target.addr();
        let stream = match tokio::time::timeout(timeout, tokio::net::TcpStream::connect(addr.clone())).await {
            Err(_) => return Err(Error::Timeout { what: "connect".into(), addr }),
            Ok(Err(e)) => return Err(Error::from_io(e, &addr)),
            Ok(Ok(s)) => s,
        };
        Self::host_key_on(stream, target, timeout).await
    }

    /// `host_key` over a TCP connection already made.
    pub async fn host_key_on(stream: tokio::net::TcpStream, target: &Target, timeout: Duration) -> Result<HostKey> {
        let config = Arc::new(client::Config { inactivity_timeout: Some(timeout), nodelay: true, ..Default::default() });
        let seen = Arc::new(Mutex::new(None));
        let addr = target.addr();
        let fut = client::connect_stream(config, stream, Recorder { seen: seen.clone() });
        let handle = match tokio::time::timeout(timeout, fut).await {
            Err(_) => return Err(Error::Timeout { what: "connect".into(), addr }),
            Ok(Err(e)) => return Err(map_connect_err(e, target)),
            Ok(Ok(h)) => h,
        };
        let _ = handle.disconnect(Disconnect::ByApplication, "", "en").await;
        let k = seen.lock().ok().and_then(|s| s.clone());
        k.ok_or_else(|| Error::Ssh("no host key".into()))
    }

    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }

    /// Run a command; `stdin` is written and closed first. The whole call is bounded by `timeout`.
    pub async fn exec(&self, command: &str, stdin: Option<&[u8]>, timeout: Duration) -> Result<ExecOutput> {
        let started = Instant::now();
        let fut = async {
            let mut ch = self.handle.channel_open_session().await.map_err(|e| Error::Ssh(e.to_string()))?;
            ch.exec(true, command).await.map_err(|e| Error::Ssh(e.to_string()))?;
            if let Some(input) = stdin {
                let mut w = ch.make_writer();
                w.write_all(input).await.map_err(|e| Error::Ssh(e.to_string()))?;
                w.flush().await.map_err(|e| Error::Ssh(e.to_string()))?;
                drop(w);
            }
            ch.eof().await.map_err(|e| Error::Ssh(e.to_string()))?;
            let mut out = ExecOutput::default();
            while let Some(msg) = ch.wait().await {
                match msg {
                    ChannelMsg::Data { data } => out.stdout.extend_from_slice(&data),
                    ChannelMsg::ExtendedData { data, ext } if ext == 1 => out.stderr.extend_from_slice(&data),
                    ChannelMsg::ExitStatus { exit_status } => out.exit_status = Some(exit_status),
                    _ => {}
                }
            }
            Ok::<_, Error>(out)
        };
        match tokio::time::timeout(timeout, fut).await {
            Err(_) => Err(Error::Timeout { what: format!("command `{}`", short(command)), addr: self.target.addr() }),
            Ok(Ok(mut out)) => {
                out.elapsed_ms = started.elapsed().as_millis() as u64;
                Ok(out)
            }
            Ok(Err(e)) => Err(e),
        }
    }

    /// Start a command and leave it running: the caller streams its stdin and stdout (a tar pipe,
    /// the camera server). Closing the channel (dropping the halves) ends the command's stdin.
    pub async fn spawn(&self, command: &str) -> Result<Process> {
        let ch = self.handle.channel_open_session().await.map_err(|e| Error::Ssh(e.to_string()))?;
        ch.exec(true, command).await.map_err(|e| Error::Ssh(e.to_string()))?;
        let (read, write) = ch.split();
        Ok(Process { read, write, stderr: Vec::new(), exit: None })
    }

    /// A TCP stream to `host:port` as seen from the board (an SSH direct-tcpip tunnel).
    pub async fn tunnel(&self, host: &str, port: u16) -> Result<russh::ChannelStream<client::Msg>> {
        let ch = self
            .handle
            .channel_open_direct_tcpip(host.to_string(), port as u32, "127.0.0.1".to_string(), 0)
            .await
            .map_err(|e| Error::Ssh(format!("tunnel to {host}:{port}: {e}")))?;
        Ok(ch.into_stream())
    }

    /// An SFTP session over this connection.
    pub async fn sftp(&self) -> Result<russh_sftp::client::SftpSession> {
        let ch = self.handle.channel_open_session().await.map_err(|e| Error::Ssh(e.to_string()))?;
        ch.request_subsystem(true, "sftp").await.map_err(|e| Error::Ssh(e.to_string()))?;
        russh_sftp::client::SftpSession::new(ch.into_stream()).await.map_err(|e| Error::Ssh(format!("sftp: {e}")))
    }

    pub async fn close(&self) {
        let _ = self.handle.disconnect(Disconnect::ByApplication, "", "en").await;
    }
}

/// A command started with `Session::spawn`.
pub struct Process {
    read: russh::ChannelReadHalf,
    write: russh::ChannelWriteHalf<client::Msg>,
    /// What the command wrote to stderr so far (kept to the last 16 kB).
    pub stderr: Vec<u8>,
    pub exit: Option<u32>,
}

impl Process {
    /// A writer for the command's stdin.
    pub fn stdin(&self) -> impl tokio::io::AsyncWrite + Send + Unpin + 'static {
        self.write.make_writer()
    }

    /// Tell the command its input is complete.
    pub async fn close_stdin(&self) -> Result<()> {
        self.write.eof().await.map_err(|e| Error::Ssh(e.to_string()))
    }

    /// The next piece of stdout; `None` once the command is gone (then `exit` holds its status).
    pub async fn next_stdout(&mut self) -> Option<Vec<u8>> {
        while let Some(msg) = self.read.wait().await {
            match msg {
                ChannelMsg::Data { data } => return Some(data.to_vec()),
                ChannelMsg::ExtendedData { data, ext } if ext == 1 => {
                    self.stderr.extend_from_slice(&data);
                    if self.stderr.len() > 16384 {
                        let cut = self.stderr.len() - 16384;
                        self.stderr.drain(..cut);
                    }
                }
                ChannelMsg::ExitStatus { exit_status } => self.exit = Some(exit_status),
                _ => {}
            }
        }
        None
    }

    /// Read to the end and return the exit status (stdout is discarded).
    pub async fn finish(&mut self) -> Option<u32> {
        while self.next_stdout().await.is_some() {}
        self.exit
    }

    pub fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).trim().to_string()
    }

    pub async fn kill(&self) {
        let _ = self.write.signal(russh::Sig::TERM).await;
        let _ = self.write.close().await;
    }
}

fn short(cmd: &str) -> String {
    let c: String = cmd.chars().take(60).collect();
    if cmd.len() > 60 { format!("{c}…") } else { c }
}

async fn authenticate(handle: &mut Handle<Recorder>, target: &Target, cred: &Credential) -> Result<&'static str> {
    let user = target.user.clone();
    match cred {
        Credential::Password(p) => {
            let r = handle.authenticate_password(user, p.clone()).await.map_err(|e| Error::Ssh(e.to_string()))?;
            if r.success() { Ok("password") } else { Err(Error::AuthRejected { user: target.user.clone(), method: "password".into() }) }
        }
        Credential::KeyFile { path, passphrase } => {
            let key = keys::load_secret_key(path, passphrase.as_deref())
                .map_err(|e| Error::Key { path: path.display().to_string(), reason: e.to_string() })?;
            let hash = handle.best_supported_rsa_hash().await.map_err(|e| Error::Ssh(e.to_string()))?.flatten();
            let r = handle
                .authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                .await
                .map_err(|e| Error::Ssh(e.to_string()))?;
            if r.success() { Ok("key") } else { Err(Error::AuthRejected { user: target.user.clone(), method: "key".into() }) }
        }
        Credential::Agent => agent_auth(handle, target).await,
    }
}

#[cfg(unix)]
async fn agent_auth(handle: &mut Handle<Recorder>, target: &Target) -> Result<&'static str> {
    let mut agent = keys::agent::client::AgentClient::connect_env().await.map_err(|e| Error::Agent(e.to_string()))?;
    agent_try(handle, target, &mut agent).await
}

#[cfg(windows)]
async fn agent_auth(handle: &mut Handle<Recorder>, target: &Target) -> Result<&'static str> {
    if let Ok(mut agent) = keys::agent::client::AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await {
        if let Ok(m) = agent_try(handle, target, &mut agent).await {
            return Ok(m);
        }
    }
    let mut agent = keys::agent::client::AgentClient::connect_pageant().await.map_err(|e| Error::Agent(e.to_string()))?;
    agent_try(handle, target, &mut agent).await
}

async fn agent_try<S>(handle: &mut Handle<Recorder>, target: &Target, agent: &mut keys::agent::client::AgentClient<S>) -> Result<&'static str>
where
    S: keys::agent::client::AgentStream + Send + Unpin + 'static,
{
    let ids = agent.request_identities().await.map_err(|e| Error::Agent(e.to_string()))?;
    let hash = handle.best_supported_rsa_hash().await.map_err(|e| Error::Ssh(e.to_string()))?.flatten();
    for id in ids {
        let key = match &id {
            keys::agent::AgentIdentity::PublicKey { key, .. } => key.clone(),
            keys::agent::AgentIdentity::Certificate { .. } => continue,
        };
        match handle.authenticate_publickey_with(target.user.clone(), key, hash, agent).await {
            Ok(r) if r.success() => return Ok("agent"),
            _ => continue,
        }
    }
    Err(Error::AuthRejected { user: target.user.clone(), method: "agent".into() })
}

/// Private keys a user normally has, in the order OpenSSH tries them.
pub fn default_key_files() -> Vec<PathBuf> {
    let Some(home) = home_dir() else { return vec![] };
    ["id_ed25519", "id_ecdsa", "id_rsa"]
        .iter()
        .map(|n| home.join(".ssh").join(n))
        .filter(|p| p.is_file())
        .collect()
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

/// Single-quote a string for a POSIX shell (`'it'\''s'`).
pub fn shell_quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./=:,+@%".contains(c)) {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', "'\\''"))
}

pub fn is_key_file(p: &Path) -> bool {
    std::fs::read_to_string(p).map(|t| t.contains("PRIVATE KEY")).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(shell_quote("/home/vns/a.cfg"), "/home/vns/a.cfg");
        assert_eq!(shell_quote("/media/x/New Volume"), "'/media/x/New Volume'");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
        assert_eq!(shell_quote(""), "''");
    }

    #[test]
    fn addr_forms() {
        assert_eq!(Target::new("10.0.0.3", "vns").addr(), "10.0.0.3:22");
        assert_eq!(Target { host: "fe80::1".into(), port: 2222, user: "vns".into() }.addr(), "[fe80::1]:2222");
    }
}
