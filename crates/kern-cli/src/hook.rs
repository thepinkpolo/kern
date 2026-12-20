//! Hook runner: normalizes harness hook input, evaluates policy, records
//! observable events and emits harness-specific JSON responses.

use std::io::{Read, Write};
use std::path::Path;

use serde_json::{json, Value};

use kern_adapter_claude_code::{
    additional_context_output, normalize_event, post_tool_failure_output, pre_tool_use_output,
    PreToolDecision,
};
use kern_context::{build_context, ContextRequest};
use kern_core::config::load_project_config;
use kern_core::models::{AuditOutcome, NewSession, SessionStatus};
use kern_core::paths::{KernPaths, ProjectPaths};
use kern_core::Result;
use kern_policy::{Action, Effect, PolicyEngine};
use kern_protocol::event::{tool_action, EventKind};
use kern_security::Redactor;
use kern_storage::Store;

use crate::util;

/// Run `kern hook <adapter>`.
///
/// The hook runner is intentionally fail-open for runtime problems: an agent
/// harness must never break because Kern could not read its database or
/// project. Errors are written to stderr and the process exits 0 with no
/// stdout response. Direct usage errors (unknown adapter) still return an
/// error so developers notice them.
pub fn run_hook(adapter: &str, dir: Option<&Path>) -> Result<i32> {
    if adapter != "claude-code" {
        return Err(kern_core::KernError::Unsupported(format!(
            "hook adapter `{adapter}` is not implemented yet; available adapters: claude-code"
        )));
    }
    let mut raw = String::new();
    if let Err(err) = std::io::stdin().read_to_string(&mut raw) {
        eprintln!("kern hook: failed to read stdin: {err}");
        return Ok(0);
    }
    let input: Value = match serde_json::from_str(&raw) {
        Ok(value) => value,
        Err(err) => {
            eprintln!("kern hook: invalid JSON on stdin: {err}");
            return Ok(0);
        }
    };
    let start = match util::start_dir(dir) {
        Ok(dir) => dir,
        Err(err) => {
            eprintln!("kern hook: {err}");
            return Ok(0);
        }
    };
    let project = match ProjectPaths::discover(&start) {
        Ok(Some(project)) => project,
        Ok(None) => {
            eprintln!(
                "kern hook: no initialized Kern project found from {}; passing through",
                start.display()
            );
            return Ok(0);
        }
        Err(err) => {
            eprintln!("kern hook: {err}");
            return Ok(0);
        }
    };
    let config = match load_project_config(&project) {
        Ok(config) => config,
        Err(err) => {
            eprintln!("kern hook: {err}; passing through");
            return Ok(0);
        }
    };
    let kerns = match KernPaths::resolve() {
        Ok(kerns) => kerns,
        Err(err) => {
            eprintln!("kern hook: {err}");
            return Ok(0);
        }
    };
    let global = util::load_global_lenient(&kerns);
    let redactor = util::make_redactor(&global).unwrap_or_else(|_| Redactor::new());
    if !global.redaction.enabled {
        // Defence in depth note: hook details are still redacted with built-ins
        // when the developer explicitly disabled machine-level redaction.
    }
    let envelope = match normalize_event(&input) {
        Ok(envelope) => envelope,
        Err(err) => {
            eprintln!("kern hook: {err}");
            return Ok(0);
        }
    };
    if !project.db.is_file() {
        eprintln!(
            "kern hook: project database is missing at {}; passing through",
            project.db.display()
        );
        return Ok(0);
    }
    let mut store = match Store::open(&project.db) {
        Ok(store) => store,
        Err(err) => {
            eprintln!("kern hook: cannot open project database: {err}");
            return Ok(0);
        }
    };
    // Automatic maintenance stays fail-open and happens before the event is
    // handled so SessionStart/UserPromptSubmit context already reflects the
    // refreshed index. Session boundaries refresh unconditionally; prompt and
    // stop events are throttled by automation.refresh_interval_seconds.
    let force_refresh = matches!(
        &envelope.event,
        EventKind::SessionStart { .. } | EventKind::SessionEnd { .. }
    );
    let throttled_refresh = matches!(
        &envelope.event,
        EventKind::UserPromptSubmit { .. } | EventKind::Stop { .. }
    );
    if force_refresh || throttled_refresh {
        if let Err(err) = kern_project::auto_refresh_project(
            &project,
            &config,
            &mut store,
            &redactor,
            force_refresh,
        ) {
            eprintln!("kern hook: automatic refresh failed: {err}");
        }
    }
    let session = match ensure_session(&store, &envelope, &project) {
        Ok(session) => session,
        Err(err) => {
            eprintln!("kern hook: cannot register session: {err}");
            return Ok(0);
        }
    };

    let response = match handle_event(
        &store,
        &project,
        &config,
        &redactor,
        &session.id,
        &envelope.event,
    ) {
        Ok(response) => response,
        Err(err) => {
            eprintln!("kern hook: event handling failed: {err}");
            None
        }
    };
    if let Some(response) = response {
        let mut stdout = std::io::stdout().lock();
        if let Err(err) = writeln!(
            stdout,
            "{}",
            serde_json::to_string(&response).unwrap_or_default()
        ) {
            eprintln!("kern hook: failed to write response: {err}");
        }
        let _ = stdout.flush();
    }
    Ok(0)
}

/// Resume an existing harness session by external id or register a new one.
/// Avoids auditing every single event: only actual creation/end is audited.
fn ensure_session(
    store: &Store,
    envelope: &kern_protocol::event::EventEnvelope,
    project: &ProjectPaths,
) -> Result<kern_core::models::Session> {
    let harness = envelope.harness.as_str();
    if let Some(external_id) = envelope
        .session_id
        .as_deref()
        .filter(|v| !v.trim().is_empty())
    {
        if let Some(existing) = store.find_session_by_external(harness, external_id.trim())? {
            if existing.status == SessionStatus::Active {
                store.touch_session(&existing.id)?;
                return Ok(store.get_session(&existing.id)?.unwrap_or(existing));
            }
            // Ended session with the same external id is resumed (new
            // lifecycle) through register_session below.
        }
    }
    let mut input = NewSession::new(harness);
    input.external_id = envelope.session_id.clone();
    input.working_dir = Some(project.root.to_string_lossy().to_string());
    let session = store.register_session(&input)?;
    util::audit(
        store,
        Some(&session.id),
        "session.register",
        Some(&session.id),
        AuditOutcome::Info,
        json!({
            "harness": session.harness,
            "external_id": session.external_id,
            "source": "hook"
        }),
        None,
    )?;
    Ok(session)
}

fn handle_event(
    store: &Store,
    project: &ProjectPaths,
    config: &kern_core::config::ProjectConfig,
    redactor: &Redactor,
    session_id: &str,
    event: &EventKind,
) -> Result<Option<Value>> {
    match event {
        EventKind::SessionStart { .. } => {
            let request = ContextRequest {
                query: String::new(),
                max_tokens: None,
                session_id: Some(session_id.to_string()),
                record_usage: true,
            };
            let pack = build_context(store, config, &request)?;
            util::audit(
                store,
                Some(session_id),
                "hook.session_start",
                Some(session_id),
                AuditOutcome::Info,
                json!({ "context_bytes": pack.text.len(), "critical": pack.critical_count }),
                None,
            )?;
            Ok(Some(additional_context_output("SessionStart", &pack.text)))
        }
        EventKind::UserPromptSubmit { prompt } => {
            let query: String = prompt.chars().take(500).collect();
            let request = ContextRequest {
                query,
                max_tokens: None,
                session_id: Some(session_id.to_string()),
                record_usage: true,
            };
            let pack = build_context(store, config, &request)?;
            Ok(Some(additional_context_output(
                "UserPromptSubmit",
                &pack.text,
            )))
        }
        EventKind::PreToolUse {
            tool,
            input,
            tool_use_id,
        } => {
            let Some(mapped) = tool_action(tool, input) else {
                // Read-only or unknown tool: no policy action, no stdout.
                return Ok(None);
            };
            let engine = PolicyEngine::new(&config.policy)?;
            let target = match mapped.kind {
                kern_core::action::ActionKind::FileWrite
                | kern_core::action::ActionKind::FileDelete => {
                    kern_core::action::relativize_to_root(&project.root, &mapped.target)
                }
                _ => mapped.target.clone(),
            };
            let action =
                Action::new(mapped.kind, target.clone()).with_session(session_id.to_string());
            let decision = engine.evaluate(&action);
            let outcome = match decision.effect {
                Effect::Allow => AuditOutcome::Allow,
                Effect::RequireApproval => AuditOutcome::RequireApproval,
                Effect::Deny => AuditOutcome::Deny,
            };
            let raw_input: String = redactor.redact(&input.to_string()).text;
            let redacted_input = util::truncate(&raw_input, 2000);
            let redacted_target = redactor.redact(&target).text;
            let audit_details = redactor.redact_json(&json!({
                "tool": tool,
                "tool_use_id": tool_use_id,
                "action": mapped.kind.as_str(),
                "target": redacted_target,
                "input_preview": redacted_input,
                "decision": decision,
            }));
            util::audit(
                store,
                Some(session_id),
                "hook.pre_tool_use",
                Some(&format!("{}:{}", mapped.kind.as_str(), redacted_target)),
                outcome,
                audit_details,
                decision
                    .matched_rules
                    .first()
                    .map(|rule| rule.rule_id.as_str()),
            )?;
            let reason = redactor.redact(&decision.reason).text;
            let decision = match decision.effect {
                Effect::Allow => PreToolDecision::Allow,
                Effect::RequireApproval => PreToolDecision::Ask {
                    reason: format!("Kern policy requires approval: {reason}"),
                },
                Effect::Deny => PreToolDecision::Deny {
                    reason: format!("Kern policy denied this action: {reason}"),
                },
            };
            Ok(pre_tool_use_output(&decision))
        }
        EventKind::PostToolUse {
            tool,
            input,
            output,
            failed,
            ..
        } => {
            if !*failed {
                return Ok(None);
            }
            let raw_command = tool_action(tool, input)
                .filter(|action| action.kind == kern_core::action::ActionKind::Command)
                .map(|action| action.target)
                .filter(|target| !target.trim().is_empty())
                .unwrap_or_else(|| tool.clone());
            let command = redactor.redact(&raw_command).text;
            let output_text = match output {
                Some(Value::String(text)) => text.clone(),
                Some(other) => other.to_string(),
                None => String::new(),
            };
            if output_text.trim().is_empty() {
                return Ok(None);
            }
            let redacted = redactor.redact(&output_text).text;
            let outcome =
                kern_coordination::report_failure(store, &command, &redacted, Some(session_id))?;
            let audit_details = redactor.redact_json(&json!({
                "command": command,
                "signature": outcome.record.signature,
                "count": outcome.record.count,
                "repeated": outcome.repeated,
                "tool": tool,
            }));
            util::audit(
                store,
                Some(session_id),
                "hook.failure",
                Some(&outcome.record.signature),
                AuditOutcome::Info,
                audit_details,
                None,
            )?;
            if outcome.repeated {
                Ok(Some(post_tool_failure_output(&format!(
                    "Kern: this failure has occurred {} times before (signature {}). Consider changing approach instead of repeating it.",
                    outcome.record.count, outcome.record.signature
                ))))
            } else {
                Ok(None)
            }
        }
        EventKind::PreCompact { trigger } => {
            util::audit(
                store,
                Some(session_id),
                "hook.pre_compact",
                None,
                AuditOutcome::Info,
                redactor.redact_json(&json!({ "trigger": trigger })),
                None,
            )?;
            Ok(None)
        }
        EventKind::Stop { reason } => {
            util::audit(
                store,
                Some(session_id),
                "hook.stop",
                None,
                AuditOutcome::Info,
                redactor.redact_json(&json!({ "reason": reason })),
                None,
            )?;
            Ok(None)
        }
        EventKind::SessionEnd { reason } => {
            store.end_session(session_id)?;
            util::audit(
                store,
                Some(session_id),
                "session.end",
                Some(session_id),
                AuditOutcome::Info,
                json!({ "reason": reason, "source": "hook" }),
                None,
            )?;
            Ok(None)
        }
        EventKind::Error {
            message,
            recoverable,
        } => {
            let message = util::truncate(&redactor.redact(message).text, 500);
            util::audit(
                store,
                Some(session_id),
                "hook.error",
                None,
                AuditOutcome::Error,
                json!({ "message": message, "recoverable": recoverable }),
                None,
            )?;
            Ok(None)
        }
        EventKind::Notification { .. }
        | EventKind::TaskUpdate { .. }
        | EventKind::FileChanged { .. } => Ok(None),
    }
}
