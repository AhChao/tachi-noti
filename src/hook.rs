use crate::{config, focus, gitinfo, history, notify, settings, state, transcript};
use notify::Notice;
use serde::Deserialize;
use std::io::Read;
use std::path::{Path, PathBuf};

mod turn;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Deserialize, Default)]
pub struct HookInput {
    pub session_id: Option<String>,
    pub transcript_path: Option<String>,
    pub cwd: Option<String>,
    pub hook_event_name: Option<String>,
    pub notification_type: Option<String>,
    pub message: Option<String>,
    pub source: Option<String>,
    pub reason: Option<String>,
    pub tool_name: Option<String>,
    pub tool_input: Option<serde_json::Value>,
    pub permission_mode: Option<String>,
    /// In-flight background tasks (subagents / background bash) reported by the
    /// Stop hook. Absent on Claude Code versions that don't emit it (→ None).
    #[serde(default)]
    pub background_tasks: Option<Vec<BackgroundTask>>,
    /// Set when the hook fired inside a subagent or in-process teammate;
    /// absent in the main conversation.
    #[serde(default)]
    pub agent_id: Option<String>,
    /// PostToolUseFailure: the tool failed because the turn was interrupted
    /// (the Interrupt event covers that case).
    #[serde(default)]
    pub is_interrupt: Option<bool>,
    /// StopFailure: rate_limit, server_error, max_output_tokens, ...
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub last_assistant_message: Option<String>,
    /// Elicitation: the MCP server asking.
    #[serde(default)]
    pub mcp_server_name: Option<String>,
}

impl HookInput {
    /// The agent this hook fired in (see state::WaitingInfo::owner).
    pub fn owner(&self) -> String {
        self.agent_id.clone().unwrap_or_else(|| state::MAIN_AGENT.to_string())
    }
}

/// One entry of the Stop hook's `background_tasks` array. Only `status` is
/// needed (the rest — id/type/description/agent_type — is ignored).
#[derive(Deserialize, Default)]
pub struct BackgroundTask {
    #[serde(default)]
    pub status: Option<String>,
}

pub fn run() -> Result<()> {
    let mut raw = String::new();
    std::io::stdin().read_to_string(&mut raw)?;
    let input: HookInput = serde_json::from_str(&raw).unwrap_or_default();
    let Some(event) = input.hook_event_name.as_deref() else { return Ok(()) };
    // PreToolUse fires before every tool and blocks it until we return: for
    // anything but AskUserQuestion, bail out on the cheap state read unless the
    // session is idle (or unknown) — the only case where it carries news.
    if event == "PreToolUse" && input.tool_name.as_deref() != Some("AskUserQuestion") {
        let id = input.session_id.as_deref().unwrap_or("unknown");
        if state::load(id).is_some_and(|s| s.status != state::Status::Idle) {
            return Ok(());
        }
    }
    let cfg = config::load();
    let ctx = build_ctx(&input, matches!(event, "UserPromptSubmit" | "SessionStart"));

    match event {
        "SessionStart" => {
            transition(&ctx, state::Event::SessionStart { source: input.source.as_deref() });
            state::cleanup_stale();
            Ok(())
        }
        "UserPromptSubmit" => {
            transition(&ctx, state::Event::PromptSubmit);
            Ok(())
        }
        "Stop" => on_stop(&input, &cfg, &ctx),
        "Notification" => on_notification(&input, &cfg, &ctx),
        "PermissionRequest" => on_permission_request(&input, &cfg, &ctx),
        "PreToolUse" => on_pre_tool_use(&input, &cfg, &ctx),
        // A failed or denied call is over just like a successful one: the
        // dialog that preceded it is answered. An interrupt-caused failure is
        // left to the Interrupt event, which ends the turn.
        "PostToolUseFailure" if input.is_interrupt == Some(true) => Ok(()),
        "PostToolUse" | "PostToolUseFailure" | "PermissionDenied" => {
            let owner = input.owner();
            transition(&ctx, state::Event::PostToolUse { tool_name: input.tool_name.as_deref(), owner: Some(&owner) });
            Ok(())
        }
        "Interrupt" => turn::on_interrupt(&input, &ctx),
        "StopFailure" => turn::on_stop_failure(&input, &cfg, &ctx),
        "Elicitation" => turn::on_elicitation(&input, &cfg, &ctx),
        "ElicitationResult" => {
            transition(&ctx, state::Event::InputAnswered);
            Ok(())
        }
        "SessionEnd" => {
            state::remove(&ctx.session_id);
            Ok(())
        }
        _ => Ok(()),
    }
}

/// `interactive` = the user just acted in the session's window (prompt
/// submitted / session started), so the frontmost window is captured as the
/// session's window token.
fn build_ctx(input: &HookInput, interactive: bool) -> state::Ctx {
    let cwd = input
        .cwd
        .as_ref()
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    // Group by the project the session was opened in, not the current cwd:
    // a `cd` in Bash moves the cwd into another repo for the rest of the
    // session, which filed it under the wrong repo and focused the wrong
    // window on click. cwd is kept for the row's subfolder hint.
    let project = project_dir(std::env::var_os("CLAUDE_PROJECT_DIR").map(PathBuf::from), &cwd);
    let repo = gitinfo::detect(&project);
    // This entry point is the Claude rich-hook adapter: the agent identity is
    // known from the fact that a Claude hook invoked us.
    let agent = crate::agent::AgentId::Claude;
    let session_id = input.session_id.clone().unwrap_or_else(|| "unknown".into());
    let bundle_id = focus::session_bundle_id();
    let window = state::window_for(&session_id, bundle_id.as_deref(), interactive);
    state::Ctx {
        session_id,
        agent,
        repo_name: repo.name,
        repo_root: repo.toplevel.map(|p| p.to_string_lossy().into_owned()),
        branch: repo.branch,
        bundle_id,
        cwd: cwd.to_string_lossy().into_owned(),
        pid: focus::agent_ancestor_pid(agent),
        window,
    }
}

/// The session's project root: CLAUDE_PROJECT_DIR (set by Claude Code for
/// hook commands) when it names a directory, else the event's cwd.
fn project_dir(env_project: Option<PathBuf>, cwd: &Path) -> PathBuf {
    env_project.filter(|p| !p.as_os_str().is_empty() && p.is_dir()).unwrap_or_else(|| cwd.to_path_buf())
}

/// One popup per dialog regardless of which event lands first: a session
/// already Waiting within this window was just announced.
const DEDUP_WINDOW_SECS: u64 = 10;

pub(crate) struct Applied {
    pub(crate) transition: state::Transition,
    /// The session was already in a fresh Waiting state before this event.
    was_recently_waiting: bool,
}

pub(crate) fn transition(ctx: &state::Ctx, ev: state::Event) -> Applied {
    let prev = state::load(&ctx.session_id);
    let age = state::file_age_secs(&ctx.session_id);
    let now = state::now_epoch();
    let was_recently_waiting = prev
        .as_ref()
        .map(|p| p.status == state::Status::Waiting && now.saturating_sub(p.last_event_at) <= DEDUP_WINDOW_SECS)
        .unwrap_or(false);
    let t = state::apply_event(prev, ctx, ev, now, age);
    if let Some(s) = &t.save {
        state::save(s);
    }
    Applied { transition: t, was_recently_waiting }
}

/// True when the Stop hook reports a background task (subagent or background
/// bash) still running. Versions without the field deserialize to None → false.
fn background_running(input: &HookInput) -> bool {
    input
        .background_tasks
        .as_deref()
        .map(|ts| ts.iter().any(|t| t.status.as_deref() == Some("running")))
        .unwrap_or(false)
}

fn on_stop(input: &HookInput, cfg: &config::Config, ctx: &state::Ctx) -> Result<()> {
    // Background tasks (subagents / background bash) still running: this Stop is
    // the main turn yielding, not the task finishing. The transition keeps the
    // current status (the dot stays green, not silently Idle) and we log
    // nothing — the real final Stop (background_tasks drained) rings once.
    let bg = background_running(input);
    let t = transition(ctx, state::Event::Stop { background_running: bg });
    if bg {
        return Ok(());
    }
    let duration = t.transition.task_duration;

    if cfg.min_duration_secs > 0 {
        // Only suppress when we positively know the turn was quick.
        if let Some(d) = duration {
            if d.as_secs() < cfg.min_duration_secs {
                return Ok(());
            }
        }
    }
    if cfg.focus_suppression && focus::session_is_frontmost(ctx.window.as_deref()) {
        return Ok(());
    }

    let mut body = input
        .transcript_path
        .as_deref()
        .and_then(|p| transcript::last_assistant_text(Path::new(p)))
        .map(|t| transcript::squash(&t, cfg.max_body_len))
        .unwrap_or_else(|| "Task complete".to_string());
    if let Some(d) = duration {
        body = format!("{body} ({})", state::format_duration(d));
    }

    let notice = build_notice(cfg, ctx, body, &cfg.sounds.stop);
    notify::send(&notify::detect(cfg), &notice)?;
    record_history("stop", ctx, &notice.body);
    Ok(())
}

fn on_notification(input: &HookInput, cfg: &config::Config, ctx: &state::Ctx) -> Result<()> {
    // The installed matcher already filters, but stay defensive in case the
    // hook is registered with a broader matcher.
    let kind = match input.notification_type.as_deref() {
        // worker_permission_prompt = an agent-team worker needs a permission
        // this session's user must grant.
        Some("permission_prompt" | "worker_permission_prompt") | None => {
            // In bypass mode the prompt resolves itself — a popup and a
            // Waiting state would both be false alarms.
            if input.permission_mode.as_deref() == Some("bypassPermissions") {
                return Ok(());
            }
            state::WaitKind::Permission
        }
        // Fallback for the Elicitation hook (an MCP form or URL to open).
        Some("elicitation_dialog" | "elicitation_url_dialog") => state::WaitKind::Input,
        // idle_prompt = the turn already finished and the user just hasn't
        // replied. That's ⚪ free capacity, not 🟡 blocked — turning it yellow
        // (plus a popup) made every finished session scream for attention.
        Some(_) => return Ok(()),
    };
    // Notification may not say which agent asked; an unknown owner lets any
    // tool result end the wait (the Waiting merge keeps a known owner).
    let info = state::WaitingInfo::new(kind, input.message.clone()).owned_by(input.agent_id.clone());
    // State first: suppressing the popup must not suppress the Waiting state.
    // Notification is the legacy fallback source — it must not overwrite the
    // richer PermissionRequest detail, nor re-announce the same dialog.
    let applied = transition(ctx, state::Event::Waiting { info, authoritative: false });
    if applied.was_recently_waiting {
        return Ok(());
    }

    if cfg.focus_suppression && focus::session_is_frontmost(ctx.window.as_deref()) {
        return Ok(());
    }
    let body = input
        .message
        .clone()
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| format!("{} needs your input", ctx.agent.display_name()));
    let body = transcript::squash(&body, cfg.max_body_len);

    let notice = build_notice(cfg, ctx, body, &cfg.sounds.attention);
    notify::send(&notify::detect(cfg), &notice)?;
    record_history("notification", ctx, &notice.body);
    Ok(())
}

/// Primary permission signal: fires only when a dialog actually appears, so
/// auto-allowed tools (allowlist, acceptEdits, auto mode) can never produce a
/// false alert. Also the only voice plan approval has when Notification stays
/// silent for it.
fn on_permission_request(input: &HookInput, cfg: &config::Config, ctx: &state::Ctx) -> Result<()> {
    let info = permission_wait_info(input).owned_by(Some(input.owner()));
    let kind = info.kind;
    let detail = info.detail.clone();
    let applied = transition(ctx, state::Event::Waiting { info, authoritative: true });
    if applied.was_recently_waiting {
        return Ok(()); // the fallback Notification already announced this dialog
    }

    if cfg.focus_suppression && focus::session_is_frontmost(ctx.window.as_deref()) {
        return Ok(());
    }
    let body = match kind {
        state::WaitKind::Plan => "Plan ready — waiting for your approval".to_string(),
        _ => detail
            .map(|d| format!("Permission: {d}"))
            .unwrap_or_else(|| format!("{} needs your permission", ctx.agent.display_name())),
    };
    let body = transcript::squash(&body, cfg.max_body_len);
    let notice = build_notice(cfg, ctx, body, &cfg.sounds.attention);
    notify::send(&notify::detect(cfg), &notice)?;
    record_history("permission", ctx, &notice.body);
    Ok(())
}

/// PermissionRequest carries structured tool info — summarize what approval
/// is being asked for. ExitPlanMode's dialog is the plan-approval prompt.
fn permission_wait_info(input: &HookInput) -> state::WaitingInfo {
    if input.tool_name.as_deref() == Some("ExitPlanMode") {
        return state::WaitingInfo::new(state::WaitKind::Plan, Some("plan ready — approve?".into()));
    }
    let detail = match (input.tool_name.as_deref(), &input.tool_input) {
        (Some("Bash"), Some(v)) => v["command"].as_str().map(|c| transcript::squash(c, 80)),
        (Some(t), Some(v)) => v["file_path"]
            .as_str()
            .map(|p| format!("{t}: {}", p.rsplit('/').next().unwrap_or(p)))
            .or_else(|| Some(t.to_string())),
        (Some(t), None) => Some(t.to_string()),
        _ => None,
    };
    state::WaitingInfo::new(state::WaitKind::Permission, detail)
}

/// AskUserQuestion never fires a Notification (the session waits silently),
/// so this is both the state transition and the missing popup.
fn on_pre_tool_use(input: &HookInput, cfg: &config::Config, ctx: &state::Ctx) -> Result<()> {
    if input.tool_name.as_deref() != Some("AskUserQuestion") {
        // Any other tool: a turn is in flight. Catching it here, before the
        // tool runs, matters when that first tool is a long build.
        transition(ctx, state::Event::ToolStart);
        return Ok(());
    }
    let question = input
        .tool_input
        .as_ref()
        .and_then(|v| v["questions"][0]["question"].as_str())
        .map(str::to_string);
    let info = state::WaitingInfo::new(state::WaitKind::Question, question.clone()).owned_by(Some(input.owner()));
    let applied = transition(ctx, state::Event::Waiting { info, authoritative: true });
    if applied.was_recently_waiting {
        return Ok(());
    }

    if cfg.focus_suppression && focus::session_is_frontmost(ctx.window.as_deref()) {
        return Ok(());
    }
    let body = question.unwrap_or_else(|| format!("{} has a question for you", ctx.agent.display_name()));
    let body = transcript::squash(&body, cfg.max_body_len);
    let notice = build_notice(cfg, ctx, body, &cfg.sounds.attention);
    notify::send(&notify::detect(cfg), &notice)?;
    record_history("question", ctx, &notice.body);
    Ok(())
}

pub(crate) fn record_history(event: &str, ctx: &state::Ctx, body: &str) {
    history::append(&history::Entry {
        ts: state::now_epoch(),
        event: event.to_string(),
        repo: ctx.repo_name.clone(),
        branch: ctx.branch.clone(),
        body: body.to_string(),
        session_id: Some(ctx.session_id.clone()),
    });
}

pub(crate) fn build_notice(cfg: &config::Config, ctx: &state::Ctx, body: String, sound: &str) -> Notice {
    let subtitle = ctx
        .branch
        .as_deref()
        .map(|b| format!("{} @ {b}", ctx.repo_name))
        .unwrap_or_default();
    Notice {
        title: ctx.repo_name.clone(),
        subtitle,
        body,
        sound: if sound.is_empty() { None } else { Some(sound.to_string()) },
        group: ctx.session_id.clone(),
        activate: ctx.bundle_id.clone(),
        window: ctx.window.clone(),
        click_path: Some(ctx.repo_root.clone().unwrap_or_else(|| ctx.cwd.clone())),
        icon: notify::resolve_icon(cfg),
    }
}

pub fn run_test() -> Result<()> {
    let cfg = config::load();
    let backend = notify::detect(&cfg);
    let input = HookInput { session_id: Some("tachi-noti-test".into()), ..Default::default() };
    let ctx = build_ctx(&input, false);
    let notice = build_notice(&cfg, &ctx, "Tachi Noti is working — woof.".into(), &cfg.sounds.stop);

    println!("backend:  {}", backend.name());
    println!("title:    {}", notice.title);
    if !notice.subtitle.is_empty() {
        println!("subtitle: {}", notice.subtitle);
    }
    if let Some(bid) = &notice.activate {
        match &notice.click_path {
            Some(p) => println!("click-to-focus: {bid} → window for {p}"),
            None => println!("click-to-focus: {bid}"),
        }
    }
    if cfg.focus_suppression && focus::session_is_frontmost(ctx.window.as_deref()) {
        println!("note: focus suppression would normally skip this (host app is frontmost); sending anyway for the test.");
    }
    notify::send(&backend, &notice)?;
    println!("notification sent.");
    if let Some(hint) = backend.setup_hint() {
        println!("\n{hint}");
    }
    Ok(())
}

pub fn run_doctor() -> Result<()> {
    let cfg = config::load();
    let backend = notify::detect(&cfg);
    println!("tachi-noti doctor");
    println!("--------------");
    if let Ok(exe) = std::env::current_exe() {
        println!("binary:           {}", exe.display());
    }
    println!("backend:          {}{}", backend.name(), backend.detail());
    for line in crate::platform::register::status() {
        println!("registration:     {line}");
    }
    println!("TERM_PROGRAM:     {}", std::env::var("TERM_PROGRAM").unwrap_or_else(|_| "(unset)".into()));
    if let Ok(bid) = std::env::var("__CFBundleIdentifier") {
        println!("__CFBundleIdent:  {bid}");
    }
    println!("session bundle:   {}", focus::session_bundle_id().unwrap_or_else(|| "(unknown — no click-to-focus / suppression)".into()));
    println!("claude pid:       {}", focus::agent_ancestor_pid(crate::agent::AgentId::Claude).map(|p| p.to_string()).unwrap_or_else(|| "(not under a Claude session — liveness reaping relies on this)".into()));
    println!("frontmost now:    {}", focus::frontmost_bundle_id().unwrap_or_else(|| "(unknown)".into()));
    match config::config_path() {
        Some(p) if p.exists() => println!("config:           {} (loaded)", p.display()),
        Some(p) => println!("config:           {} (missing, using defaults)", p.display()),
        None => println!("config:           (no home dir?)"),
    }
    println!(
        "sounds:           stop={} attention={}  focus_suppression={}  min_duration={}s",
        cfg.sounds.stop, cfg.sounds.attention, cfg.focus_suppression, cfg.min_duration_secs
    );
    // A named sound without a backing file makes macOS play its default
    // sound instead — the classic "why is my sound setting ignored".
    for (which, name) in [("stop", cfg.sounds.stop.as_str()), ("attention", cfg.sounds.attention.as_str())] {
        if !name.is_empty() && name != notify::BARK_SOUND_NAME && crate::platform::sound::preview_path(name).is_none() {
            println!(
                "                  warning: {which} sound \"{name}\" {}",
                crate::platform::sound::MISSING_NOTE
            );
        }
    }
    for (scope, path) in settings::doctor_paths() {
        if path.exists() {
            let events = settings::installed_events(&path);
            if events.is_empty() {
                println!("settings {scope:7}: {} (no tachi-noti hooks)", path.display());
            } else {
                println!("settings {scope:7}: {} [{}]", path.display(), events.join(", "));
                let missing = settings::missing_events(&path);
                if !missing.is_empty() {
                    println!("                  run 'tachi-noti install' to add/update: {}", missing.join(", "));
                }
            }
        } else {
            println!("settings {scope:7}: {} (missing)", path.display());
        }
    }
    println!("state dir:        {} ({} live sessions)", state::state_dir().display(), state::live_count());
    let hp = history::history_path();
    let size = std::fs::metadata(&hp).map(|m| m.len()).unwrap_or(0);
    println!("history:          {} ({} entries, {} KB)", hp.display(), history::entry_count(), size / 1024);
    match crate::usage::load() {
        Some(u) => {
            let now = state::now_epoch();
            let pct = |w: Option<crate::usage::Window>| {
                w.map(|w| format!("{:.0}%", w.used_percentage)).unwrap_or_else(|| "—".into())
            };
            println!(
                "usage:            5h {} / week {} (updated {})",
                pct(u.five_hour),
                pct(u.seven_day),
                history::rel_time(now, u.updated_at)
            );
        }
        None => println!("usage:            (no data — statusLine capture hasn't run yet)"),
    }
    Ok(())
}

pub fn debug_log(msg: &str) {
    if std::env::var("TACHI_NOTI_DEBUG").map(|v| v == "1").unwrap_or(false) {
        let dir = dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join("tachi-noti");
        if std::fs::create_dir_all(&dir).is_ok() {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("debug.log")) {
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let _ = writeln!(f, "[{ts}] {msg}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> HookInput {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn project_dir_prefers_where_the_session_started() {
        let started = std::env::temp_dir();
        let wandered = Path::new("/somewhere/else/after/cd");
        assert_eq!(project_dir(Some(started.clone()), wandered), started);
        // Unset, empty or stale values fall back to the event's cwd.
        assert_eq!(project_dir(None, wandered), wandered);
        assert_eq!(project_dir(Some(PathBuf::new()), wandered), wandered);
        assert_eq!(project_dir(Some(PathBuf::from("/no/such/dir/tachi")), wandered), wandered);
    }

    #[test]
    fn bg_running_when_a_subagent_is_running() {
        // Real Stop payload shape captured from Claude Code 2.1.196.
        let i = parse(
            r#"{"hook_event_name":"Stop","background_tasks":[
                {"id":"a","type":"subagent","status":"running","agent_type":"general-purpose"}]}"#,
        );
        assert!(background_running(&i));
    }

    #[test]
    fn not_running_when_background_tasks_empty() {
        let i = parse(r#"{"hook_event_name":"Stop","background_tasks":[]}"#);
        assert!(!background_running(&i));
    }

    #[test]
    fn not_running_when_field_absent() {
        // Older Claude Code without the field: must fall back to ringing.
        let i = parse(r#"{"hook_event_name":"Stop"}"#);
        assert!(!background_running(&i));
    }

    #[test]
    fn not_running_when_only_completed_tasks_listed() {
        let i = parse(
            r#"{"hook_event_name":"Stop","background_tasks":[
                {"id":"a","type":"subagent","status":"completed"}]}"#,
        );
        assert!(!background_running(&i));
    }

    #[test]
    fn running_if_any_task_running_among_several() {
        let i = parse(
            r#"{"hook_event_name":"Stop","background_tasks":[
                {"status":"completed"},{"status":"running"}]}"#,
        );
        assert!(background_running(&i));
    }
}
