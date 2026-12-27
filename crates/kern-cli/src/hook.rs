//! Hook runner: normalizes harness hook input, evaluates policy, records
//! observable events and emits harness-specific JSON responses.

use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};

use kern_adapter_claude_code::transcript::{build_handoff, TranscriptState};
use kern_adapter_claude_code::{
    additional_context_output, normalize_event, post_tool_failure_output, pre_tool_use_output,
    PreToolDecision,
};
use kern_context::brief::{prompt_brief, session_brief};
use kern_context::condense::condense_output;
use kern_context::locate::locate_code;
use kern_core::config::load_project_config;
use kern_core::models::{AuditOutcome, NewKnowledge, NewSession, NewUsage, SessionStatus};
use kern_core::paths::{KernPaths, ProjectPaths};
use kern_core::provenance::{KnowledgeKind, Provenance};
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
    // The guard comes first and needs no database, so a busy or damaged one can
    // never switch it off.
    let guarded = match &envelope.event {
        EventKind::PreToolUse { tool, input, .. } => {
            match guard_tool(&project, &config, &redactor, tool, input) {
                Ok(Some(guarded)) => {
                    print_response(&guarded.response);
                    Some(guarded)
                }
                // Allowed calls are the vast majority: stay silent and fast.
                Ok(None) => return Ok(0),
                Err(err) => {
                    eprintln!("kern hook: policy evaluation failed: {err}");
                    return Ok(0);
                }
            }
        }
        _ => None,
    };
    if !project.db.is_file() && matches!(envelope.event, EventKind::SessionStart { .. }) {
        // A fresh clone carries `.kern/config.toml` but no private state.
        let options = kern_project::InitOptions::default();
        if let Err(err) = kern_project::adopt_project(&project, &kerns, &global, &options) {
            eprintln!("kern hook: cannot set up this clone: {err}");
        }
    }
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
    // A hook must never keep the user waiting for another process.
    if let Err(err) = store.set_busy_timeout(Duration::from_millis(1000)) {
        eprintln!("kern hook: cannot set the database timeout: {err}");
    }
    if let Some(guarded) = guarded {
        let recorded = ensure_session(&store, &envelope, &project)
            .and_then(|session| guarded.record(&store, &session.id));
        if let Err(err) = recorded {
            eprintln!("kern hook: cannot record the policy decision: {err}");
        }
        return Ok(0);
    }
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
        if let Err(err) = kern_project::auto_refresh_within(
            &project,
            &config,
            &mut store,
            &redactor,
            force_refresh,
            // Unfinished work is kept and continues at the next event.
            Duration::from_millis(if force_refresh { 3000 } else { 1000 }),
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
        &redactor,
        &session.id,
        &envelope.event,
        &input,
    ) {
        Ok(response) => response,
        Err(err) => {
            eprintln!("kern hook: event handling failed: {err}");
            None
        }
    };
    if let Some(response) = response {
        print_response(&response);
    }
    Ok(0)
}

fn print_response(response: &Value) {
    let mut stdout = std::io::stdout().lock();
    if let Err(err) = writeln!(stdout, "{response}").and_then(|()| stdout.flush()) {
        eprintln!("kern hook: failed to write response: {err}");
    }
}

/// A tool call that policy denies or wants approved.
struct Guarded {
    response: Value,
    outcome: AuditOutcome,
    target: String,
    details: Value,
    rule_id: Option<String>,
}

impl Guarded {
    fn record(&self, store: &Store, session_id: &str) -> Result<()> {
        util::audit(
            store,
            Some(session_id),
            "hook.pre_tool_use",
            Some(&self.target),
            self.outcome,
            self.details.clone(),
            self.rule_id.as_deref(),
        )
    }
}

/// `None` means the call is allowed or not covered by any policy.
fn guard_tool(
    project: &ProjectPaths,
    config: &kern_core::config::ProjectConfig,
    redactor: &Redactor,
    tool: &str,
    input: &Value,
) -> Result<Option<Guarded>> {
    let Some(mapped) = tool_action(tool, input) else {
        return Ok(None);
    };
    let target = match mapped.kind {
        kern_core::action::ActionKind::FileWrite | kern_core::action::ActionKind::FileDelete => {
            kern_core::action::relativize_to_root(&project.root, &mapped.target)
        }
        _ => mapped.target.clone(),
    };
    let decision =
        PolicyEngine::new(&config.policy)?.evaluate(&Action::new(mapped.kind, target.clone()));
    let reason = redactor.redact(&decision.reason).text;
    let (outcome, response) = match decision.effect {
        Effect::Allow => return Ok(None),
        Effect::RequireApproval => (
            AuditOutcome::RequireApproval,
            PreToolDecision::Ask {
                reason: format!("Kern policy requires approval: {reason}"),
            },
        ),
        Effect::Deny => (
            AuditOutcome::Deny,
            PreToolDecision::Deny {
                reason: format!("Kern policy denied this action: {reason}"),
            },
        ),
    };
    let Some(response) = pre_tool_use_output(&response) else {
        return Ok(None);
    };
    let target = redactor.redact(&target).text;
    let preview = redactor.redact(&input.to_string()).text;
    Ok(Some(Guarded {
        response,
        outcome,
        target: format!("{}:{target}", mapped.kind.as_str()),
        details: redactor.redact_json(&json!({
            "tool": tool,
            "input_preview": util::truncate(&preview, 2000),
            "decision": decision,
        })),
        rule_id: decision
            .matched_rules
            .first()
            .map(|rule| rule.rule_id.clone()),
    }))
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
    redactor: &Redactor,
    session_id: &str,
    event: &EventKind,
    raw: &Value,
) -> Result<Option<Value>> {
    match event {
        EventKind::SessionStart { source, .. } => {
            let source = source.as_deref().unwrap_or("startup");
            if matches!(source, "resume" | "fork") {
                // The earlier injection is still part of the conversation.
                return Ok(None);
            }
            store.clear_injected(session_id)?;
            kern_core::config::write_kern_search_ignore(project)?;
            let handoff = previous_handoff(store, project, redactor, session_id, source)?;
            let Some(brief) = session_brief(store, handoff.as_deref())? else {
                return Ok(None);
            };
            store.mark_injected(session_id, &brief.keys)?;
            record_injection(store, session_id, "hook.session_brief", &brief.text)?;
            Ok(Some(additional_context_output("SessionStart", &brief.text)))
        }
        EventKind::UserPromptSubmit { prompt } => {
            let mut notices = Vec::new();
            if let Some(title) = record_explicit_knowledge(store, redactor, session_id, prompt)? {
                notices.push(format!("Kern saved for future sessions: {title}"));
            }
            notices.extend(context_size_notice(store, session_id)?);
            let hints: Vec<String> = locate_code(&store.list_symbols()?, prompt, MAX_CODE_HINTS)
                .into_iter()
                .map(|hint| format!("{}:{} {} {}", hint.path, hint.line, hint.kind, hint.name))
                .collect();
            let already = store.injected_keys(session_id)?;
            let brief = prompt_brief(store, prompt, &hints, &already)?;
            let mut response = json!({});
            if let Some(brief) = brief {
                store.mark_injected(session_id, &brief.keys)?;
                record_injection(store, session_id, "hook.prompt_brief", &brief.text)?;
                response = additional_context_output("UserPromptSubmit", &brief.text);
            }
            if !notices.is_empty() {
                response["systemMessage"] = json!(notices.join("\n"));
            }
            Ok(response
                .as_object()
                .is_some_and(|object| !object.is_empty())
                .then_some(response))
        }
        EventKind::PostToolUse {
            tool,
            input,
            output,
            failed,
            ..
        } => {
            if !*failed {
                return condense_response(store, project, redactor, session_id, input, output);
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
                    "Kern: this failure has now occurred {} times (signature {}). Consider changing approach instead of repeating it.",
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
            update_transcript_state(store, redactor, session_id, raw)?;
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
            if let Err(err) = update_transcript_state(store, redactor, session_id, raw) {
                eprintln!("kern hook: cannot read transcript: {err}");
            }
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
        // PreToolUse was answered before the database was opened.
        EventKind::PreToolUse { .. }
        | EventKind::Notification { .. }
        | EventKind::TaskUpdate { .. }
        | EventKind::FileChanged { .. } => Ok(None),
    }
}

/// Conversation size at which the developer is told what it costs, and the
/// growth after which they are told again.
const CONTEXT_NOTICE_TOKENS: u64 = 150_000;
/// Pointers added to one prompt.
const MAX_CODE_HINTS: usize = 3;
/// Saved full logs kept under `.kern/state/outputs/`.
const MAX_SAVED_OUTPUTS: usize = 50;
/// A new session only picks up where a recent one ended.
/// About 600 tokens, sent once per session.
const HANDOFF_MAX_CHARS: usize = 2_400;
const HANDOFF_MAX_AGE_SECONDS: i64 = 3 * 24 * 3600;

fn record_injection(store: &Store, session_id: &str, operation: &str, text: &str) -> Result<()> {
    let bytes = i64::try_from(text.len()).unwrap_or(i64::MAX);
    store.record_usage(&NewUsage {
        session_id: Some(session_id.to_string()),
        operation: operation.to_string(),
        measured_tokens: None,
        estimated_tokens_saved: None,
        bytes_returned: bytes,
        overhead_bytes: bytes,
        details: json!({}),
    })?;
    Ok(())
}

fn load_transcript_state(store: &Store, session_id: &str) -> Result<TranscriptState> {
    Ok(store
        .get_session_state(session_id)?
        .and_then(|state| serde_json::from_value(state["transcript"].clone()).ok())
        .unwrap_or_default())
}

fn update_transcript_state(
    store: &Store,
    redactor: &Redactor,
    session_id: &str,
    raw: &Value,
) -> Result<()> {
    let Some(path) = raw.get("transcript_path").and_then(Value::as_str) else {
        return Ok(());
    };
    let path = Path::new(path);
    if !path.is_file() {
        return Ok(());
    }
    let mut state = store
        .get_session_state(session_id)?
        .unwrap_or_else(|| json!({}));
    let mut transcript: TranscriptState =
        serde_json::from_value(state["transcript"].clone()).unwrap_or_default();
    transcript.update_from_file(path)?;
    // Conversation text is stored only after secrets are masked.
    for text in transcript
        .recent_prompts
        .iter_mut()
        .chain(&mut transcript.instructions)
        .chain(&mut transcript.last_assistant_text)
    {
        *text = redactor.redact(text).text;
    }
    state["transcript"] = serde_json::to_value(&transcript)?;
    store.set_session_state(session_id, &state)
}

/// Facts about the most recently ended session: what the user asked for, how
/// they want the work done, what changed and the last reply.
fn previous_handoff(
    store: &Store,
    project: &ProjectPaths,
    redactor: &Redactor,
    session_id: &str,
    source: &str,
) -> Result<Option<String>> {
    if !matches!(source, "clear" | "startup") {
        return Ok(None);
    }
    let oldest = kern_core::ids::timestamp_after_seconds(-HANDOFF_MAX_AGE_SECONDS);
    for (id, state, updated_at) in store.recent_session_states(10)? {
        // `/clear` may keep the session id; any other start of the same session
        // has nothing older than itself to learn from.
        let cleared_self = id == session_id && source == "clear";
        if (id == session_id && !cleared_self) || updated_at < oldest {
            continue;
        }
        // A session that is still active belongs to someone working in parallel.
        let ended = store
            .get_session(&id)?
            .is_some_and(|session| session.status != SessionStatus::Active);
        if !ended && !cleared_self {
            continue;
        }
        let transcript: TranscriptState =
            serde_json::from_value(state["transcript"].clone()).unwrap_or_default();
        if let Some(text) = build_handoff(&transcript, &project.root, HANDOFF_MAX_CHARS) {
            return Ok(Some(redactor.redact(&text).text));
        }
    }
    Ok(None)
}

/// Tell the developer (not the model) when the conversation became expensive.
fn context_size_notice(store: &Store, session_id: &str) -> Result<Option<String>> {
    let tokens = load_transcript_state(store, session_id)?.context_tokens;
    let Some(mut state) = store.get_session_state(session_id)? else {
        return Ok(None);
    };
    let noticed = state["noticed_context_tokens"].as_u64().unwrap_or(0);
    if tokens < CONTEXT_NOTICE_TOKENS {
        if noticed > 0 {
            state["noticed_context_tokens"] = json!(0);
            store.set_session_state(session_id, &state)?;
        }
        return Ok(None);
    }
    if tokens < noticed + CONTEXT_NOTICE_TOKENS {
        return Ok(None);
    }
    state["noticed_context_tokens"] = json!(tokens);
    store.set_session_state(session_id, &state)?;
    Ok(Some(format!(
        "Kern: this conversation carries about {}k tokens, re-read on every step. If the next task is unrelated, run /clear first; Kern will pass a short summary on.",
        tokens / 1000
    )))
}

/// Save a prompt that is explicitly addressed to Kern: `kern rule: ...`,
/// `kern decision: ...`, `kern remember: ...` (or `kural`, `karar`, `hatırla`).
/// A bare `Rule:` is ordinary text, and nothing is ever guessed.
fn record_explicit_knowledge(
    store: &Store,
    redactor: &Redactor,
    session_id: &str,
    prompt: &str,
) -> Result<Option<String>> {
    let first = prompt.trim_start().split("\n\n").next().unwrap_or_default();
    let Some((marker, body)) = first.split_once(':') else {
        return Ok(None);
    };
    let marker = marker.to_lowercase();
    let mut words = marker.split_whitespace();
    let (Some("kern"), Some(word), None) = (words.next(), words.next(), words.next()) else {
        return Ok(None);
    };
    let (kind, critical) = match word {
        "decision" | "karar" => (KnowledgeKind::Decision, false),
        "rule" | "kural" => (KnowledgeKind::Constraint, true),
        "remember" | "hatırla" | "convention" => (KnowledgeKind::Convention, false),
        _ => return Ok(None),
    };
    let body = body.split_whitespace().collect::<Vec<_>>().join(" ");
    let content = redactor.redact(&util::truncate(&body, 600)).text;
    if content.chars().count() < 8 {
        return Ok(None);
    }
    let title = util::truncate(&content, 80);
    let known = store
        .list_knowledge(&kern_storage::KnowledgeFilter::default())?
        .iter()
        .any(|entry| entry.content == content);
    if known {
        return Ok(None);
    }
    let mut input = NewKnowledge::verified(kind, title.clone(), content, "user prompt");
    input.provenance = Provenance::UserConfirmed;
    input.critical = critical;
    input.owner = Some("user".to_string());
    let entry = store.insert_knowledge(&input)?;
    // The model has just read it in the prompt itself.
    store.mark_injected(session_id, std::slice::from_ref(&entry.id))?;
    util::audit(
        store,
        Some(session_id),
        "knowledge.add",
        Some(&entry.id),
        AuditOutcome::Info,
        json!({ "kind": entry.kind.as_str(), "critical": critical, "source": "prompt" }),
        None,
    )?;
    Ok(Some(title))
}

/// Shorten a long successful build log and keep the full text on disk.
fn condense_response(
    store: &Store,
    project: &ProjectPaths,
    redactor: &Redactor,
    session_id: &str,
    input: &Value,
    output: &Option<Value>,
) -> Result<Option<Value>> {
    let (Some(command), Some(Value::Object(response))) = (input["command"].as_str(), output) else {
        return Ok(None);
    };
    // Only the plain documented shape; images, background tasks and outputs the
    // harness already moved to a file are left alone.
    let plain = response.keys().all(|key| {
        matches!(
            key.as_str(),
            "stdout" | "stderr" | "interrupted" | "isImage" | "noOutputExpected" | "bashEditDiff"
        )
    });
    let flagged = ["interrupted", "isImage"]
        .iter()
        .any(|key| response.get(*key).and_then(Value::as_bool) == Some(true));
    let Some(stdout) = response.get("stdout").and_then(Value::as_str) else {
        return Ok(None);
    };
    // The saved log is redacted, so an output that redaction would change could
    // not be recovered in full. Leave those as they are.
    if !plain || flagged || redactor.redact(stdout).text != stdout {
        return Ok(None);
    }
    let dir = project.state_dir.join("outputs");
    let path = dir.join(format!(
        "{}-{}.log",
        util::backup_stamp(),
        util::unique_suffix()
    ));
    let reference = path.to_string_lossy().replace('\\', "/");
    let Some(condensed) = condense_output(command, stdout, &reference) else {
        return Ok(None);
    };
    // Without the full log on disk nothing may be hidden from the agent.
    fs::create_dir_all(&dir)?;
    fs::write(&path, stdout)?;
    prune_outputs(&dir);
    let saved = stdout.len().saturating_sub(condensed.text.len()) / 4;
    store.record_usage(&NewUsage {
        session_id: Some(session_id.to_string()),
        operation: "output.condense".to_string(),
        measured_tokens: None,
        estimated_tokens_saved: Some(i64::try_from(saved).unwrap_or(i64::MAX)),
        bytes_returned: i64::try_from(condensed.text.len()).unwrap_or(i64::MAX),
        overhead_bytes: 0,
        details: json!({
            "original_bytes": condensed.original_bytes,
            "omitted_lines": condensed.omitted_lines,
        }),
    })?;
    let mut updated = response.clone();
    updated.insert("stdout".to_string(), json!(condensed.text));
    Ok(Some(json!({
        "hookSpecificOutput": {
            "hookEventName": "PostToolUse",
            "updatedToolOutput": updated,
        }
    })))
}

fn prune_outputs(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<_> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "log"))
        .collect();
    files.sort();
    let excess = files.len().saturating_sub(MAX_SAVED_OUTPUTS);
    for path in &files[..excess] {
        let _ = fs::remove_file(path);
    }
}
