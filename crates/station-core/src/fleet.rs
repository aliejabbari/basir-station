//! The station's memory of boards: saved connection profiles, and every board ever seen,
//! keyed by its serial number.
//!
//! Two lessons are built in. Boards are swapped onto the same IP (10.0.0.3 has held vns,
//! vns-03 and the ...0459 board), so an IP or a hostname never identifies a board: the
//! serial does. And a crash-loop was once diagnosed on the wrong board because a changed
//! SSH host key was dismissed as a reflash, so the station states which of the three cases
//! a new key is: another board in the slot, this board with a new key, or a new board.
//!
//! Secrets are not stored here; the app keeps passwords in the OS keyring.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum AuthKind {
    #[default]
    Password,
    Key,
    Agent,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: AuthKind,
    pub key_path: Option<String>,
    /// A password for this profile is in the OS keyring.
    pub password_saved: bool,
    /// Pin: warn when another board answers at this address.
    pub expected_serial: Option<String>,
    pub notes: String,
    pub created_unix: f64,
    pub last_serial: Option<String>,
    pub last_hostname: Option<String>,
    pub last_seen_unix: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct KnownBoard {
    pub serial: String,
    pub hostname: Option<String>,
    pub model: Option<String>,
    /// Host key fingerprints this board has shown, oldest first; the last is current.
    pub fingerprints: Vec<String>,
    pub first_seen_unix: f64,
    pub last_seen_unix: f64,
    pub last_address: Option<String>,
    /// An operator's name for the board (e.g. "Kashan HIL box").
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct FleetData {
    pub version: u32,
    pub profiles: Vec<Profile>,
    pub boards: BTreeMap<String, KnownBoard>,
    /// address (host:port) -> serial last seen there
    pub addresses: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum KeyVerdict {
    /// First time this serial is seen.
    NewBoard,
    Known,
    /// Same serial, another host key: reflashed, or not the board it claims to be.
    Changed { previous: String },
    /// The board has no readable serial; nothing can be verified.
    NoSerial,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SlotVerdict {
    First,
    Same,
    /// Another board now answers at this address.
    Swapped { previous_serial: String, previous_hostname: Option<String> },
}

#[derive(Debug, Clone, Serialize)]
pub struct Observation {
    pub key: KeyVerdict,
    pub slot: SlotVerdict,
    /// The profile's pinned serial does not match the board that answered.
    pub pin_mismatch: Option<String>,
}

pub struct Store {
    path: PathBuf,
    pub data: FleetData,
}

impl Store {
    /// Load the store; a missing file is an empty fleet, a damaged one is kept aside.
    pub fn load(path: impl AsRef<Path>) -> Store {
        let path = path.as_ref().to_path_buf();
        let data = match std::fs::read(&path) {
            Ok(b) => match serde_json::from_slice::<FleetData>(&b) {
                Ok(d) => d,
                Err(_) => {
                    let _ = std::fs::rename(&path, path.with_extension("json.damaged"));
                    FleetData::default()
                }
            },
            Err(_) => FleetData::default(),
        };
        Store { path, data }
    }

    /// Written to a temporary file and renamed, so a crash never leaves half a file.
    pub fn save(&self) -> std::io::Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut d = self.data.clone();
        d.version = 1;
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&d).map_err(std::io::Error::other)?)?;
        std::fs::rename(&tmp, &self.path)
    }

    pub fn profile(&self, id: &str) -> Option<&Profile> {
        self.data.profiles.iter().find(|p| p.id == id)
    }

    pub fn upsert_profile(&mut self, p: Profile) {
        match self.data.profiles.iter_mut().find(|x| x.id == p.id) {
            Some(x) => *x = p,
            None => self.data.profiles.push(p),
        }
    }

    pub fn remove_profile(&mut self, id: &str) -> bool {
        let n = self.data.profiles.len();
        self.data.profiles.retain(|p| p.id != id);
        n != self.data.profiles.len()
    }

    /// Which known board shows this host key, before any password is sent.
    pub fn board_by_fingerprint(&self, fp: &str) -> Option<&KnownBoard> {
        self.data.boards.values().find(|b| b.fingerprints.last().map(|f| f == fp).unwrap_or(false))
    }

    /// Record what answered at `address` and judge its key and slot.
    pub fn observe(
        &mut self,
        address: &str,
        serial: Option<&str>,
        hostname: Option<&str>,
        model: Option<&str>,
        fingerprint: &str,
        now: f64,
        profile_id: Option<&str>,
    ) -> Observation {
        let serial = serial.map(|s| s.trim()).filter(|s| !s.is_empty());
        let slot = match (self.data.addresses.get(address), serial) {
            (None, _) => SlotVerdict::First,
            (Some(prev), Some(s)) if prev == s => SlotVerdict::Same,
            (Some(prev), Some(_)) => SlotVerdict::Swapped {
                previous_serial: prev.clone(),
                previous_hostname: self.data.boards.get(prev).and_then(|b| b.hostname.clone()),
            },
            (Some(_), None) => SlotVerdict::First,
        };
        let key = match serial {
            None => KeyVerdict::NoSerial,
            Some(s) => match self.data.boards.get_mut(s) {
                None => {
                    self.data.boards.insert(
                        s.to_string(),
                        KnownBoard {
                            serial: s.to_string(),
                            hostname: hostname.map(String::from),
                            model: model.map(String::from),
                            fingerprints: vec![fingerprint.to_string()],
                            first_seen_unix: now,
                            last_seen_unix: now,
                            last_address: Some(address.to_string()),
                            label: None,
                        },
                    );
                    KeyVerdict::NewBoard
                }
                Some(b) => {
                    let previous = b.fingerprints.last().cloned();
                    b.last_seen_unix = now;
                    b.last_address = Some(address.to_string());
                    if hostname.is_some() {
                        b.hostname = hostname.map(String::from);
                    }
                    if model.is_some() {
                        b.model = model.map(String::from);
                    }
                    match previous {
                        Some(p) if p != fingerprint => {
                            b.fingerprints.push(fingerprint.to_string());
                            KeyVerdict::Changed { previous: p }
                        }
                        Some(_) => KeyVerdict::Known,
                        None => {
                            b.fingerprints.push(fingerprint.to_string());
                            KeyVerdict::Known
                        }
                    }
                }
            },
        };
        if let Some(s) = serial {
            self.data.addresses.insert(address.to_string(), s.to_string());
        }
        let mut pin_mismatch = None;
        if let Some(pid) = profile_id {
            if let Some(p) = self.data.profiles.iter_mut().find(|p| p.id == pid) {
                if let (Some(want), Some(got)) = (p.expected_serial.as_deref(), serial) {
                    if want != got {
                        pin_mismatch = Some(want.to_string());
                    }
                }
                p.last_serial = serial.map(String::from);
                p.last_hostname = hostname.map(String::from);
                p.last_seen_unix = Some(now);
            }
        }
        Observation { key, slot, pin_mismatch }
    }

    /// Accept a changed key for a board (after the operator confirmed it was reflashed).
    pub fn accept_key(&mut self, serial: &str, fingerprint: &str) {
        if let Some(b) = self.data.boards.get_mut(serial) {
            if b.fingerprints.last().map(|f| f != fingerprint).unwrap_or(true) {
                b.fingerprints.push(fingerprint.to_string());
            }
        }
    }
}

/// A short random id for a new profile.
pub fn new_id() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let n = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let mix = (n ^ (n >> 17) ^ (std::process::id() as u128) << 7) as u64;
    format!("b{:012x}", mix & 0xffff_ffff_ffff)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_swaps_and_key_changes() {
        let dir = std::env::temp_dir().join(format!("station-fleet-test-{}", std::process::id()));
        let path = dir.join("fleet.json");
        let mut s = Store::load(&path);
        let a = "10.0.0.3:22";
        let o = s.observe(a, Some("1423125011012"), Some("vns"), None, "SHA256:aaa", 1.0, None);
        assert_eq!(o.key, KeyVerdict::NewBoard);
        assert_eq!(o.slot, SlotVerdict::First);
        let o = s.observe(a, Some("1423125011012"), Some("vns"), None, "SHA256:aaa", 2.0, None);
        assert_eq!(o.key, KeyVerdict::Known);
        assert_eq!(o.slot, SlotVerdict::Same);
        // another board in the same slot: a new key is expected, not alarming
        let o = s.observe(a, Some("1423125010459"), Some("vns-03"), None, "SHA256:bbb", 3.0, None);
        assert_eq!(o.key, KeyVerdict::NewBoard);
        assert_eq!(o.slot, SlotVerdict::Swapped { previous_serial: "1423125011012".into(), previous_hostname: Some("vns".into()) });
        // the first board back with a different key: that is the suspicious case
        let o = s.observe(a, Some("1423125011012"), Some("vns"), None, "SHA256:ccc", 4.0, None);
        assert_eq!(o.key, KeyVerdict::Changed { previous: "SHA256:aaa".into() });
        assert!(s.board_by_fingerprint("SHA256:ccc").is_some());
        s.save().unwrap();
        let s2 = Store::load(&path);
        assert_eq!(s2.data.boards.len(), 2);
        assert_eq!(s2.data.addresses[a], "1423125011012");
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn pin_mismatch() {
        let mut s = Store { path: PathBuf::from("/nonexistent/x.json"), data: FleetData::default() };
        s.upsert_profile(Profile { id: "p1".into(), expected_serial: Some("111".into()), ..Default::default() });
        let o = s.observe("10.0.0.3:22", Some("222"), None, None, "SHA256:x", 1.0, Some("p1"));
        assert_eq!(o.pin_mismatch.as_deref(), Some("111"));
        assert_eq!(s.profile("p1").unwrap().last_serial.as_deref(), Some("222"));
    }
}
