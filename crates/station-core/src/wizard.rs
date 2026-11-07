//! The new-board wizard's memory: where each board's set-up got to, so it can be continued after
//! the Station was closed, the board rebooted or the operator went home. One record per board,
//! identified first by the module's USB serial (recovery mode), later by the board's own serial.
//!
//! Passwords are never kept here: the record holds no field for one, and anything in `data` that
//! looks like one is dropped before saving. The board's password lives in the OS keyring (with the
//! board's profile) and, until then, only in the window's memory.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::{Error, Result};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WizardState {
    pub id: String,
    /// `seeed_a603`, `orin_nano_devkit`, `recomputer_j401`.
    pub carrier: Option<String>,
    /// The step shown last.
    pub step: String,
    /// Steps whose check passed (or that the operator confirmed by hand).
    pub done: Vec<String>,
    /// Steps the operator skipped.
    pub skipped: Vec<String>,
    pub kit_dir: Option<String>,
    pub archives_dir: Option<String>,
    pub user: String,
    pub hostname: String,
    pub ip_cidr: String,
    /// The module seen in recovery mode (`Jetson Orin Nano 8GB ...`) and its USB serial.
    pub module: Option<String>,
    pub module_serial: Option<String>,
    /// The board's serial once it answered over SSH, and the profile made for it.
    pub board_serial: Option<String>,
    pub profile_id: Option<String>,
    /// The last root jobs (kit preparation, flash) and how they ended.
    pub kit_job: Option<String>,
    pub flash_job: Option<String>,
    pub flash_ok: Option<bool>,
    pub created_unix: f64,
    pub updated_unix: f64,
    pub finished: bool,
    /// Anything else the UI wants back (choices, which software source), never secrets.
    pub data: Map<String, Value>,
}

fn secret_key(k: &str) -> bool {
    let k = k.to_ascii_lowercase();
    ["password", "passwd", "secret", "token", "sudo"].iter().any(|s| k.contains(s))
}

fn scrub(v: &mut Value) {
    match v {
        Value::Object(m) => {
            m.retain(|k, _| !secret_key(k));
            for x in m.values_mut() {
                scrub(x);
            }
        }
        Value::Array(a) => a.iter_mut().for_each(scrub),
        _ => {}
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    format: u32,
    wizards: Vec<WizardState>,
}

/// `wizards.json` in the station's data folder.
pub struct Store {
    path: PathBuf,
    items: Vec<WizardState>,
}

impl Store {
    pub fn load(path: impl Into<PathBuf>) -> Store {
        let path = path.into();
        let items = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<File>(&b).ok()).map(|f| f.wizards).unwrap_or_default();
        Store { path, items }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Newest first.
    pub fn list(&self) -> Vec<WizardState> {
        let mut v = self.items.clone();
        v.sort_by(|a, b| b.updated_unix.total_cmp(&a.updated_unix));
        v
    }

    pub fn get(&self, id: &str) -> Option<&WizardState> {
        self.items.iter().find(|w| w.id == id)
    }

    /// Insert or replace by id (a new id when empty) and save. Returns what was saved.
    pub fn upsert(&mut self, mut w: WizardState, now_unix: f64) -> Result<WizardState> {
        if w.id.is_empty() {
            w.id = crate::fleet::new_id();
        }
        if w.id.len() > 64 || !w.id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)) {
            return Err(Error::Other(format!("odd wizard id {}", w.id)));
        }
        let mut data = Value::Object(std::mem::take(&mut w.data));
        scrub(&mut data);
        w.data = match data {
            Value::Object(m) => m,
            _ => Map::new(),
        };
        if let Some(old) = self.items.iter().find(|x| x.id == w.id) {
            w.created_unix = old.created_unix;
        }
        if w.created_unix == 0.0 {
            w.created_unix = now_unix;
        }
        w.updated_unix = now_unix;
        self.items.retain(|x| x.id != w.id);
        self.items.push(w.clone());
        self.save()?;
        Ok(w)
    }

    pub fn remove(&mut self, id: &str) -> Result<bool> {
        let n = self.items.len();
        self.items.retain(|x| x.id != id);
        let removed = self.items.len() != n;
        if removed {
            self.save()?;
        }
        Ok(removed)
    }

    fn save(&self) -> Result<()> {
        if let Some(d) = self.path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let f = File { format: 1, wizards: self.items.clone() };
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&f).map_err(|e| Error::Other(e.to_string()))?)?;
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wizards_survive_a_restart_without_secrets() {
        let d = std::env::temp_dir().join(format!("station-wizard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let path = d.join("wizards.json");
        let mut s = Store::load(&path);
        assert!(s.list().is_empty());
        let mut w = WizardState { carrier: Some("seeed_a603".into()), step: "recovery".into(), user: "vns".into(), hostname: "vns-07".into(), ip_cidr: "10.0.0.3/24".into(), ..Default::default() };
        w.done = vec!["carrier".into(), "kit".into()];
        w.data.insert("software_source".into(), Value::String("archive".into()));
        w.data.insert("password".into(), Value::String("hunter2".into()));
        w.data.insert("nested".into(), serde_json::json!({"sudo_password": "x", "keep": 1, "list": [{"Secret": "y", "ok": true}]}));
        let saved = s.upsert(w, 100.0).unwrap();
        assert!(!saved.id.is_empty());
        assert_eq!(saved.created_unix, 100.0);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("hunter2") && !text.contains("\"x\"") && !text.contains("\"y\""), "{text}");
        assert!(!text.to_ascii_lowercase().contains("password"));
        // a new Station reads it back
        let mut s2 = Store::load(&path);
        let back = s2.get(&saved.id).unwrap().clone();
        assert_eq!(back.step, "recovery");
        assert_eq!(back.done, vec!["carrier", "kit"]);
        assert_eq!(back.data["software_source"], "archive");
        assert_eq!(back.data["nested"]["keep"], 1);
        assert_eq!(back.data["nested"]["list"][0]["ok"], true);
        // updated in place, created time kept, newest first
        let mut b2 = back.clone();
        b2.step = "flash".into();
        let b2 = s2.upsert(b2, 200.0).unwrap();
        assert_eq!((b2.created_unix, b2.updated_unix), (100.0, 200.0));
        s2.upsert(WizardState { id: "second".into(), ..Default::default() }, 150.0).unwrap();
        assert_eq!(s2.list().iter().map(|w| w.id.as_str()).collect::<Vec<_>>(), vec![saved.id.as_str(), "second"]);
        assert!(s2.upsert(WizardState { id: "../evil".into(), ..Default::default() }, 1.0).is_err());
        assert!(s2.remove("second").unwrap());
        assert!(!s2.remove("second").unwrap());
        assert_eq!(Store::load(&path).list().len(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }
}
