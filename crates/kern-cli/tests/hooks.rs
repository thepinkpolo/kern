//! End-to-end behaviour of the automatic Claude Code hooks.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{json, Value};

struct Env {
    _temp: tempfile::TempDir,
    project: PathBuf,
    home: PathBuf,
}

impl Env {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        fs::create_dir_all(project.join("src")).unwrap();
        fs::write(
            project.join("src/invoice.js"),
            "export function calculateInvoiceTax(a) { return a * 0.2 }\n",
        )
        .unwrap();
        let env = Self {
            home: temp.path().join("home"),
            project,
            _temp: temp,
        };
        env.kern(&["init"], None);
        env
    }

    fn kern(&self, args: &[&str], stdin: Option<&str>) -> String {
        let mut child = Command::new(env!("CARGO_BIN_EXE_kern"))
            .args(args)
            .current_dir(&self.project)
            .env("KERN_HOME", &self.home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.unwrap_or_default().as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    /// Run one hook event; `Value::Null` means the hook stayed silent.
    fn hook(&self, session: &str, event: &str, extra: Value) -> Value {
        let mut payload = json!({"hook_event_name": event, "session_id": session, "cwd": "."});
        for (key, value) in extra.as_object().unwrap() {
            payload[key] = value.clone();
        }
        let out = self.kern(&["hook", "claude-code"], Some(&payload.to_string()));
        if out.trim().is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&out).unwrap()
        }
    }

    fn prompt(&self, session: &str, prompt: &str) -> Value {
        self.hook(session, "UserPromptSubmit", json!({ "prompt": prompt }))
    }

    fn transcript(&self, name: &str, context_tokens: u64) -> String {
        let path = self.project.parent().unwrap().join(name);
        let edited = self.project.join("src/invoice.js");
        let lines = [
            json!({"type":"user","message":{"content":"Round the tax per line, key sk-ant-REDACTED"}}),
            json!({"type":"assistant","message":{"id":"m1","model":"claude-haiku-5-5",
                "usage":{"input_tokens":10,"output_tokens":20,"cache_read_input_tokens":context_tokens,"cache_creation_input_tokens":0},
                "content":[{"type":"tool_use","id":"t1","name":"Edit","input":{"file_path":edited}},{"type":"text","text":"Rounding now happens per line."}]}}),
        ];
        fs::write(&path, format!("{}\n{}\n", lines[0], lines[1])).unwrap();
        path.to_string_lossy().into_owned()
    }
}

fn context(response: &Value) -> &str {
    response["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap_or_default()
}

#[test]
fn hooks_stay_silent_when_there_is_nothing_worth_saying() {
    let env = Env::new();
    let start = env.hook("s1", "SessionStart", json!({"source": "startup"}));
    assert_eq!(start, Value::Null);
    for chatter in ["merhaba", "devam et", "commit and push"] {
        assert_eq!(env.prompt("s1", chatter), Value::Null, "{chatter}");
    }
}

#[test]
fn explicit_rules_and_decisions_reach_later_sessions_once() {
    let env = Env::new();
    let saved = env.prompt("s1", "Kern kural: API anahtarları asla loglanmaz.");
    assert!(saved["systemMessage"].as_str().unwrap().contains("saved"));
    env.prompt("s1", "kern decision: invoice tax is rounded per line item.");
    for ordinary in [
        "Rule: of thumb question, why does this fail?",
        "Kural: bu metin yapıştırıldı",
        "kern rule of thumb: ordinary text here",
    ] {
        assert_eq!(env.prompt("s1", ordinary), Value::Null, "{ordinary}");
    }

    let start = env.hook("s2", "SessionStart", json!({"source": "startup"}));
    assert!(context(&start).contains("asla loglanmaz"));
    assert!(context(&start).contains("rounded per line"));
    assert!(context(&start).len() < 600);
    // Already injected at the start, so a matching prompt adds nothing about it.
    let later = env.prompt("s2", "why is the invoice tax rounded this way");
    assert!(!context(&later).contains("rounded per line"));
    // A resumed conversation still contains the first injection.
    let resumed = env.hook("s2", "SessionStart", json!({"source": "resume"}));
    assert_eq!(resumed, Value::Null);
    // Compaction dropped it, so the rule returns.
    let compacted = env.hook("s2", "SessionStart", json!({"source": "compact"}));
    assert!(context(&compacted).contains("asla loglanmaz"));
}

#[test]
fn an_ended_session_is_handed_to_the_next_one_but_a_parallel_one_is_not() {
    let env = Env::new();
    let transcript = env.transcript("one.jsonl", 1_000);
    env.hook("s1", "SessionStart", json!({"source": "startup"}));
    env.hook("s1", "Stop", json!({ "transcript_path": transcript }));
    let parallel = env.hook("s2", "SessionStart", json!({"source": "startup"}));
    assert_eq!(parallel, Value::Null);
    env.hook(
        "s1",
        "SessionEnd",
        json!({ "transcript_path": transcript, "reason": "clear" }),
    );
    let next = env.hook("s3", "SessionStart", json!({"source": "clear"}));
    assert!(context(&next).contains("Round the tax per line"));
    assert!(context(&next).contains("src/invoice.js"));
    // Neither the handoff nor the stored state may carry the secret.
    assert!(!context(&next).contains("abcdefghijklmnop"));
    let database = env.project.join(".kern/state");
    for entry in fs::read_dir(database).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            let bytes = fs::read(&path).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            assert!(!text.contains("abcdefghijklmnop"), "{path:?}");
        }
    }
}

#[test]
fn the_guard_works_without_a_usable_database() {
    let env = Env::new();
    fs::write(env.project.join(".kern/state/kern.db"), "not a database").unwrap();
    let write = json!({"tool_name": "Write", "tool_input": {"file_path": ".env", "content": "x"}});
    let denied = env.hook("s1", "PreToolUse", write);
    assert_eq!(denied["hookSpecificOutput"]["permissionDecision"], "deny");
    let push = json!({"tool_name": "PowerShell", "tool_input": {"command": "git push"}});
    let asked = env.hook("s1", "PreToolUse", push);
    assert_eq!(asked["hookSpecificOutput"]["permissionDecision"], "ask");
}

#[test]
fn a_large_conversation_is_reported_to_the_developer_only_and_only_once() {
    let env = Env::new();
    let transcript = env.transcript("big.jsonl", 210_000);
    env.hook("s1", "Stop", json!({ "transcript_path": transcript }));
    let first = env.prompt("s1", "merhaba");
    assert!(first["systemMessage"].as_str().unwrap().contains("210k"));
    assert_eq!(context(&first), "");
    assert_eq!(env.prompt("s1", "merhaba"), Value::Null);
    let usage: Value =
        serde_json::from_str(&env.kern(&["--json", "usage", "sessions"], None)).unwrap();
    assert_eq!(usage[0]["requests"], 1);
    assert_eq!(usage[0]["cache_read_tokens"], 210_000);
}

#[test]
fn long_successful_logs_are_condensed_and_kept_in_full_on_disk() {
    let env = Env::new();
    let mut log = String::new();
    for index in 0..400 {
        log.push_str(&format!(
            "   Compiling dependency-number-{index} v1.0.{index}\n"
        ));
        if index == 200 {
            log.push_str("warning: unused variable `rate`\n --> src/tax.rs:7:9\n");
        }
    }
    log.push_str("    Finished `dev` profile in 41.2s\n");
    let event = |command: &str, response: Value| {
        env.hook(
            "s1",
            "PostToolUse",
            json!({"tool_name": "Bash", "tool_input": {"command": command}, "tool_response": response}),
        )
    };
    let response = json!({"stdout": log, "stderr": "note", "interrupted": false, "isImage": false});
    let result = event("cargo build", response.clone());
    let updated = &result["hookSpecificOutput"]["updatedToolOutput"];
    let text = updated["stdout"].as_str().unwrap();
    assert!(text.len() < log.len() / 2);
    assert!(text.contains("unused variable `rate`") && text.contains("src/tax.rs:7:9"));
    assert!(text.contains("Finished"));
    assert_eq!(updated["stderr"], "note");
    assert_eq!(updated["interrupted"], false);
    let saved = text.split("saved at ").nth(1).unwrap();
    let saved = saved.trim().trim_end_matches(']');
    assert_eq!(fs::read_to_string(Path::new(saved)).unwrap(), log);

    // Content the agent asked for is never shortened.
    assert_eq!(event("cat build.log", response.clone()), Value::Null);
    let mut unknown = response;
    unknown["futureField"] = json!(1);
    assert_eq!(event("cargo build", unknown), Value::Null);
}

#[test]
fn a_fresh_clone_works_from_its_first_session() {
    let env = Env::new();
    fs::remove_dir_all(env.project.join(".kern/state")).unwrap();
    env.hook("s1", "SessionStart", json!({"source": "startup"}));
    assert!(env.project.join(".kern/state/kern.db").is_file());
}
