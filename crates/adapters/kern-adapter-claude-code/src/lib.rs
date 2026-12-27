//! Claude Code hook adapter for the Universal Hook Protocol.
//!
//! Translates Claude Code hook payloads (`hook_event_name`, `tool_name`,
//! `tool_input`, ...) into normalized [`EventKind`] values, and builds hook
//! output JSON for policy decisions and context injection. It also provides
//! configuration snippets for Claude Code `settings.json` hooks and the
//! Kern MCP server entry.
//!
//! Only a missing, empty or non-string `hook_event_name` is treated as an
//! error. Unrecognized hook event names normalize to a recoverable
//! [`EventKind::Error`] envelope so that installing Kern hooks never breaks
//! an agent when Claude Code adds new hook events.

pub mod transcript;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use kern_core::{KernError, Result};
use kern_protocol::capability::{builtin_adapters, AdapterManifest};
use kern_protocol::event::{EventEnvelope, EventKind};

/// Harness id used in envelopes and adapter manifests.
pub const HARNESS_ID: &str = "claude-code";

/// Timeout in seconds for generated hook commands.
pub const HOOK_TIMEOUT_SECS: u64 = 10;

/// Claude Code hook events this adapter understands.
pub const SUPPORTED_HOOK_EVENTS: &[&str] = &[
    "SessionStart",
    "SessionEnd",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "PreCompact",
    "Stop",
    "SubagentStart",
    "SubagentStop",
    "Notification",
];

/// Hook events whose output accepts `hookSpecificOutput.additionalContext`.
const CONTEXT_EVENTS: &[&str] = &[
    "SessionStart",
    "UserPromptSubmit",
    "PostToolUse",
    "PostToolUseFailure",
];

/// Manifest for the Claude Code adapter, sourced from [`builtin_adapters`].
pub fn manifest() -> AdapterManifest {
    builtin_adapters()
        .into_iter()
        .find(|adapter| adapter.id == HARNESS_ID)
        .expect("claude-code is a built-in adapter manifest")
}

/// Whether a hook command starts with the Kern Claude Code hook, e.g.
/// `kern hook claude-code` or `"/opt/kern/bin/kern.exe" hook claude-code`.
///
/// This lenient check also accepts composite shell commands such as
/// `kern hook claude-code && notify-send done`; use [`command_is_exact_kern_hook`]
/// when deciding whether Kern owns (and may remove or rewrite) a handler.
///
/// Matching is token-based (not substring-based) so unrelated commands that
/// merely mention the words cannot be confused with a Kern hook.
fn push_command_token(tokens: &mut Vec<String>, current: &mut String) {
    if !current.is_empty() {
        tokens.push(std::mem::take(current));
    }
}

fn split_command_tokens(command: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for ch in command.chars() {
        match quote {
            Some(active) => {
                if ch == active {
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            None => {
                if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                } else if ch.is_whitespace() {
                    push_command_token(&mut tokens, &mut current);
                } else if matches!(ch, ';' | '&' | '|' | '<' | '>' | '(' | ')') {
                    push_command_token(&mut tokens, &mut current);
                    tokens.push(ch.to_string());
                } else {
                    current.push(ch);
                }
            }
        }
    }
    push_command_token(&mut tokens, &mut current);
    tokens
}

fn tokens_start_with_kern_hook(tokens: &[String]) -> bool {
    if tokens.len() < 3 || tokens[1] != "hook" || tokens[2] != "claude-code" {
        return false;
    }
    let exe = tokens[0].replace('\\', "/");
    let base = exe.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
    let base = base.strip_suffix(".exe").unwrap_or(&base);
    base == "kern"
}

/// Whether a hook command runs the Kern Claude Code hook at the start of the
/// command, including composite commands (`kern hook claude-code && ...`).
/// Used to detect whether Kern already fires for an event.
pub fn command_invokes_kern_hook(command: &str) -> bool {
    tokens_start_with_kern_hook(&split_command_tokens(command))
}

/// Whether a hook command is exactly `<kern executable> hook claude-code`
/// with no extra arguments or chained shell commands.
/// Used for handler ownership (upgrade and removal).
pub fn command_is_exact_kern_hook(command: &str) -> bool {
    let tokens = split_command_tokens(command);
    tokens.len() == 3 && tokens_start_with_kern_hook(&tokens)
}

/// Claude Code hook events this adapter normalizes.
pub fn supported_hook_events() -> &'static [&'static str] {
    SUPPORTED_HOOK_EVENTS
}

/// Normalize a Claude Code hook payload into a Kern event envelope.
///
/// Requires `hook_event_name` on the input object. All other fields are
/// optional and degrade to empty or `None` values when missing or malformed.
/// `SubagentStart` and `SubagentStop` both normalize to a subagent
/// [`EventKind::Notification`]. Unknown event names produce a recoverable
/// [`EventKind::Error`] envelope rather than an error.
pub fn normalize_event(input: &Value) -> Result<EventEnvelope> {
    let event_name = input
        .get("hook_event_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            KernError::InvalidInput(
                "Claude Code hook input must contain a non-empty string `hook_event_name`"
                    .to_string(),
            )
        })?;

    let session_id = optional_string(input, "session_id");
    let cwd = optional_string(input, "cwd");
    let transcript_path = optional_string(input, "transcript_path");
    let tool_use_id = optional_string(input, "tool_use_id");

    let event = match event_name {
        "SessionStart" => EventKind::SessionStart {
            source: optional_string(input, "source"),
            cwd,
            transcript_path,
            model: optional_string(input, "model"),
        },
        "SessionEnd" => EventKind::SessionEnd {
            reason: optional_string(input, "reason"),
        },
        "UserPromptSubmit" => EventKind::UserPromptSubmit {
            prompt: string_or_default(input, "prompt"),
        },
        "PreToolUse" => EventKind::PreToolUse {
            tool: string_or_default(input, "tool_name"),
            input: tool_input(input),
            tool_use_id,
        },
        "PostToolUse" => EventKind::PostToolUse {
            tool: string_or_default(input, "tool_name"),
            input: tool_input(input),
            tool_use_id,
            output: optional_value(input, "tool_response"),
            failed: false,
        },
        "PostToolUseFailure" => EventKind::PostToolUse {
            tool: string_or_default(input, "tool_name"),
            input: tool_input(input),
            tool_use_id,
            output: optional_value(input, "error"),
            failed: true,
        },
        "PreCompact" => EventKind::PreCompact {
            trigger: optional_string(input, "trigger")
                .or_else(|| optional_string(input, "matcher")),
        },
        "Stop" => EventKind::Stop {
            reason: optional_string(input, "reason"),
        },
        "Notification" => EventKind::Notification {
            message: optional_string(input, "message")
                .or_else(|| optional_string(input, "title"))
                .unwrap_or_default(),
        },
        "SubagentStart" | "SubagentStop" => EventKind::Notification {
            message: subagent_message(input),
        },
        other => EventKind::Error {
            message: format!("unsupported hook event `{other}`"),
            recoverable: true,
        },
    };

    Ok(EventEnvelope::new(HARNESS_ID, session_id, event))
}

/// Pre-tool-use decision produced by the policy engine and rendered for
/// Claude Code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum PreToolDecision {
    Allow,
    Deny { reason: String },
    Ask { reason: String },
}

/// Render a pre-tool-use decision as Claude Code hook output.
///
/// `Allow` returns `None` so the caller can stay silent and let Claude Code
/// proceed with its normal permission flow.
pub fn pre_tool_use_output(decision: &PreToolDecision) -> Option<Value> {
    let (permission_decision, reason) = match decision {
        PreToolDecision::Allow => return None,
        PreToolDecision::Deny { reason } => ("deny", reason),
        PreToolDecision::Ask { reason } => ("ask", reason),
    };
    Some(json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": permission_decision,
            "permissionDecisionReason": reason,
        }
    }))
}

/// Render injected context for a Claude Code hook event.
///
/// Uses `hookSpecificOutput.additionalContext` for `SessionStart`,
/// `UserPromptSubmit` and `PostToolUse`; every other event falls back to the
/// top-level `systemMessage` field.
pub fn additional_context_output(hook_event_name: &str, context: &str) -> Value {
    if CONTEXT_EVENTS.contains(&hook_event_name) {
        json!({
            "hookSpecificOutput": {
                "hookEventName": hook_event_name,
                "additionalContext": context,
            }
        })
    } else {
        json!({ "systemMessage": context })
    }
}

/// Render context for a `PostToolUseFailure` hook. `additionalContext` reaches
/// the model; `systemMessage` would only be shown to the user.
pub fn post_tool_failure_output(context: &str) -> Value {
    additional_context_output("PostToolUseFailure", context)
}

/// Build the Claude Code `settings.json` fragment that registers Kern hooks.
///
/// Registers `PreToolUse` for tool calls Kern can evaluate
/// (`Bash|PowerShell|Edit|Write|MultiEdit|NotebookEdit`), `PostToolUse` and
/// `PostToolUseFailure` for shell commands (`Bash|PowerShell`), and the
/// session, prompt and stop events without a matcher. Every hook runs
/// `"{kern_command} hook claude-code"` with a 10 second timeout.
pub fn hook_settings_snippet(kern_command: &str) -> Value {
    let command = format!("{} hook {HARNESS_ID}", kern_command.trim());
    let hook = json!({
        "type": "command",
        "command": command,
        "timeout": HOOK_TIMEOUT_SECS,
    });
    json!({
        "hooks": {
            "PreToolUse": [{
                "matcher": "Bash|PowerShell|Edit|Write|MultiEdit|NotebookEdit",
                "hooks": [hook.clone()],
            }],
            "SessionStart": [{ "hooks": [hook.clone()] }],
            "UserPromptSubmit": [{ "hooks": [hook.clone()] }],
            "PostToolUse": [{
                "matcher": "Bash|PowerShell",
                "hooks": [hook.clone()],
            }],
            "PostToolUseFailure": [{
                "matcher": "Bash|PowerShell",
                "hooks": [hook.clone()],
            }],
            "Stop": [{ "hooks": [hook.clone()] }],
            "SessionEnd": [{ "hooks": [hook] }],
        }
    })
}

/// Build the `.mcp.json` fragment that exposes Kern over stdio MCP.
pub fn mcp_config_snippet(kern_bin: &str) -> Value {
    json!({
        "mcpServers": {
            "kern": {
                "type": "stdio",
                "command": kern_bin,
                "args": ["mcp"],
            }
        }
    })
}

fn optional_string(input: &Value, key: &str) -> Option<String> {
    input
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_string)
}

fn string_or_default(input: &Value, key: &str) -> String {
    input
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn optional_value(input: &Value, key: &str) -> Option<Value> {
    input.get(key).filter(|value| !value.is_null()).cloned()
}

fn tool_input(input: &Value) -> Value {
    optional_value(input, "tool_input").unwrap_or_else(|| json!({}))
}

fn subagent_message(input: &Value) -> String {
    let name = ["name", "agent_type", "agent_id"]
        .iter()
        .find_map(|key| optional_string(input, key))
        .unwrap_or_else(|| "unknown".to_string());
    format!("subagent {name}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use kern_protocol::capability::{AdapterRegistry, Support, Verification};
    use kern_protocol::event::EVENT_SCHEMA_VERSION;

    fn normalize(input: Value) -> EventEnvelope {
        normalize_event(&input).expect("input should normalize")
    }

    fn fixture_inputs() -> Vec<Value> {
        vec![
            json!({
                "hook_event_name": "SessionStart",
                "session_id": "sess-42",
                "cwd": "D:/work/proj",
                "transcript_path": "C:/Users/dev/.claude/projects/D--work-proj/sess-42.jsonl",
                "model": "claude-sonnet-4-5",
                "source": "startup"
            }),
            json!({
                "hook_event_name": "SessionEnd",
                "session_id": "sess-42",
                "reason": "exit"
            }),
            json!({
                "hook_event_name": "UserPromptSubmit",
                "session_id": "sess-42",
                "prompt": "fix the failing test"
            }),
            json!({
                "hook_event_name": "PreToolUse",
                "session_id": "sess-42",
                "tool_name": "Bash",
                "tool_input": { "command": "cargo test" },
                "tool_use_id": "toolu_01ABC"
            }),
            json!({
                "hook_event_name": "PostToolUse",
                "session_id": "sess-42",
                "tool_name": "Bash",
                "tool_input": { "command": "cargo test" },
                "tool_use_id": "toolu_01ABC",
                "tool_response": { "stdout": "ok", "stderr": "" }
            }),
            json!({
                "hook_event_name": "PostToolUseFailure",
                "session_id": "sess-42",
                "tool_name": "Bash",
                "tool_input": { "command": "cargo test" },
                "tool_use_id": "toolu_01ABC",
                "error": "command failed with exit code 1"
            }),
            json!({
                "hook_event_name": "PreCompact",
                "session_id": "sess-42",
                "trigger": "auto"
            }),
            json!({
                "hook_event_name": "Stop",
                "session_id": "sess-42",
                "reason": "end_turn"
            }),
            json!({
                "hook_event_name": "SubagentStart",
                "session_id": "sess-42",
                "name": "Explore"
            }),
            json!({
                "hook_event_name": "SubagentStop",
                "session_id": "sess-42",
                "agent_type": "general-purpose"
            }),
            json!({
                "hook_event_name": "Notification",
                "session_id": "sess-42",
                "message": "build finished"
            }),
        ]
    }

    #[test]
    fn normalized_events_snapshot() {
        let events: Vec<EventKind> = fixture_inputs()
            .into_iter()
            .map(|input| normalize(input).event)
            .collect();
        insta::assert_json_snapshot!(events);
    }

    #[test]
    fn session_start_envelope_and_fields() {
        let envelope = normalize(fixture_inputs().remove(0));
        assert_eq!(envelope.schema_version, EVENT_SCHEMA_VERSION);
        assert_eq!(envelope.harness, HARNESS_ID);
        assert_eq!(envelope.session_id.as_deref(), Some("sess-42"));
        assert!(envelope.id.starts_with("evt_"));
        assert!(envelope.ts.ends_with('Z'));
        envelope.validate().unwrap();
        assert_eq!(
            envelope.event,
            EventKind::SessionStart {
                source: Some("startup".into()),
                cwd: Some("D:/work/proj".into()),
                transcript_path: Some(
                    "C:/Users/dev/.claude/projects/D--work-proj/sess-42.jsonl".into()
                ),
                model: Some("claude-sonnet-4-5".into()),
            }
        );
    }

    #[test]
    fn optional_envelope_fields_degrade_gracefully() {
        let envelope = normalize(json!({
            "hook_event_name": "SessionStart",
            "session_id": "   ",
            "cwd": null
        }));
        assert_eq!(envelope.session_id, None);
        assert_eq!(
            envelope.event,
            EventKind::SessionStart {
                source: None,
                cwd: None,
                transcript_path: None,
                model: None,
            }
        );

        let envelope = normalize(json!({ "hook_event_name": "SessionEnd" }));
        assert_eq!(envelope.session_id, None);
        assert_eq!(envelope.event, EventKind::SessionEnd { reason: None });
    }

    #[test]
    fn maps_session_end_and_user_prompt() {
        let inputs = fixture_inputs();
        assert_eq!(
            normalize(inputs[1].clone()).event,
            EventKind::SessionEnd {
                reason: Some("exit".into())
            }
        );
        assert_eq!(
            normalize(inputs[2].clone()).event,
            EventKind::UserPromptSubmit {
                prompt: "fix the failing test".into()
            }
        );
        // Missing prompt degrades to an empty string.
        assert_eq!(
            normalize(json!({ "hook_event_name": "UserPromptSubmit" })).event,
            EventKind::UserPromptSubmit {
                prompt: String::new()
            }
        );
    }

    #[test]
    fn maps_pre_tool_use_and_defaults_missing_input() {
        let inputs = fixture_inputs();
        assert_eq!(
            normalize(inputs[3].clone()).event,
            EventKind::PreToolUse {
                tool: "Bash".into(),
                input: json!({ "command": "cargo test" }),
                tool_use_id: Some("toolu_01ABC".into()),
            }
        );

        let envelope = normalize(json!({
            "hook_event_name": "PreToolUse",
            "tool_name": "Write"
        }));
        assert_eq!(
            envelope.event,
            EventKind::PreToolUse {
                tool: "Write".into(),
                input: json!({}),
                tool_use_id: None,
            }
        );
    }

    #[test]
    fn maps_post_tool_use_and_failure() {
        let inputs = fixture_inputs();
        assert_eq!(
            normalize(inputs[4].clone()).event,
            EventKind::PostToolUse {
                tool: "Bash".into(),
                input: json!({ "command": "cargo test" }),
                tool_use_id: Some("toolu_01ABC".into()),
                output: Some(json!({ "stdout": "ok", "stderr": "" })),
                failed: false,
            }
        );
        assert_eq!(
            normalize(inputs[5].clone()).event,
            EventKind::PostToolUse {
                tool: "Bash".into(),
                input: json!({ "command": "cargo test" }),
                tool_use_id: Some("toolu_01ABC".into()),
                output: Some(json!("command failed with exit code 1")),
                failed: true,
            }
        );

        // A structured error object is preserved as JSON output.
        let envelope = normalize(json!({
            "hook_event_name": "PostToolUseFailure",
            "tool_name": "Bash",
            "error": { "message": "boom", "code": 1 }
        }));
        assert_eq!(
            envelope.event,
            EventKind::PostToolUse {
                tool: "Bash".into(),
                input: json!({}),
                tool_use_id: None,
                output: Some(json!({ "message": "boom", "code": 1 })),
                failed: true,
            }
        );

        // Missing tool_response yields None, not null.
        let envelope = normalize(json!({
            "hook_event_name": "PostToolUse",
            "tool_name": "Read",
            "tool_response": null
        }));
        assert_eq!(
            envelope.event,
            EventKind::PostToolUse {
                tool: "Read".into(),
                input: json!({}),
                tool_use_id: None,
                output: None,
                failed: false,
            }
        );
    }

    #[test]
    fn maps_pre_compact_trigger_with_matcher_fallback() {
        let inputs = fixture_inputs();
        assert_eq!(
            normalize(inputs[6].clone()).event,
            EventKind::PreCompact {
                trigger: Some("auto".into())
            }
        );
        assert_eq!(
            normalize(json!({
                "hook_event_name": "PreCompact",
                "matcher": "manual"
            }))
            .event,
            EventKind::PreCompact {
                trigger: Some("manual".into())
            }
        );
        assert_eq!(
            normalize(json!({ "hook_event_name": "PreCompact" })).event,
            EventKind::PreCompact { trigger: None }
        );
    }

    #[test]
    fn maps_stop_notification_and_subagents() {
        let inputs = fixture_inputs();
        assert_eq!(
            normalize(inputs[7].clone()).event,
            EventKind::Stop {
                reason: Some("end_turn".into())
            }
        );
        assert_eq!(
            normalize(json!({ "hook_event_name": "Stop" })).event,
            EventKind::Stop { reason: None }
        );
        assert_eq!(
            normalize(inputs[8].clone()).event,
            EventKind::Notification {
                message: "subagent Explore".into()
            }
        );
        assert_eq!(
            normalize(inputs[9].clone()).event,
            EventKind::Notification {
                message: "subagent general-purpose".into()
            }
        );
        assert_eq!(
            normalize(json!({ "hook_event_name": "SubagentStart" })).event,
            EventKind::Notification {
                message: "subagent unknown".into()
            }
        );
        assert_eq!(
            normalize(inputs[10].clone()).event,
            EventKind::Notification {
                message: "build finished".into()
            }
        );
        assert_eq!(
            normalize(json!({
                "hook_event_name": "Notification",
                "title": "Permission needed"
            }))
            .event,
            EventKind::Notification {
                message: "Permission needed".into()
            }
        );
        assert_eq!(
            normalize(json!({ "hook_event_name": "Notification" })).event,
            EventKind::Notification {
                message: String::new()
            }
        );
    }

    #[test]
    fn unknown_hook_events_become_recoverable_error_envelopes() {
        for name in ["TaskCreated", "FileChanged", "PermissionRequest"] {
            let envelope = normalize(json!({
                "hook_event_name": name,
                "session_id": "sess-42"
            }));
            assert_eq!(envelope.harness, HARNESS_ID);
            assert_eq!(envelope.session_id.as_deref(), Some("sess-42"));
            assert_eq!(
                envelope.event,
                EventKind::Error {
                    message: format!("unsupported hook event `{name}`"),
                    recoverable: true,
                }
            );
        }
    }

    #[test]
    fn missing_or_invalid_hook_event_name_is_an_error() {
        for input in [
            json!({}),
            json!({ "session_id": "sess-42" }),
            json!({ "hook_event_name": 42 }),
            json!({ "hook_event_name": null }),
            json!({ "hook_event_name": "" }),
            json!({ "hook_event_name": "   " }),
            json!("SessionStart"),
        ] {
            assert!(
                matches!(normalize_event(&input), Err(KernError::InvalidInput(_))),
                "input should fail: {input}"
            );
        }
    }

    #[test]
    fn every_supported_hook_event_normalizes() {
        for name in supported_hook_events() {
            let envelope = normalize_event(&json!({ "hook_event_name": name }))
                .unwrap_or_else(|err| panic!("{name} failed to normalize: {err}"));
            assert_eq!(envelope.harness, HARNESS_ID);
            assert!(
                !matches!(envelope.event, EventKind::Error { .. }),
                "{name} should map to a real event"
            );
        }
        assert!(supported_hook_events().contains(&"PreToolUse"));
        assert!(supported_hook_events().contains(&"PostToolUseFailure"));
    }

    #[test]
    fn manifest_matches_builtin_registry_entry() {
        let registry = AdapterRegistry::builtin();
        let builtin = registry.get(HARNESS_ID).expect("claude-code in registry");
        assert_eq!(manifest(), *builtin);
        assert_eq!(manifest().id, "claude-code");
        assert_eq!(manifest().verification, Verification::DocumentationVerified);
        assert_eq!(manifest().capabilities.block_tool_calls, Support::Supported);
    }

    #[test]
    fn pre_tool_use_output_shape() {
        assert_eq!(pre_tool_use_output(&PreToolDecision::Allow), None);

        let deny = pre_tool_use_output(&PreToolDecision::Deny {
            reason: "protected path".into(),
        });
        assert_eq!(
            deny,
            Some(json!({
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "deny",
                    "permissionDecisionReason": "protected path",
                }
            }))
        );

        let ask = pre_tool_use_output(&PreToolDecision::Ask {
            reason: "confirm deployment".into(),
        });
        assert_eq!(
            ask,
            Some(json!({
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "ask",
                    "permissionDecisionReason": "confirm deployment",
                }
            }))
        );
    }

    #[test]
    fn pre_tool_decision_serde_round_trip() {
        for decision in [
            PreToolDecision::Allow,
            PreToolDecision::Deny {
                reason: "no".into(),
            },
            PreToolDecision::Ask {
                reason: "check".into(),
            },
        ] {
            let value = serde_json::to_value(&decision).unwrap();
            let decoded: PreToolDecision = serde_json::from_value(value).unwrap();
            assert_eq!(decoded, decision);
        }
        assert_eq!(
            serde_json::to_value(PreToolDecision::Deny {
                reason: "no".into()
            })
            .unwrap(),
            json!({ "decision": "deny", "reason": "no" })
        );
    }

    #[test]
    fn additional_context_uses_hook_specific_output_only_when_supported() {
        for event in ["SessionStart", "UserPromptSubmit", "PostToolUse"] {
            assert_eq!(
                additional_context_output(event, "remember the rules"),
                json!({
                    "hookSpecificOutput": {
                        "hookEventName": event,
                        "additionalContext": "remember the rules",
                    }
                }),
                "event {event}"
            );
        }
        for event in ["PreToolUse", "Stop", "Notification"] {
            assert_eq!(
                additional_context_output(event, "remember the rules"),
                json!({ "systemMessage": "remember the rules" }),
                "event {event}"
            );
        }
        assert_eq!(
            post_tool_failure_output("tests failed"),
            json!({ "hookSpecificOutput": {
                "hookEventName": "PostToolUseFailure",
                "additionalContext": "tests failed",
            } })
        );
        assert_eq!(
            additional_context_output("PostToolUseFailure", "tests failed"),
            post_tool_failure_output("tests failed")
        );
    }

    #[test]
    fn kern_hook_command_detection_is_token_based() {
        assert!(command_invokes_kern_hook("kern hook claude-code"));
        assert!(command_invokes_kern_hook(
            "\"C:\\Program Files\\Kern\\kern.exe\" hook claude-code"
        ));
        assert!(command_invokes_kern_hook(
            "/usr/local/bin/kern hook claude-code --x"
        ));
        assert!(command_invokes_kern_hook(
            "kern hook claude-code && notify-send done"
        ));
        assert!(command_invokes_kern_hook(
            "kern hook claude-code; ./my-notify.sh"
        ));
        assert!(!command_invokes_kern_hook("echo kern hook claude-code"));
        assert!(!command_invokes_kern_hook("notkern hook claude-code"));
        assert!(!command_invokes_kern_hook("kern hook other"));
        assert!(!command_invokes_kern_hook("kern"));
        assert!(!command_invokes_kern_hook("kern && hook claude-code"));

        assert!(command_is_exact_kern_hook("kern hook claude-code"));
        assert!(command_is_exact_kern_hook(
            "\"C:\\Program Files\\Kern\\kern.exe\" hook claude-code"
        ));
        assert!(command_is_exact_kern_hook(
            "  /usr/local/bin/kern hook claude-code  "
        ));
        assert!(!command_is_exact_kern_hook(
            "/usr/local/bin/kern hook claude-code --x"
        ));
        assert!(!command_is_exact_kern_hook(
            "kern hook claude-code && notify-send done"
        ));
        assert!(!command_is_exact_kern_hook(
            "kern hook claude-code; ./my-notify.sh"
        ));
        assert!(!command_is_exact_kern_hook("echo kern hook claude-code"));
        assert!(!command_is_exact_kern_hook("kern hook claude-code2"));
    }

    #[test]
    fn hook_settings_snippet_shape() {
        let snippet = hook_settings_snippet("kern");
        let hooks = snippet["hooks"].as_object().expect("hooks object");

        let pre_tool = hooks["PreToolUse"].as_array().expect("PreToolUse array");
        assert_eq!(pre_tool.len(), 1);
        assert_eq!(
            pre_tool[0]["matcher"],
            "Bash|PowerShell|Edit|Write|MultiEdit|NotebookEdit"
        );
        let pre_hooks = pre_tool[0]["hooks"].as_array().expect("PreToolUse hooks");
        assert_eq!(pre_hooks.len(), 1);
        assert_eq!(pre_hooks[0]["type"], "command");
        assert_eq!(pre_hooks[0]["command"], "kern hook claude-code");
        assert_eq!(pre_hooks[0]["timeout"], 10);

        for event in ["PostToolUse", "PostToolUseFailure"] {
            let entries = hooks[event].as_array().expect("event entries");
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0]["matcher"], "Bash|PowerShell", "{event} matcher");
            let event_hooks = entries[0]["hooks"].as_array().expect("event hooks");
            assert_eq!(event_hooks.len(), 1);
            assert_eq!(event_hooks[0]["type"], "command");
            assert_eq!(event_hooks[0]["command"], "kern hook claude-code");
            assert_eq!(event_hooks[0]["timeout"], 10);
        }

        for event in ["SessionStart", "UserPromptSubmit", "Stop", "SessionEnd"] {
            let entries = hooks[event].as_array().expect("event entries");
            assert_eq!(entries.len(), 1);
            assert!(entries[0].get("matcher").is_none(), "{event} has matcher");
            let event_hooks = entries[0]["hooks"].as_array().expect("event hooks");
            assert_eq!(event_hooks.len(), 1);
            assert_eq!(event_hooks[0]["type"], "command");
            assert_eq!(event_hooks[0]["command"], "kern hook claude-code");
            assert_eq!(event_hooks[0]["timeout"], 10);
        }
        assert_eq!(hooks.len(), 7);

        insta::assert_json_snapshot!(snippet);
    }

    #[test]
    fn hook_settings_snippet_trims_command() {
        let snippet = hook_settings_snippet("  kern --profile dev  ");
        assert_eq!(
            snippet["hooks"]["PreToolUse"][0]["hooks"][0]["command"],
            "kern --profile dev hook claude-code"
        );
    }

    #[test]
    fn mcp_config_snippet_shape() {
        let snippet = mcp_config_snippet("kern.exe");
        assert_eq!(
            snippet,
            json!({
                "mcpServers": {
                    "kern": {
                        "type": "stdio",
                        "command": "kern.exe",
                        "args": ["mcp"],
                    }
                }
            })
        );
        insta::assert_json_snapshot!(mcp_config_snippet("kern"));
    }
}
