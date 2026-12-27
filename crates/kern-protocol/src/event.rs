//! Universal Hook Protocol event envelope, event kinds and tool action mapping.

use serde::{Deserialize, Serialize};

use kern_core::action::{normalize_rel_path, ActionKind};
use kern_core::ids::{new_id, now_rfc3339};
use kern_core::{KernError, Result};

/// Version of the Universal Hook Protocol event schema.
pub const EVENT_SCHEMA_VERSION: &str = "1.0";

/// Versioned envelope wrapping a single normalized harness event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventEnvelope {
    pub schema_version: String,
    pub id: String,
    pub ts: String,
    pub harness: String,
    pub session_id: Option<String>,
    pub event: EventKind,
}

impl EventEnvelope {
    /// Create a new envelope with the current schema version, a fresh event id
    /// and the current UTC timestamp.
    pub fn new(harness: impl Into<String>, session_id: Option<String>, event: EventKind) -> Self {
        Self {
            schema_version: EVENT_SCHEMA_VERSION.to_string(),
            id: new_id("evt"),
            ts: now_rfc3339(),
            harness: harness.into(),
            session_id,
            event,
        }
    }

    /// Check the protocol invariants every persisted or forwarded envelope
    /// must satisfy.
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != EVENT_SCHEMA_VERSION {
            return Err(KernError::InvalidInput(format!(
                "unsupported event schema version `{}` (expected `{EVENT_SCHEMA_VERSION}`)",
                self.schema_version
            )));
        }
        if self.harness.trim().is_empty() {
            return Err(KernError::InvalidInput(
                "event envelope harness must not be empty".to_string(),
            ));
        }
        Ok(())
    }
}

/// Normalized lifecycle events shared by every Kern harness adapter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EventKind {
    SessionStart {
        source: Option<String>,
        cwd: Option<String>,
        transcript_path: Option<String>,
        model: Option<String>,
    },
    SessionEnd {
        reason: Option<String>,
    },
    UserPromptSubmit {
        prompt: String,
    },
    PreToolUse {
        tool: String,
        input: serde_json::Value,
        tool_use_id: Option<String>,
    },
    PostToolUse {
        tool: String,
        input: serde_json::Value,
        tool_use_id: Option<String>,
        output: Option<serde_json::Value>,
        failed: bool,
    },
    PreCompact {
        trigger: Option<String>,
    },
    Stop {
        reason: Option<String>,
    },
    Notification {
        message: String,
    },
    Error {
        message: String,
        recoverable: bool,
    },
    TaskUpdate {
        task_id: String,
        status: String,
        note: Option<String>,
    },
    FileChanged {
        path: String,
    },
}

/// Policy-relevant action inferred from a harness tool invocation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolAction {
    pub kind: ActionKind,
    pub target: String,
}

const SHELL_TOOLS: &[&str] = &[
    "Bash",
    "bash",
    "PowerShell",
    "powershell",
    "pwsh",
    "shell",
    "run_command",
    "execute_command",
    "command",
    "terminal",
    "exec",
    "run_shell_command",
];

const WRITE_TOOLS: &[&str] = &[
    "Write",
    "Edit",
    "MultiEdit",
    "NotebookEdit",
    "write_file",
    "edit_file",
    "create_file",
    "replace_in_file",
    "str_replace_editor",
    "str_replace",
    "apply_patch",
];

const DELETE_TOOLS: &[&str] = &["Delete", "delete_file", "remove_file", "rm", "delete_path"];

const PATH_FIELDS: &[&str] = &["file_path", "path", "target_file", "notebook_path"];
const PATCH_FIELDS: &[&str] = &["patch", "input", "diff"];
const DEPLOY_TARGET_FIELDS: &[&str] = &["target", "environment", "command"];

/// Map a harness tool call to the deterministic policy action it represents.
///
/// Read-only and unknown tools (including all `mcp__*` tools) return `None`.
/// Recognized mutating tools always return `Some`, even when a target cannot
/// be extracted (the target is then empty) so policies cannot be bypassed by
/// malformed input. Path targets are normalized to project-relative
/// forward-slash paths.
pub fn tool_action(tool: &str, input: &serde_json::Value) -> Option<ToolAction> {
    if SHELL_TOOLS.contains(&tool) {
        return Some(ToolAction {
            kind: ActionKind::Command,
            target: shell_target(input).unwrap_or_default(),
        });
    }

    if WRITE_TOOLS.contains(&tool) {
        let mut target = path_target(input);
        if target.is_none() && tool == "apply_patch" {
            target = patch_path(input);
        }
        return Some(ToolAction {
            kind: ActionKind::FileWrite,
            target: target.unwrap_or_default(),
        });
    }

    if DELETE_TOOLS.contains(&tool) {
        return Some(ToolAction {
            kind: ActionKind::FileDelete,
            target: path_target(input).unwrap_or_default(),
        });
    }

    if tool.to_ascii_lowercase().starts_with("deploy") {
        let target = DEPLOY_TARGET_FIELDS
            .iter()
            .find_map(|key| non_empty_str(input, key))
            .map(str::to_string)
            .unwrap_or_else(|| tool.to_string());
        return Some(ToolAction {
            kind: ActionKind::Deploy,
            target,
        });
    }

    None
}

/// Trimmed, non-empty string field from a JSON object.
fn non_empty_str<'a>(input: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    input
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// Shell command text from `command`, a nested `command` argument array, or
/// the `cmd` / `CommandLine` fallbacks.
fn shell_target(input: &serde_json::Value) -> Option<String> {
    if let Some(serde_json::Value::String(command)) = input.get("command") {
        let trimmed = command.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    if let Some(serde_json::Value::Array(parts)) = input.get("command") {
        let joined = parts
            .iter()
            .filter_map(serde_json::Value::as_str)
            .collect::<Vec<_>>()
            .join(" ");
        let trimmed = joined.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    ["cmd", "CommandLine"]
        .iter()
        .find_map(|key| non_empty_str(input, key))
        .map(str::to_string)
}

/// Normalized project-relative path target from common file tool fields.
fn path_target(input: &serde_json::Value) -> Option<String> {
    PATH_FIELDS
        .iter()
        .find_map(|key| non_empty_str(input, key))
        .map(normalize_rel_path)
}

/// Extract the first target path from a patch payload.
///
/// Recognizes codex/OpenAI-style `*** Update File: <path>` and
/// `*** Add File: <path>` headers as well as git unified-diff `+++ b/<path>`
/// headers.
fn patch_path(input: &serde_json::Value) -> Option<String> {
    let candidates: Vec<&str> = match input {
        serde_json::Value::String(text) => vec![text.as_str()],
        serde_json::Value::Object(_) => PATCH_FIELDS
            .iter()
            .filter_map(|key| non_empty_str(input, key))
            .collect(),
        _ => Vec::new(),
    };
    for text in candidates {
        for line in text.lines() {
            let line = line.trim_end();
            let rest = line
                .strip_prefix("*** Update File:")
                .or_else(|| line.strip_prefix("*** Add File:"))
                .or_else(|| line.strip_prefix("+++ b/"));
            if let Some(rest) = rest {
                let path = rest.split('\t').next().unwrap_or(rest).trim();
                if !path.is_empty() {
                    return Some(normalize_rel_path(path));
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn all_event_kinds() -> Vec<EventKind> {
        vec![
            EventKind::SessionStart {
                source: Some("startup".into()),
                cwd: Some("D:/work/proj".into()),
                transcript_path: Some("~/.claude/projects/p/s.jsonl".into()),
                model: Some("claude-sonnet-4-5".into()),
            },
            EventKind::SessionEnd {
                reason: Some("exit".into()),
            },
            EventKind::UserPromptSubmit {
                prompt: "fix the failing test".into(),
            },
            EventKind::PreToolUse {
                tool: "Bash".into(),
                input: json!({ "command": "cargo test" }),
                tool_use_id: Some("toolu_01".into()),
            },
            EventKind::PostToolUse {
                tool: "Bash".into(),
                input: json!({ "command": "cargo test" }),
                tool_use_id: Some("toolu_01".into()),
                output: Some(json!({ "stdout": "ok" })),
                failed: false,
            },
            EventKind::PreCompact {
                trigger: Some("auto".into()),
            },
            EventKind::Stop { reason: None },
            EventKind::Notification {
                message: "build finished".into(),
            },
            EventKind::Error {
                message: "boom".into(),
                recoverable: true,
            },
            EventKind::TaskUpdate {
                task_id: "task_01".into(),
                status: "in_progress".into(),
                note: Some("started".into()),
            },
            EventKind::FileChanged {
                path: "src/lib.rs".into(),
            },
        ]
    }

    #[test]
    fn event_kind_round_trips_with_type_tags() {
        let expected_tags = [
            "session_start",
            "session_end",
            "user_prompt_submit",
            "pre_tool_use",
            "post_tool_use",
            "pre_compact",
            "stop",
            "notification",
            "error",
            "task_update",
            "file_changed",
        ];
        let events = all_event_kinds();
        assert_eq!(events.len(), expected_tags.len());
        for (event, tag) in events.iter().zip(expected_tags) {
            let value = serde_json::to_value(event).unwrap();
            assert_eq!(value["type"], tag);
            let decoded: EventKind = serde_json::from_value(value).unwrap();
            assert_eq!(&decoded, event);
        }
    }

    #[test]
    fn event_kinds_snapshot() {
        insta::assert_json_snapshot!(all_event_kinds());
    }

    fn fixed_envelope() -> EventEnvelope {
        EventEnvelope {
            schema_version: EVENT_SCHEMA_VERSION.to_string(),
            id: "evt_0123456789ab".to_string(),
            ts: "2026-12-18T00:00:00Z".to_string(),
            harness: "claude-code".to_string(),
            session_id: Some("sess-123".to_string()),
            event: EventKind::PreToolUse {
                tool: "Bash".to_string(),
                input: json!({ "command": "cargo test" }),
                tool_use_id: Some("toolu_01".to_string()),
            },
        }
    }

    #[test]
    fn envelope_snapshot() {
        insta::assert_json_snapshot!(fixed_envelope());
    }

    #[test]
    fn envelope_round_trips_through_json() {
        let envelope = fixed_envelope();
        let text = serde_json::to_string_pretty(&envelope).unwrap();
        let decoded: EventEnvelope = serde_json::from_str(&text).unwrap();
        assert_eq!(decoded, envelope);
    }

    #[test]
    fn new_envelope_fills_metadata() {
        let envelope = EventEnvelope::new(
            "claude-code",
            Some("sess-1".into()),
            EventKind::Stop { reason: None },
        );
        assert_eq!(envelope.schema_version, EVENT_SCHEMA_VERSION);
        assert!(envelope.id.starts_with("evt_"));
        assert_eq!(envelope.id.len(), "evt_".len() + 12);
        assert!(envelope.ts.ends_with('Z'));
        assert_eq!(envelope.harness, "claude-code");
        assert_eq!(envelope.session_id.as_deref(), Some("sess-1"));
        envelope.validate().unwrap();

        let other = EventEnvelope::new("claude-code", None, EventKind::Stop { reason: None });
        assert_ne!(envelope.id, other.id);
    }

    #[test]
    fn validate_rejects_bad_schema_and_empty_harness() {
        let mut envelope = fixed_envelope();
        envelope.schema_version = "2.0".into();
        assert!(envelope.validate().is_err());

        let mut envelope = fixed_envelope();
        envelope.harness = "   ".into();
        assert!(envelope.validate().is_err());

        assert!(fixed_envelope().validate().is_ok());
    }

    fn action(kind: ActionKind, target: &str) -> Option<ToolAction> {
        Some(ToolAction {
            kind,
            target: target.to_string(),
        })
    }

    #[test]
    fn shell_tools_map_to_command() {
        let cases = [
            ("Bash", json!({ "command": "cargo test" }), "cargo test"),
            ("bash", json!({ "command": "ls -la" }), "ls -la"),
            (
                "PowerShell",
                json!({ "command": "Remove-Item -Recurse -Force C:\\" }),
                "Remove-Item -Recurse -Force C:\\",
            ),
            (
                "powershell",
                json!({ "command": "Set-Content -Path .env -Value x" }),
                "Set-Content -Path .env -Value x",
            ),
            (
                "pwsh",
                json!({ "command": "echo x > .env" }),
                "echo x > .env",
            ),
            ("shell", json!({ "cmd": "git status" }), "git status"),
            (
                "run_command",
                json!({ "CommandLine": "npm run build" }),
                "npm run build",
            ),
            (
                "execute_command",
                json!({ "command": ["git", "commit", "-m", "msg"] }),
                "git commit -m msg",
            ),
            ("command", json!({ "command": "echo hi" }), "echo hi"),
            ("terminal", json!({ "command": ["pwd"] }), "pwd"),
            ("exec", json!({ "command": "make" }), "make"),
            ("run_shell_command", json!({ "cmd": "dir" }), "dir"),
        ];
        for (tool, input, expected) in cases {
            assert_eq!(
                tool_action(tool, &input),
                action(ActionKind::Command, expected),
                "tool {tool}"
            );
        }

        // A recognized shell tool without a command still yields Command.
        assert_eq!(
            tool_action("Bash", &json!({})),
            action(ActionKind::Command, "")
        );
        assert_eq!(
            tool_action("Bash", &json!({ "command": "   " })),
            action(ActionKind::Command, "")
        );
        // A blank `command` falls through to `cmd`.
        assert_eq!(
            tool_action("Bash", &json!({ "command": "", "cmd": "echo fallback" })),
            action(ActionKind::Command, "echo fallback")
        );
    }

    #[test]
    fn write_tools_map_to_file_write_with_normalized_paths() {
        let cases = [
            (
                "Write",
                json!({ "file_path": "./src\\main.rs" }),
                "src/main.rs",
            ),
            ("Edit", json!({ "file_path": "src/lib.rs" }), "src/lib.rs"),
            (
                "MultiEdit",
                json!({ "path": ".\\docs\\guide.md" }),
                "docs/guide.md",
            ),
            (
                "NotebookEdit",
                json!({ "notebook_path": "/notebooks/demo.ipynb" }),
                "notebooks/demo.ipynb",
            ),
            (
                "write_file",
                json!({ "target_file": "src/new.rs" }),
                "src/new.rs",
            ),
            ("edit_file", json!({ "path": "src/a.rs" }), "src/a.rs"),
            (
                "create_file",
                json!({ "file_path": "src/b.rs" }),
                "src/b.rs",
            ),
            ("replace_in_file", json!({ "path": "src/c.rs" }), "src/c.rs"),
            (
                "str_replace_editor",
                json!({ "path": "src/d.rs" }),
                "src/d.rs",
            ),
            (
                "str_replace",
                json!({ "file_path": "src/e.rs" }),
                "src/e.rs",
            ),
        ];
        for (tool, input, expected) in cases {
            assert_eq!(
                tool_action(tool, &input),
                action(ActionKind::FileWrite, expected),
                "tool {tool}"
            );
        }
    }

    #[test]
    fn apply_patch_extracts_path_from_patch_text() {
        let update = json!({
            "patch": "*** Begin Patch\n*** Update File: ./src/lib.rs\n@@\n-old\n+new\n*** End Patch"
        });
        assert_eq!(
            tool_action("apply_patch", &update),
            action(ActionKind::FileWrite, "src/lib.rs")
        );

        let add = json!({
            "input": "*** Begin Patch\n*** Add File: docs/new.md\n+hello\n*** End Patch"
        });
        assert_eq!(
            tool_action("apply_patch", &add),
            action(ActionKind::FileWrite, "docs/new.md")
        );

        let diff = json!({
            "diff": "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1 @@\n"
        });
        assert_eq!(
            tool_action("apply_patch", &diff),
            action(ActionKind::FileWrite, "src/a.rs")
        );

        let raw = Value::String(
            "*** Begin Patch\n*** Update File: .\\crates\\x.rs\n*** End Patch".to_string(),
        );
        assert_eq!(
            tool_action("apply_patch", &raw),
            action(ActionKind::FileWrite, "crates/x.rs")
        );

        assert_eq!(
            tool_action("apply_patch", &json!({ "patch": "no header here" })),
            action(ActionKind::FileWrite, "")
        );
    }

    #[test]
    fn delete_tools_map_to_file_delete() {
        let cases = [
            (
                "Delete",
                json!({ "file_path": ".\\src\\old.rs" }),
                "src/old.rs",
            ),
            ("delete_file", json!({ "path": "tmp/a.txt" }), "tmp/a.txt"),
            (
                "remove_file",
                json!({ "target_file": "tmp/b.txt" }),
                "tmp/b.txt",
            ),
            ("rm", json!({ "path": "tmp/c.txt" }), "tmp/c.txt"),
            ("delete_path", json!({ "path": "tmp/d" }), "tmp/d"),
        ];
        for (tool, input, expected) in cases {
            assert_eq!(
                tool_action(tool, &input),
                action(ActionKind::FileDelete, expected),
                "tool {tool}"
            );
        }
    }

    #[test]
    fn deploy_tools_map_to_deploy() {
        assert_eq!(
            tool_action("deploy", &json!({ "target": "staging" })),
            action(ActionKind::Deploy, "staging")
        );
        assert_eq!(
            tool_action("DeployProduction", &json!({ "environment": "production" })),
            action(ActionKind::Deploy, "production")
        );
        assert_eq!(
            tool_action("deploy_frontend", &json!({ "command": "vercel --prod" })),
            action(ActionKind::Deploy, "vercel --prod")
        );
        assert_eq!(
            tool_action("DEPLOY", &json!({})),
            action(ActionKind::Deploy, "DEPLOY")
        );
        assert_eq!(
            tool_action("deploy_web", &json!({ "target": "  " })),
            action(ActionKind::Deploy, "deploy_web")
        );
    }

    #[test]
    fn non_mutating_and_unknown_tools_return_none() {
        for tool in [
            "Read",
            "read",
            "Grep",
            "Glob",
            "WebFetch",
            "Task",
            "mcp__github__create_issue",
            "mcp__fs__write_file",
            "unknown_tool",
        ] {
            assert_eq!(
                tool_action(tool, &json!({ "command": "rm -rf /", "file_path": "x" })),
                None,
                "tool {tool}"
            );
        }
    }

    #[test]
    fn tool_action_serializes_to_expected_json() {
        let action = ToolAction {
            kind: ActionKind::FileWrite,
            target: "src/lib.rs".to_string(),
        };
        assert_eq!(
            serde_json::to_value(&action).unwrap(),
            json!({ "kind": "file_write", "target": "src/lib.rs" })
        );
    }
}
