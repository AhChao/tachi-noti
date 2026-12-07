//! Turn boundaries Claude Code reports outside UserPromptSubmit / Stop:
//! interrupts, API failures, MCP elicitation, and per-agent permission waits.

use super::*;

fn ctx(id: &str) -> Ctx {
    Ctx {
        session_id: id.into(),
        agent: crate::agent::AgentId::Claude,
        repo_name: "myrepo".into(),
        repo_root: Some("/tmp/myrepo".into()),
        branch: Some("main".into()),
        bundle_id: None,
        cwd: "/tmp/myrepo".into(),
        pid: Some(4242),
        window: None,
    }
}

fn running(c: &Ctx, at: u64) -> SessionState {
    apply_event(None, c, Event::PromptSubmit, at, None).save.unwrap()
}

fn permission_wait(owner: Option<&str>) -> Event<'static> {
    Event::Waiting {
        info: WaitingInfo::new(WaitKind::Permission, Some("cargo test".into())).owned_by(owner.map(str::to_string)),
        authoritative: true,
    }
}

fn tool_done<'a>(tool: &'a str, owner: &'a str) -> Event<'a> {
    Event::PostToolUse { tool_name: Some(tool), owner: Some(owner) }
}

#[test]
fn interrupt_ends_the_turn_without_a_duration() {
    let c = ctx("int1");
    let s = running(&c, 100);
    let t = apply_event(Some(s), &c, Event::Interrupt, 160, Some(0));
    let s = t.save.unwrap();
    assert_eq!(s.status, Status::Idle);
    assert_eq!(s.task_started_at, None);
    assert_eq!(t.task_duration, None);
}

#[test]
fn interrupt_clears_a_pending_wait() {
    // Denying a permission dialog stops the turn through Interrupt.
    let c = ctx("int2");
    let s = apply_event(None, &c, permission_wait(Some(MAIN_AGENT)), 100, None).save.unwrap();
    let s = apply_event(Some(s), &c, Event::Interrupt, 110, Some(0)).save.unwrap();
    assert_eq!(s.status, Status::Idle);
    assert_eq!(s.waiting, None);
}

#[test]
fn stop_failure_ends_the_turn_and_reports_duration() {
    let c = ctx("fail1");
    let s = running(&c, 100);
    let t = apply_event(Some(s), &c, Event::StopFailure, 400, Some(0));
    assert_eq!(t.save.unwrap().status, Status::Idle);
    assert_eq!(t.task_duration, Some(Duration::from_secs(300)));
}

#[test]
fn permission_wait_survives_another_agents_tool_result() {
    let c = ctx("own1");
    let s = running(&c, 100);
    let s = apply_event(Some(s), &c, permission_wait(Some(MAIN_AGENT)), 110, Some(0)).save.unwrap();
    // A parallel subagent keeps working while the main dialog is open.
    let s = apply_event(Some(s), &c, tool_done("Read", "agent-7"), 120, Some(0)).save.unwrap();
    assert_eq!(s.status, Status::Waiting, "someone else's result says nothing about this dialog");
    // The blocked agent's own tool completing ends the wait.
    let s = apply_event(Some(s), &c, tool_done("Bash", MAIN_AGENT), 130, Some(0)).save.unwrap();
    assert_eq!(s.status, Status::Running);
}

#[test]
fn subagent_permission_wait_ends_on_that_subagents_tool() {
    let c = ctx("own2");
    let s = apply_event(None, &c, permission_wait(Some("agent-7")), 100, None).save.unwrap();
    let s = apply_event(Some(s), &c, tool_done("Bash", MAIN_AGENT), 110, Some(0)).save.unwrap();
    assert_eq!(s.status, Status::Waiting);
    let s = apply_event(Some(s), &c, tool_done("Bash", "agent-7"), 120, Some(0)).save.unwrap();
    assert_eq!(s.status, Status::Running);
}

#[test]
fn unknown_owner_wait_ends_on_any_tool() {
    // The Notification fallback has no agent: keep the old behaviour.
    let c = ctx("own3");
    let ev = Event::Waiting { info: WaitingInfo::new(WaitKind::Permission, None), authoritative: false };
    let s = apply_event(None, &c, ev, 100, None).save.unwrap();
    let s = apply_event(Some(s), &c, tool_done("Read", "agent-7"), 110, Some(0)).save.unwrap();
    assert_eq!(s.status, Status::Running);
}

#[test]
fn authoritative_request_fills_in_the_owner() {
    let c = ctx("own4");
    let ev = Event::Waiting { info: WaitingInfo::new(WaitKind::Permission, Some("generic".into())), authoritative: false };
    let s = apply_event(None, &c, ev, 100, None).save.unwrap();
    let s = apply_event(Some(s), &c, permission_wait(Some(MAIN_AGENT)), 101, Some(0)).save.unwrap();
    assert_eq!(s.waiting.as_ref().unwrap().owner.as_deref(), Some(MAIN_AGENT));
}

#[test]
fn input_wait_ends_only_on_its_answer() {
    let c = ctx("mcp1");
    let s = running(&c, 100);
    let ev = Event::Waiting { info: WaitingInfo::new(WaitKind::Input, Some("server: sign in".into())), authoritative: true };
    let s = apply_event(Some(s), &c, ev, 110, Some(0)).save.unwrap();
    let s = apply_event(Some(s), &c, tool_done("Read", MAIN_AGENT), 120, Some(0)).save.unwrap();
    assert_eq!(s.status, Status::Waiting, "a parallel tool result is not the answer");
    let s = apply_event(Some(s), &c, Event::InputAnswered, 130, Some(0)).save.unwrap();
    assert_eq!(s.status, Status::Running);
    assert_eq!(s.task_started_at, Some(100), "the task is still the same one");
}

#[test]
fn background_flag_tracks_the_last_stop() {
    let c = ctx("bg1");
    let s = running(&c, 100);
    let s = apply_event(Some(s), &c, Event::Stop { background_running: true }, 200, Some(0)).save.unwrap();
    assert!(s.background);
    let s = apply_event(Some(s), &c, tool_done("Bash", MAIN_AGENT), 900, Some(600)).save.unwrap();
    assert!(s.background, "tool activity of the woken turn keeps it");
    let s = apply_event(Some(s), &c, Event::Stop { background_running: false }, 950, Some(0)).save.unwrap();
    assert!(!s.background);
}

#[test]
fn state_files_without_new_fields_parse() {
    let json = r#"{"version":1,"session_id":"old","repo_name":"r","repo_root":null,"branch":null,
        "bundle_id":null,"cwd":"/tmp","status":"waiting","status_since":1,"task_started_at":null,"last_event_at":1,
        "waiting":{"kind":"permission","detail":"x"}}"#;
    let s: SessionState = serde_json::from_str(json).expect("legacy file parses");
    assert!(!s.background);
    assert_eq!(s.waiting.unwrap().owner, None);
}
