//! Turn endings and waits Claude Code reports outside Stop / PermissionRequest:
//! Interrupt (Esc, or a denied dialog), StopFailure (API error), and MCP
//! elicitation forms.

use super::{HookInput, Result, build_notice, record_history, transition};
use crate::{config, focus, notify, state, transcript};

/// The user stopped the turn (or the system did, after a denied dialog).
/// Stop never fires for this, so without it the session stayed green. No
/// popup: whoever pressed Esc already knows.
pub(super) fn on_interrupt(_input: &HookInput, ctx: &state::Ctx) -> Result<()> {
    transition(ctx, state::Event::Interrupt);
    Ok(())
}

/// The turn died on an API error (rate limit, server error, ...). Fires
/// instead of Stop, so it is also the only "your task ended" signal.
pub(super) fn on_stop_failure(input: &HookInput, cfg: &config::Config, ctx: &state::Ctx) -> Result<()> {
    let t = transition(ctx, state::Event::StopFailure);
    if cfg.focus_suppression && focus::session_is_frontmost(ctx.window.as_deref()) {
        return Ok(());
    }
    let reason = input.error.as_deref().map(error_label).unwrap_or("API error");
    let mut body = format!("Stopped: {reason}");
    if let Some(d) = t.transition.task_duration {
        body = format!("{body} ({})", state::format_duration(d));
    }
    let body = transcript::squash(&body, cfg.max_body_len);
    let notice = build_notice(cfg, ctx, body, &cfg.sounds.attention);
    notify::send(&notify::detect(cfg), &notice)?;
    record_history("error", ctx, &notice.body);
    Ok(())
}

fn error_label(code: &str) -> &str {
    match code {
        "rate_limit" => "usage limit reached",
        "authentication_failed" => "sign-in failed",
        "billing_error" => "billing problem",
        "server_error" => "server error",
        "max_output_tokens" => "response too long",
        other => other,
    }
}

/// An MCP server needs the user to fill in a form or open a URL. Elicitation
/// fires as soon as the dialog opens; the Notification fallback only after
/// ~6 s without typing, and the dedup window keeps it to one popup.
pub(super) fn on_elicitation(input: &HookInput, cfg: &config::Config, ctx: &state::Ctx) -> Result<()> {
    let server = input.mcp_server_name.as_deref().unwrap_or("MCP server");
    let detail = match input.message.as_deref().filter(|m| !m.trim().is_empty()) {
        Some(m) => format!("{server}: {m}"),
        None => format!("{server} needs your input"),
    };
    let info = state::WaitingInfo::new(state::WaitKind::Input, Some(detail.clone()));
    let applied = transition(ctx, state::Event::Waiting { info, authoritative: true });
    if applied.was_recently_waiting {
        return Ok(());
    }
    if cfg.focus_suppression && focus::session_is_frontmost(ctx.window.as_deref()) {
        return Ok(());
    }
    let body = transcript::squash(&detail, cfg.max_body_len);
    let notice = build_notice(cfg, ctx, body, &cfg.sounds.attention);
    notify::send(&notify::detect(cfg), &notice)?;
    record_history("input", ctx, &notice.body);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_error_codes_read_as_words() {
        assert_eq!(error_label("rate_limit"), "usage limit reached");
        assert_eq!(error_label("something_new"), "something_new", "unknown codes pass through");
    }

    #[test]
    fn new_payload_fields_parse() {
        let i: HookInput = serde_json::from_str(
            r#"{"hook_event_name":"PostToolUseFailure","agent_id":"a1","is_interrupt":true,
                "error":"boom","mcp_server_name":"srv"}"#,
        )
        .unwrap();
        assert_eq!(i.owner(), "a1");
        assert_eq!(i.is_interrupt, Some(true));
        let main: HookInput = serde_json::from_str(r#"{"hook_event_name":"PostToolUse"}"#).unwrap();
        assert_eq!(main.owner(), state::MAIN_AGENT);
    }
}
