//! CPU / memory load per session: which session (or which other program) is
//! eating the machine. The OS only supplies raw per-process counters
//! (`platform::procload`); attribution, rates and wording are shared here.
//!
//! A session's load is its agent process plus everything started under it —
//! builds, tests and dev servers are what actually grow. A process that
//! outlives its shell loses its place in the tree, so it is recognised by the
//! owner seen in an earlier sample, or by the session id in its environment
//! where the OS lets us read that.
//!
//! Only the user's own processes are visible without elevated rights; system
//! ones (WindowServer, kernel_task) never appear here.

pub mod warning;

use crate::agent::AgentId;
use crate::bar::Row;
use crate::platform::{proc, procload};
use crate::state::SessionState;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// Claude Code sets this for every command it runs.
pub const SESSION_ENV: &str = "CLAUDE_CODE_SESSION_ID";

const SAMPLE_EVERY: Duration = Duration::from_secs(10);
/// CPU is a rate, so the first reading needs a second sample soon after.
const FIRST_INTERVAL: Duration = Duration::from_secs(2);
const TOP_COUNT: usize = 5;
const MAX_NAME_CHARS: usize = 36;

const MB: u64 = 1024 * 1024;
/// A session at or above either limit gets a warning mark.
const HEAVY_MEM: u64 = 1536 * MB;
const HEAVY_CPU_PCT: f64 = 200.0;
/// Below this a session row leaves CPU out: idle noise only adds clutter.
const ROW_CPU_PCT: f64 = 10.0;

/// Raw counters of one process, as `platform::procload::list` returns them.
#[derive(Clone, Copy, Debug)]
pub struct ProcSample {
    pub pid: u32,
    pub ppid: u32,
    /// Creation time in an OS-specific unit; only compared with each other.
    pub start: u64,
    /// CPU time used since the process started.
    pub cpu_ns: u64,
    /// macOS: physical footprint. Windows: private bytes. Both include memory
    /// that was compressed or paged out, which resident size leaves out.
    pub mem: u64,
}

/// Pids are reused; pid + creation time names one process.
type ProcKey = (u32, u64);

impl ProcSample {
    fn key(&self) -> ProcKey {
        (self.pid, self.start)
    }
}

/// What a process outside every session's tree says about where it came from.
#[derive(Clone, Debug, PartialEq)]
enum Origin {
    /// An app such as Docker or an IDE. A session may have launched it, but it
    /// serves the whole machine, so neither it nor what runs in it is charged
    /// to that session.
    App,
    /// Session id from its environment.
    Session(String),
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Load {
    pub mem: u64,
    /// 100 = one full core. None until two samples exist.
    pub cpu_pct: Option<f64>,
}

impl Load {
    fn is_heavy(&self) -> bool {
        self.mem >= HEAVY_MEM || self.cpu_pct.is_some_and(|c| c >= HEAVY_CPU_PCT)
    }

    fn text(&self) -> String {
        match self.cpu_pct {
            Some(c) => format!("{} \u{00B7} {c:.0}%", format_mem(self.mem)),
            None => format_mem(self.mem),
        }
    }
}

#[derive(Clone, Debug)]
pub struct TopProc {
    pub name: String,
    pub load: Load,
    /// Session id it belongs to; may be a session that already ended.
    pub owner: Option<String>,
}

/// Latest computed load, ready for the menu. Empty = nothing sampled yet.
#[derive(Clone, Debug, Default)]
pub struct Loads {
    pub sessions: HashMap<String, Load>,
    pub top_mem: Vec<TopProc>,
    pub top_cpu: Vec<TopProc>,
}

impl Loads {
    /// Append the session's load to its menu row.
    pub fn decorate(&self, row: &mut Row) {
        let Some(load) = self.sessions.get(&row.session_id) else { return };
        let shown = Load { cpu_pct: load.cpu_pct.filter(|c| *c >= ROW_CPU_PCT), ..*load };
        row.label.push_str(&format!(" \u{00B7} {}", shown.text()));
        if load.is_heavy() {
            row.label.push_str(" \u{26A0}\u{FE0E}");
        }
    }
}

/// One menu line: what it is, how much it uses, and whose it is when a
/// session owns it.
pub fn top_line(p: &TopProc, states: &[SessionState]) -> String {
    let mut line = format!("{} \u{00B7} {}", p.name, p.load.text());
    if let Some(id) = &p.owner {
        let id6: String = id.chars().take(6).collect();
        line.push_str(&match states.iter().find(|s| s.session_id == *id) {
            Some(s) => format!(" \u{00B7} {} {id6}", s.repo_name),
            None => format!(" \u{00B7} ended session {id6}"),
        });
    }
    line
}

fn format_mem(bytes: u64) -> String {
    if bytes >= 1024 * MB {
        format!("{:.1} GB", bytes as f64 / (1024 * MB) as f64)
    } else {
        format!("{} MB", bytes / MB)
    }
}

/// Keeps what has to survive between samples. Call `tick` from the bar's
/// heartbeat; it only touches the process table when a sample is due.
#[derive(Default)]
pub struct Sampler {
    last: Option<(Instant, HashMap<ProcKey, u64>)>,
    has_rates: bool,
    /// Last known owner of each process still running.
    owners: HashMap<ProcKey, String>,
    /// What each process says about itself, so each is asked only once.
    origins: HashMap<ProcKey, Origin>,
    loads: Loads,
}

impl Sampler {
    pub fn loads(&self) -> &Loads {
        &self.loads
    }

    pub fn tick(&mut self, states: &[SessionState]) {
        let every = if self.has_rates { SAMPLE_EVERY } else { FIRST_INTERVAL };
        if self.last.as_ref().is_some_and(|(at, _)| at.elapsed() < every) {
            return;
        }
        self.sample(&procload::list(), states, Instant::now(), origin, process_name);
        warning::publish(&self.loads);
    }

    fn sample(
        &mut self,
        procs: &[ProcSample],
        states: &[SessionState],
        now: Instant,
        origin: impl Fn(u32) -> Origin,
        name: impl Fn(u32) -> String,
    ) {
        let owners = self.attribute(procs, states, origin);

        let elapsed_ns = self.last.as_ref().map(|(at, _)| now.duration_since(*at).as_nanos() as f64).filter(|n| *n > 0.0);
        let measured: Vec<(ProcSample, Load)> = procs
            .iter()
            .map(|p| {
                let cpu_pct = elapsed_ns.map(|ns| {
                    // Unseen before = started since the last sample, so all
                    // of its CPU time falls inside the interval.
                    let before = self.last.as_ref().and_then(|(_, m)| m.get(&p.key())).copied().unwrap_or(0);
                    p.cpu_ns.saturating_sub(before) as f64 / ns * 100.0
                });
                (*p, Load { mem: p.mem, cpu_pct })
            })
            .collect();

        let mut sessions: HashMap<String, Load> = HashMap::new();
        for (p, load) in &measured {
            let Some(id) = owners.get(&p.key()) else { continue };
            let sum = sessions.entry(id.clone()).or_default();
            sum.mem += load.mem;
            sum.cpu_pct = load.cpu_pct.map(|c| c + sum.cpu_pct.unwrap_or(0.0));
        }

        let top = |mut ranked: Vec<&(ProcSample, Load)>| -> Vec<TopProc> {
            ranked.truncate(TOP_COUNT);
            ranked
                .into_iter()
                .map(|(p, load)| TopProc { name: name(p.pid), load: *load, owner: owners.get(&p.key()).cloned() })
                .collect()
        };
        let mut by_mem: Vec<_> = measured.iter().collect();
        by_mem.sort_by_key(|(_, l)| std::cmp::Reverse(l.mem));
        // Under 1% is idle noise, not a culprit.
        let mut by_cpu: Vec<_> = measured.iter().filter(|(_, l)| l.cpu_pct.is_some_and(|c| c >= 1.0)).collect();
        by_cpu.sort_by(|(_, a), (_, b)| b.cpu_pct.unwrap_or(0.0).total_cmp(&a.cpu_pct.unwrap_or(0.0)));

        self.loads = Loads { sessions, top_mem: top(by_mem), top_cpu: top(by_cpu) };
        self.has_rates = elapsed_ns.is_some();
        self.owners = owners;
        self.last = Some((now, procs.iter().map(|p| (p.key(), p.cpu_ns)).collect()));
    }

    /// Owner of every process that has one. The nearest session process above
    /// it wins, then the owner it (or an ancestor) had before, then the
    /// session id in its (or an ancestor's) environment. The last two stop at
    /// an app (see `Origin::App`).
    fn attribute(
        &mut self,
        procs: &[ProcSample],
        states: &[SessionState],
        origin: impl Fn(u32) -> Origin,
    ) -> HashMap<ProcKey, String> {
        // `/clear` can briefly leave two sessions on one pid: newest wins.
        let mut by_age: Vec<&SessionState> = states.iter().collect();
        by_age.sort_by_key(|s| s.last_event_at);
        let anchors: HashMap<u32, &str> =
            by_age.iter().filter_map(|s| s.pid.map(|pid| (pid, s.session_id.as_str()))).collect();
        let by_pid: HashMap<u32, &ProcSample> = procs.iter().map(|p| (p.pid, p)).collect();

        let alive: HashSet<ProcKey> = procs.iter().map(ProcSample::key).collect();
        self.origins.retain(|k, _| alive.contains(k));

        let mut owners = HashMap::new();
        for p in procs {
            let chain = lineage(p, &by_pid);
            let owner = chain
                .iter()
                .find_map(|a| anchors.get(&a.pid).map(|id| id.to_string()))
                .or_else(|| {
                    let origins: Vec<(ProcKey, Origin)> = chain
                        .iter()
                        .map(|a| (a.key(), self.origins.entry(a.key()).or_insert_with(|| origin(a.pid)).clone()))
                        .take_while(|(_, o)| *o != Origin::App)
                        .collect();
                    origins.iter().find_map(|(k, _)| self.owners.get(k).cloned()).or_else(|| {
                        origins.into_iter().find_map(|(_, o)| match o {
                            Origin::Session(id) => Some(id),
                            _ => None,
                        })
                    })
                });
            if let Some(id) = owner {
                owners.insert(p.key(), id);
            }
        }
        owners
    }
}

/// `p` and its ancestors, nearest first. Windows keeps a dead parent's pid,
/// which may since name an unrelated newer process: a parent younger than its
/// child ends the walk.
fn lineage<'a>(p: &'a ProcSample, by_pid: &HashMap<u32, &'a ProcSample>) -> Vec<&'a ProcSample> {
    let mut chain = vec![p];
    let mut cur = p;
    while let Some(&parent) = by_pid.get(&cur.ppid) {
        if parent.start > cur.start || chain.iter().any(|c| c.pid == parent.pid) {
            break;
        }
        chain.push(parent);
        cur = parent;
    }
    chain
}

fn origin(pid: u32) -> Origin {
    if proc::exe_path(pid).is_some_and(|exe| procload::is_shared_app(&exe)) {
        return Origin::App;
    }
    procload::env_session_id(pid).map_or(Origin::Unknown, Origin::Session)
}

/// Display name: the agent's own name for an agent (its binary may be named
/// after a version), else the executable, plus the script for interpreters.
fn process_name(pid: u32) -> String {
    let Some(exe) = proc::exe_path(pid) else { return format!("pid {pid}") };
    for agent in [AgentId::Claude, AgentId::Codex, AgentId::Antigravity] {
        if agent.matches_host(&exe) {
            return agent.as_str().into();
        }
    }
    let file = exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let base = file.strip_suffix(".exe").unwrap_or(&file).to_string();
    let full = match procload::script_name(pid) {
        Some(script) if is_interpreter(&base) => format!("{base} {script}"),
        _ => base,
    };
    shorten(&full)
}

fn is_interpreter(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["node", "bun", "deno", "ruby"].contains(&n.as_str()) || n.starts_with("python")
}

fn shorten(name: &str) -> String {
    if name.chars().count() <= MAX_NAME_CHARS {
        return name.into();
    }
    let head: String = name.chars().take(MAX_NAME_CHARS - 1).collect();
    format!("{head}\u{2026}")
}

#[cfg(test)]
#[path = "load/tests.rs"]
mod tests;
