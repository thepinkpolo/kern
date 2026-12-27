use std::fs;
use std::path::PathBuf;

use kern_adapter_claude_code::{
    additional_context_output, command_invokes_kern_hook, normalize_event,
    post_tool_failure_output, pre_tool_use_output, PreToolDecision,
};
use kern_protocol::event::EventKind;
use serde_json::{json, Value};

fn fixture(name: &str) -> Value {
    let path: PathBuf = [env!("CARGO_MANIFEST_DIR"), "tests", "fixtures", name]
        .iter()
        .collect();
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("failed to read fixture {}: {err}", path.display()));
    serde_json::from_str(&text)
        .unwrap_or_else(|err| panic!("fixture {} is not valid JSON: {err}", path.display()))
}

#[test]
fn documented_payload_fixtures_normalize_to_expected_events() {
    let start = normalize_event(&fixture("session_start.json")).unwrap();
    assert_eq!(start.harness, "claude-code");
    assert_eq!(start.session_id.as_deref(), Some("fixture-session-1"));
    match start.event {
        EventKind::SessionStart { source, model, .. } => {
            assert_eq!(source.as_deref(), Some("startup"));
            assert_eq!(model.as_deref(), Some("fixture-model-name"));
        }
        other => panic!("unexpected SessionStart event: {other:?}"),
    }

    let prompt = normalize_event(&fixture("user_prompt_submit.json")).unwrap();
    match prompt.event {
        EventKind::UserPromptSubmit { prompt } => {
            assert_eq!(prompt, "where is authentication implemented?")
        }
        other => panic!("unexpected prompt event: {other:?}"),
    }

    let write = normalize_event(&fixture("pre_tool_use_write.json")).unwrap();
    match write.event {
        EventKind::PreToolUse {
            tool,
            input,
            tool_use_id,
        } => {
            assert_eq!(tool, "Write");
            assert_eq!(input["file_path"], ".env");
            assert_eq!(tool_use_id.as_deref(), Some("toolu_fixture_write_1"));
        }
        other => panic!("unexpected pre-tool event: {other:?}"),
    }

    let bash = normalize_event(&fixture("pre_tool_use_bash.json")).unwrap();
    match bash.event {
        EventKind::PreToolUse { tool, input, .. } => {
            assert_eq!(tool, "Bash");
            assert_eq!(input["command"], "git push origin main");
        }
        other => panic!("unexpected pre-tool event: {other:?}"),
    }

    let failure = normalize_event(&fixture("post_tool_use_failure.json")).unwrap();
    match failure.event {
        EventKind::PostToolUse {
            tool,
            input,
            output,
            failed,
            ..
        } => {
            assert_eq!(tool, "Bash");
            assert_eq!(input["command"], "cargo test");
            assert!(failed);
            assert_eq!(output, Some(json!("test failed: expected 3, got 4")));
        }
        other => panic!("unexpected failure event: {other:?}"),
    }

    let end = normalize_event(&fixture("session_end.json")).unwrap();
    match end.event {
        EventKind::SessionEnd { reason } => assert_eq!(reason.as_deref(), Some("other")),
        other => panic!("unexpected end event: {other:?}"),
    }
}

#[test]
fn schema_drift_and_malformed_payloads_degrade_without_panics() {
    // Unknown future event names become recoverable error events, not errors.
    let unknown = normalize_event(&fixture("schema_drift_unknown_event.json")).unwrap();
    match unknown.event {
        EventKind::Error {
            message,
            recoverable,
        } => {
            assert!(recoverable);
            assert!(message.contains("FutureHarnessEvent"));
        }
        other => panic!("unknown event should normalize to recoverable error: {other:?}"),
    }

    // Malformed optional fields degrade to defaults; unknown fields are ignored.
    let drifted = normalize_event(&fixture("schema_drift_malformed_optionals.json")).unwrap();
    assert_eq!(drifted.session_id, None);
    match drifted.event {
        EventKind::PreToolUse {
            tool,
            input,
            tool_use_id,
        } => {
            assert_eq!(tool, "Bash");
            assert_eq!(input, json!("legacy-string-input"));
            assert_eq!(tool_use_id, None);
        }
        other => panic!("drifted PreToolUse should still normalize: {other:?}"),
    }

    // Missing the required discriminant is a clear error; unknown names and
    // non-object payloads cannot panic.
    assert!(normalize_event(&fixture("missing_event_name.json")).is_err());
    assert!(normalize_event(&json!({"hook_event_name": "   "})).is_err());
    assert!(normalize_event(&json!("not-an-object")).is_err());
    assert!(normalize_event(&json!({"hook_event_name": 17})).is_err());
}

#[test]
fn output_builders_match_documented_hook_response_shapes() {
    assert!(pre_tool_use_output(&PreToolDecision::Allow).is_none());
    let deny = pre_tool_use_output(&PreToolDecision::Deny {
        reason: "blocked".into(),
    })
    .unwrap();
    assert_eq!(
        deny["hookSpecificOutput"],
        json!({
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": "blocked"
        })
    );
    let ask = pre_tool_use_output(&PreToolDecision::Ask {
        reason: "approval".into(),
    })
    .unwrap();
    assert_eq!(ask["hookSpecificOutput"]["permissionDecision"], "ask");

    for event in ["SessionStart", "UserPromptSubmit", "PostToolUse"] {
        let output = additional_context_output(event, "context-data");
        assert_eq!(output["hookSpecificOutput"]["hookEventName"], event);
        assert_eq!(
            output["hookSpecificOutput"]["additionalContext"],
            "context-data"
        );
    }
    let fallback = additional_context_output("Stop", "context-data");
    assert_eq!(fallback, json!({ "systemMessage": "context-data" }));
    assert_eq!(
        post_tool_failure_output("retry hint"),
        json!({ "hookSpecificOutput": {
            "hookEventName": "PostToolUseFailure",
            "additionalContext": "retry hint",
        } })
    );
}

#[test]
fn hook_command_detection_accepts_generated_commands_and_rejects_lookalikes() {
    assert!(command_invokes_kern_hook("kern hook claude-code"));
    assert!(command_invokes_kern_hook(
        "\"C:\\Program Files\\Kern\\kern.exe\" hook claude-code"
    ));
    assert!(!command_invokes_kern_hook("echo kern hook claude-code"));
    assert!(!command_invokes_kern_hook("other hook claude-code"));
}
