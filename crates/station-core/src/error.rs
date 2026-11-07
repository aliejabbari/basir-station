//! Errors with a stable code, so the UI can explain each one in Persian or English and say
//! what to check, instead of showing a library's message.

use serde::Serialize;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{addr}: connection refused")]
    Refused { addr: String },
    #[error("{addr}: no route to host")]
    Unreachable { addr: String },
    #[error("{addr}: {what} timed out")]
    Timeout { what: String, addr: String },
    #[error("{addr}: {reason}")]
    Network { addr: String, reason: String },
    #[error("the board rejected {method} authentication for user {user}")]
    AuthRejected { user: String, method: String },
    #[error("cannot use key {path}: {reason}")]
    Key { path: String, reason: String },
    #[error("ssh agent: {0}")]
    Agent(String),
    #[error("ssh: {0}")]
    Ssh(String),
    #[error("python3 is not installed on the board")]
    PythonMissing,
    #[error("probe failed (exit {code:?}): {stderr}")]
    ProbeFailed { code: Option<u32>, stderr: String },
    #[error("probe output is not valid JSON: {0}")]
    ProbeParse(String),
    #[error("not connected to {0}")]
    NotConnected(String),
    #[error("a password is needed for {0}")]
    NeedPassword(String),
    #[error("the system keyring is not available: {0}")]
    Keyring(String),
    #[error("no saved board {0}")]
    UnknownProfile(String),
    #[error("{0}")]
    NotFound(String),
    #[error("sudo did not accept the password")]
    SudoRejected,
    #[error("this change needs the board's sudo password")]
    NeedSudo,
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Other(String),
    /// An error with its own stable code (`flash.no_pkexec`, `plan.invalid`, ...).
    #[error("{1}")]
    Coded(&'static str, String),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    pub fn from_io(e: std::io::Error, addr: &str) -> Error {
        use std::io::ErrorKind as K;
        match e.kind() {
            K::ConnectionRefused => Error::Refused { addr: addr.into() },
            K::TimedOut => Error::Timeout { what: "connect".into(), addr: addr.into() },
            K::HostUnreachable | K::NetworkUnreachable => Error::Unreachable { addr: addr.into() },
            _ if e.raw_os_error() == Some(113) || e.raw_os_error() == Some(10065) => {
                Error::Unreachable { addr: addr.into() }
            }
            _ => Error::Network { addr: addr.into(), reason: e.to_string() },
        }
    }

    /// Stable identifier the UI translates.
    pub fn code(&self) -> &'static str {
        match self {
            Error::Refused { .. } => "net.refused",
            Error::Unreachable { .. } => "net.unreachable",
            Error::Timeout { .. } => "net.timeout",
            Error::Network { .. } => "net.error",
            Error::AuthRejected { .. } => "auth.rejected",
            Error::Key { .. } => "auth.key",
            Error::Agent(_) => "auth.agent",
            Error::Ssh(_) => "ssh.error",
            Error::PythonMissing => "probe.python_missing",
            Error::ProbeFailed { .. } => "probe.failed",
            Error::ProbeParse(_) => "probe.parse",
            Error::NotConnected(_) => "session.not_connected",
            Error::NeedPassword(_) => "auth.need_password",
            Error::Keyring(_) => "keyring.unavailable",
            Error::UnknownProfile(_) => "profile.unknown",
            Error::NotFound(_) => "not_found",
            Error::SudoRejected => "sudo.rejected",
            Error::NeedSudo => "sudo.needed",
            Error::Io(_) => "io",
            Error::Other(_) => "other",
            Error::Coded(c, _) => c,
        }
    }

    pub fn info(&self) -> ErrorInfo {
        ErrorInfo { code: self.code(), message: self.to_string() }
    }
}

/// What the UI receives for a failed call.
#[derive(Debug, Clone, Serialize)]
pub struct ErrorInfo {
    pub code: &'static str,
    pub message: String,
}

impl From<Error> for ErrorInfo {
    fn from(e: Error) -> Self {
        e.info()
    }
}
