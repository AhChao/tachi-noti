//! Pure model layer for the tachi-bar menu: turns session state files into a
//! renderable snapshot. No AppKit / Win32 here so it stays unit-testable and
//! shared by both front ends.

pub mod menu;

use crate::platform;
use crate::state::{SessionState, Status, WaitKind, format_duration};
use std::time::Duration;

/// Sessions silent this long disappear from the menu (died without SessionEnd).
pub const HIDE_AFTER_SECS: u64 = 12 * 3600;

/// A genuinely running task heartbeats via PostToolUse at least every minute;
/// a "running" session silent this long was killed mid-task — show it idle.
pub const RUNNING_STALE_SECS: u64 = 30 * 60;

pub struct Snapshot {
    pub groups: Vec<Group>,
    pub running: usize,
    pub waiting: usize,
    pub idle: usize,
}

pub struct Group {
    /// repo root (fallback cwd) the sessions were grouped by.
    pub key: String,
    pub header: String,
    pub rows: Vec<Row>,
}

pub struct Row {
    pub session_id: String,
    pub status: Status,
    pub label: String,
    /// Full waiting detail for hover (label only carries a truncated hint).
    pub tooltip: Option<String>,
    pub bundle_id: Option<String>,
    pub open_path: Option<String>,
    /// The session's own window token, when the platform records one.
    pub window: Option<String>,
    pub enabled: bool,
}

fn status_word(s: &SessionState) -> &'static str {
    match s.status {
        Status::Running => "running",
        Status::Idle => "idle",
        Status::Waiting => match s.waiting.as_ref().map(|w| w.kind) {
            Some(WaitKind::Plan) => "plan ready?",
            Some(WaitKind::Question) => "question?",
            Some(WaitKind::Input) => "input?",
            Some(WaitKind::Permission) => "permission",
            Some(WaitKind::Idle) | None => "waiting",
        },
    }
}

/// Waiting outranks running (it needs the user), idle last.
fn status_rank(status: Status) -> u8 {
    match status {
        Status::Waiting => 0,
        Status::Running => 1,
        Status::Idle => 2,
    }
}

pub fn build_snapshot(states: Vec<SessionState>, now: u64) -> Snapshot {
    let mut live: Vec<SessionState> = states
        .into_iter()
        .filter(|s| now.saturating_sub(s.last_event_at) <= HIDE_AFTER_SECS)
        .map(|mut s| {
            // A session parked on background work (a long background build)
            // can be silent for an hour and still be working; with a recorded
            // pid, a dead one is reaped by pid instead.
            let parked = s.background && s.pid.is_some();
            if s.status == Status::Running && !parked && now.saturating_sub(s.last_event_at) > RUNNING_STALE_SECS {
                s.status = Status::Idle;
                s.status_since = s.last_event_at;
                s.task_started_at = None;
            }
            s
        })
        .collect();
    live.sort_by_key(|s| std::cmp::Reverse(s.last_event_at));

    let running = live.iter().filter(|s| s.status == Status::Running).count();
    let waiting = live.iter().filter(|s| s.status == Status::Waiting).count();
    let idle = live.iter().filter(|s| s.status == Status::Idle).count();

    // Group by repo root (fallback cwd), preserving most-recent-first group order.
    let mut groups: Vec<(String, String, Vec<SessionState>)> = Vec::new(); // (key, header, members)
    for s in live {
        let key = s.repo_root.clone().unwrap_or_else(|| s.cwd.clone());
        let header = match &s.branch {
            Some(b) => format!("{} @ {b}", s.repo_name),
            None => s.repo_name.clone(),
        };
        match groups.iter_mut().find(|(k, _, _)| *k == key) {
            Some((_, _, members)) => members.push(s),
            None => groups.push((key, header, vec![s])),
        }
    }

    let groups = groups
        .into_iter()
        .map(|(key, header, mut members)| {
            members.sort_by_key(|s| (status_rank(s.status), std::cmp::Reverse(s.last_event_at)));
            let rows = members.iter().map(|s| build_row(s, &key, now)).collect();
            Group { key, header, rows }
        })
        .collect();

    Snapshot { groups, running, waiting, idle }
}

pub fn build_row(s: &SessionState, group_key: &str, now: u64) -> Row {
    let anchor = match s.status {
        Status::Running => s.task_started_at.unwrap_or(s.status_since),
        _ => s.status_since,
    };
    let elapsed = format_duration(Duration::from_secs(now.saturating_sub(anchor)));
    let id6: String = s.session_id.chars().take(6).collect();
    let mut label = format!("{} {elapsed} \u{00B7} {id6}", status_word(s));
    if s.cwd != *group_key {
        label.push_str(&format!(" \u{00B7} {}", platform::path_basename(&s.cwd)));
    }
    let waiting_detail = s.waiting.as_ref().and_then(|w| w.detail.clone());
    // A permission wait names the exact command — surface a hint inline.
    if s.waiting.as_ref().map(|w| w.kind) == Some(WaitKind::Permission) {
        if let Some(d) = &waiting_detail {
            let hint: String = d.chars().take(24).collect();
            label.push_str(&format!(" \u{00B7} {hint}{}", if d.chars().count() > 24 { "\u{2026}" } else { "" }));
        }
    }
    let open_path = s
        .bundle_id
        .as_deref()
        .filter(|b| platform::host::window_per_folder(b))
        .map(|_| group_key.to_string());
    Row {
        session_id: s.session_id.clone(),
        status: s.status,
        label,
        tooltip: waiting_detail,
        bundle_id: s.bundle_id.clone(),
        open_path,
        window: s.window.clone(),
        enabled: s.bundle_id.is_some(),
    }
}

/// Title segments next to the dog icon, ordered by urgency: waiting (needs
/// you), running, idle (free capacity — visible so spare sessions register at
/// a glance). Empty = no sessions, the dog stands alone.
pub fn title_segments(s: &Snapshot) -> Vec<(usize, Status)> {
    let mut parts = Vec::new();
    if s.waiting > 0 {
        parts.push((s.waiting, Status::Waiting));
    }
    if s.running > 0 {
        parts.push((s.running, Status::Running));
    }
    if s.idle > 0 {
        parts.push((s.idle, Status::Idle));
    }
    parts
}

/// Menu lines for the Usage section, from the statusLine-captured snapshot.
pub fn usage_lines(u: &crate::usage::Usage, now: u64) -> Vec<String> {
    let line = |label: &str, w: crate::usage::Window| {
        let reset = if w.resets_at > now {
            format!("resets in {}", until(now, w.resets_at))
        } else {
            // The window boundary already passed and nothing fresher arrived.
            "stale".to_string()
        };
        format!("{label}{:>3.0}% \u{00B7} {reset}", w.used_percentage)
    };
    let mut lines = Vec::new();
    if let Some(w) = u.five_hour {
        lines.push(line("5h window   ", w));
    }
    if let Some(w) = u.seven_day {
        lines.push(line("Week         ", w));
    }
    if !lines.is_empty() {
        lines.push(format!("updated {}", crate::history::rel_time(now, u.updated_at)));
    }
    lines
}

fn until(now: u64, ts: u64) -> String {
    let Some(d) = ts.checked_sub(now).filter(|d| *d > 0) else { return "now".into() };
    if d < 3600 {
        format!("{}m", d / 60)
    } else if d < 24 * 3600 {
        format!("{}h{:02}m", d / 3600, (d % 3600) / 60)
    } else {
        format!("{}d{}h", d / (24 * 3600), (d % (24 * 3600)) / 3600)
    }
}

/// True when any usage window is at or above the warning threshold (0 = off).
pub fn usage_alert(u: &crate::usage::Usage, threshold_pct: u8) -> bool {
    if threshold_pct == 0 {
        return false;
    }
    [u.five_hour, u.seven_day]
        .iter()
        .flatten()
        .any(|w| w.used_percentage >= threshold_pct as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, root: &str, status: Status, last_event_at: u64) -> SessionState {
        SessionState {
            version: 1,
            session_id: id.into(),
            agent: crate::agent::AgentId::Claude,
            repo_name: platform::path_basename(root).into(),
            repo_root: Some(root.into()),
            branch: Some("main".into()),
            bundle_id: Some(platform::host::SAMPLE_WINDOW_PER_FOLDER_HOST.into()),
            cwd: root.into(),
            status,
            status_since: last_event_at.saturating_sub(60),
            task_started_at: if status == Status::Running { Some(last_event_at.saturating_sub(200)) } else { None },
            last_event_at,
            waiting: None,
            pid: None,
            window: None,
            background: false,
        }
    }

    #[test]
    fn groups_by_repo_root_most_recent_first() {
        let snap = build_snapshot(
            vec![
                session("aaa111", "/r/alpha", Status::Idle, 100),
                session("bbb222", "/r/beta", Status::Running, 300),
                session("ccc333", "/r/alpha", Status::Waiting, 200),
            ],
            400,
        );
        assert_eq!(snap.groups.len(), 2);
        assert_eq!(snap.groups[0].header, "beta @ main");
        assert_eq!(snap.groups[0].key, "/r/beta");
        assert_eq!(snap.groups[1].key, "/r/alpha");
        assert_eq!(snap.groups[1].rows[0].session_id, "ccc333");
        assert_eq!(snap.groups[1].rows[1].session_id, "aaa111");
        assert_eq!(snap.groups[1].header, "alpha @ main");
        assert_eq!(snap.groups[1].rows.len(), 2);
        // Waiting outranks idle within the group.
        assert!(snap.groups[1].rows[0].label.starts_with("waiting"));
        assert_eq!(snap.running, 1);
        assert_eq!(snap.waiting, 1);
    }

    #[test]
    fn hides_stale_sessions() {
        let now = HIDE_AFTER_SECS + 1000;
        let snap = build_snapshot(
            vec![session("old", "/r/old", Status::Running, 1), session("new", "/r/new", Status::Idle, now - 10)],
            now,
        );
        assert_eq!(snap.groups.len(), 1);
        assert_eq!(snap.groups[0].header, "new @ main");
        assert_eq!(snap.running, 0, "stale sessions don't count");
    }

    #[test]
    fn row_label_and_click_target() {
        let mut s = session("abcdef123", "/r/proj", Status::Running, 1000);
        s.cwd = "/r/proj/sub".into();
        let snap = build_snapshot(vec![s], 1100);
        let row = &snap.groups[0].rows[0];
        assert_eq!(row.label, "running 5m00s \u{00B7} abcdef \u{00B7} sub");
        assert_eq!(row.open_path.as_deref(), Some("/r/proj"), "click opens repo root, not cwd");
        assert!(row.enabled);
    }

    #[test]
    fn non_vscode_bundle_gets_no_path() {
        let mut s = session("x", "/r/p", Status::Idle, 100);
        s.bundle_id = Some("com.apple.Terminal".into());
        let snap = build_snapshot(vec![s], 200);
        assert_eq!(snap.groups[0].rows[0].open_path, None);
        assert!(snap.groups[0].rows[0].enabled);
    }

    #[test]
    fn unknown_bundle_disables_row() {
        let mut s = session("x", "/r/p", Status::Idle, 100);
        s.bundle_id = None;
        let snap = build_snapshot(vec![s], 200);
        assert!(!snap.groups[0].rows[0].enabled);
    }

    #[test]
    fn waiting_rows_show_semantics() {
        use crate::state::{WaitKind, WaitingInfo};
        let mut s = session("abcdef", "/r/p", Status::Waiting, 100);
        s.waiting = Some(WaitingInfo::new(WaitKind::Plan, Some("plan ready — approve?".into())));
        let snap = build_snapshot(vec![s.clone()], 160);
        let row = &snap.groups[0].rows[0];
        assert!(row.label.starts_with("plan ready? 2m00s"), "label was: {}", row.label);
        assert_eq!(row.tooltip.as_deref(), Some("plan ready — approve?"));

        s.waiting = Some(WaitingInfo::new(WaitKind::Permission, Some("cargo install --path . --features bar".into())));
        let snap = build_snapshot(vec![s.clone()], 160);
        let row = &snap.groups[0].rows[0];
        assert!(row.label.starts_with("permission"), "label was: {}", row.label);
        assert!(row.label.contains("cargo install --path . -\u{2026}"), "inline hint truncated: {}", row.label);

        s.waiting = Some(WaitingInfo::new(WaitKind::Question, None));
        let snap = build_snapshot(vec![s.clone()], 160);
        assert!(snap.groups[0].rows[0].label.starts_with("question?"));

        s.waiting = Some(WaitingInfo::new(WaitKind::Input, Some("github: sign in".into())));
        let snap = build_snapshot(vec![s], 160);
        assert!(snap.groups[0].rows[0].label.starts_with("input?"));
    }

    #[test]
    fn usage_lines_and_alert() {
        use crate::usage::{Usage, Window};
        let u = Usage {
            five_hour: Some(Window { used_percentage: 37.4, resets_at: 10_000 }),
            seven_day: Some(Window { used_percentage: 81.0, resets_at: 200_000 }),
            updated_at: 1_000,
            writers: Default::default(),
        };
        let lines = usage_lines(&u, 1_180);
        assert_eq!(lines.len(), 3);
        assert!(lines[0].contains("37%") && lines[0].contains("resets in 2h27m"), "{}", lines[0]);
        assert!(lines[1].contains("81%") && lines[1].contains("resets in 2d7h"), "{}", lines[1]);
        assert!(lines[2].starts_with("updated 3m ago"), "{}", lines[2]);
        assert!(usage_alert(&u, 80), "81% crosses the 80 threshold");
        assert!(!usage_alert(&u, 90));
        assert!(!usage_alert(&u, 0), "0 disables");
        let empty = Usage::default();
        assert!(usage_lines(&empty, 0).is_empty());
        assert!(!usage_alert(&empty, 80));
    }

    #[test]
    fn title_summarizes() {
        let mk = |w, r, i| Snapshot { groups: vec![], running: r, waiting: w, idle: i };
        assert!(title_segments(&mk(0, 0, 0)).is_empty(), "no sessions: dog stands alone");
        assert_eq!(title_segments(&mk(0, 0, 3)), vec![(3, Status::Idle)]);
        assert_eq!(
            title_segments(&mk(0, 2, 5)),
            vec![(2, Status::Running), (5, Status::Idle)],
            "idle always visible — it's usable capacity"
        );
        assert_eq!(title_segments(&mk(1, 0, 0)), vec![(1, Status::Waiting)]);
        assert_eq!(
            title_segments(&mk(1, 2, 4)),
            vec![(1, Status::Waiting), (2, Status::Running), (4, Status::Idle)],
            "waiting leads — it needs the user"
        );
    }

    #[test]
    fn multiple_sessions_same_repo_all_counted() {
        let snap = build_snapshot(
            vec![
                session("aaa", "/r/proj", Status::Running, 300),
                session("bbb", "/r/proj", Status::Running, 200),
                session("ccc", "/r/proj", Status::Waiting, 100),
            ],
            400,
        );
        assert_eq!(snap.groups.len(), 1, "one group for the repo");
        assert_eq!(snap.groups[0].rows.len(), 3, "every session gets a row");
        assert_eq!(snap.running, 2);
        assert_eq!(snap.waiting, 1);
        assert_eq!(title_segments(&snap), vec![(1, Status::Waiting), (2, Status::Running)]);
    }

    #[test]
    fn stale_running_demotes_to_idle() {
        let now = 100_000;
        let snap = build_snapshot(
            vec![
                session("dead", "/r/p", Status::Running, now - RUNNING_STALE_SECS - 10),
                session("live", "/r/p", Status::Running, now - 30),
            ],
            now,
        );
        assert_eq!(snap.running, 1, "killed-mid-task session no longer counts as running");
        assert_eq!(snap.idle, 1);
        let labels: Vec<&str> = snap.groups[0].rows.iter().map(|r| r.label.split(' ').next().unwrap()).collect();
        assert!(labels.contains(&"idle"));
    }

    #[test]
    fn quiet_session_parked_on_background_work_stays_running() {
        let now = 100_000;
        let mut s = session("bg", "/r/p", Status::Running, now - RUNNING_STALE_SECS - 600);
        s.background = true;
        s.pid = Some(4242);
        let snap = build_snapshot(vec![s.clone()], now);
        assert_eq!(snap.running, 1, "a 40-minute background build is still work");
        // Without a pid nothing else would ever reap it: demote as before.
        s.pid = None;
        assert_eq!(build_snapshot(vec![s], now).running, 0);
    }
}
