//! Hands heavy-session warnings from tachi-bar (which samples) to the status
//! line stage (which runs in every session) through one small file. The file
//! exists only while some session is heavy.

use super::Loads;
use crate::state;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Set for the chained status line command while its session is heavy.
pub const WARNING_ENV: &str = "TACHI_LOAD_WARNING";

/// Three missed samples: the bar has quit, so its last word no longer counts.
const FRESH_SECS: u64 = 30;

#[derive(Serialize, Deserialize)]
struct Warnings {
    at: u64,
    /// session id -> text to show
    sessions: HashMap<String, String>,
}

fn path() -> PathBuf {
    state::data_dir().join("load-warnings.json")
}

pub fn publish(loads: &Loads) {
    publish_at(&path(), loads, state::now_epoch());
}

pub fn for_session(id: &str) -> Option<String> {
    for_session_at(&path(), id, state::now_epoch())
}

fn publish_at(path: &Path, loads: &Loads, now: u64) {
    let sessions: HashMap<String, String> = loads
        .sessions
        .iter()
        .filter(|(_, l)| l.is_heavy())
        .map(|(id, l)| (id.clone(), format!("\u{26A0}\u{FE0E} {}", l.text())))
        .collect();
    if sessions.is_empty() {
        let _ = std::fs::remove_file(path);
        return;
    }
    let Ok(json) = serde_json::to_string(&Warnings { at: now, sessions }) else { return };
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    if std::fs::write(&tmp, json).is_ok() && std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

fn for_session_at(path: &Path, id: &str, now: u64) -> Option<String> {
    let mut w: Warnings = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    if now.abs_diff(w.at) > FRESH_SECS {
        return None;
    }
    w.sessions.remove(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::load::Load;

    #[test]
    fn only_fresh_heavy_sessions_are_handed_over() {
        let dir = std::env::temp_dir().join(format!("tachi-noti-warning-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("w.json");
        let load = |gb: u64| Load { mem: gb << 30, cpu_pct: Some(134.0) };
        let loads = |gb| Loads { sessions: [("big".into(), load(gb)), ("small".into(), load(1))].into(), ..Default::default() };

        assert_eq!(for_session_at(&p, "big", 100), None, "no file yet");
        publish_at(&p, &loads(4), 100);
        assert_eq!(for_session_at(&p, "big", 110).as_deref(), Some("\u{26A0}\u{FE0E} 4.0 GB \u{B7} 134%"));
        assert_eq!(for_session_at(&p, "small", 110), None);
        assert_eq!(for_session_at(&p, "big", 131), None, "the bar stopped sampling");
        publish_at(&p, &loads(1), 140);
        assert!(!p.exists(), "nothing heavy leaves nothing behind");
        let _ = std::fs::remove_dir(&dir);
    }
}
