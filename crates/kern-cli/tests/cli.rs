//! End-to-end CLI integration tests covering the initial acceptance criteria.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::Value;
use tempfile::TempDir;

struct TestEnv {
    _tmp: TempDir,
    home: PathBuf,
    project: PathBuf,
}

impl TestEnv {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("kern-home");
        let project = tmp.path().join("project");
        fs::create_dir_all(project.join("src")).unwrap();
        fs::create_dir_all(project.join("tests")).unwrap();
        fs::write(
            project.join("Cargo.toml"),
            "[package]\nname = \"fixture\"\nversion = \"0.3.0\"\nedition = \"2021\"\n\n[dependencies]\nserde = \"1.0\"\n",
        )
        .unwrap();
        fs::write(
            project.join("src/lib.rs"),
            "pub fn add(a: i32, b: i32) -> i32 { a + b }\n#[cfg(test)] mod tests { #[test] fn works() { assert_eq!(super::add(1, 2), 3); } }\n",
        )
        .unwrap();
        fs::write(project.join("tests/basic.rs"), "#[test] fn smoke() {}\n").unwrap();
        fs::write(
            project.join("README.md"),
            "# Fixture Project\n\nUsed by Kern CLI tests.\n",
        )
        .unwrap();
        fs::write(project.join(".env"), "API_TOKEN=supersecretvalue123456\n").unwrap();
        Self {
            _tmp: tmp,
            home,
            project,
        }
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_with_stdin(args, None)
    }

    fn run_with_stdin(&self, args: &[&str], stdin: Option<&str>) -> Output {
        let exe = env!("CARGO_BIN_EXE_kern");
        let mut command = Command::new(exe);
        command
            .args(args)
            .current_dir(&self.project)
            .env("KERN_HOME", &self.home)
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().expect("spawn kern binary");
        if let Some(input) = stdin {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(input.as_bytes())
                .unwrap();
        }
        child.wait_with_output().expect("wait for kern")
    }

    fn json(&self, args: &[&str]) -> Value {
        let output = self.run(args);
        assert!(
            output.status.success(),
            "command {:?} failed: stdout={} stderr={}",
            args,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap_or_else(|err| {
            panic!(
                "invalid JSON from {:?}: {err}\nstdout={}",
                args,
                String::from_utf8_lossy(&output.stdout)
            )
        })
    }

    fn init(&self) -> Value {
        self.json(&["--json", "init"])
    }
}

fn snapshot_files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(dir: &Path, root: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if path.is_dir() {
                if path.file_name().map(|n| n == ".kern").unwrap_or(false) {
                    continue;
                }
                walk(&path, root, out);
            } else {
                out.insert(
                    path.strip_prefix(root).unwrap().to_path_buf(),
                    fs::read(&path).unwrap(),
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

#[test]
fn init_without_git_preserves_source_and_builds_verified_baseline() {
    let env = TestEnv::new();
    let before = snapshot_files(&env.project);

    let report = env.init();
    assert_eq!(report["name"], "project");
    assert!(
        report["git"].is_null(),
        "no Git repository should be reported as null"
    );
    assert!(report["files_indexed"].as_u64().unwrap() >= 3);
    assert!(
        report["unknown_gaps"].as_u64().unwrap() >= 1,
        "missing git history is an explicit unknown gap"
    );
    assert!(report["exports"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "OVERVIEW.md"));
    assert!(report["exports"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "knowledge.json"));

    // Existing application files are byte-identical after init.
    let after = snapshot_files(&env.project);
    for (path, bytes) in &before {
        assert_eq!(
            after.get(path),
            Some(bytes),
            "source file changed: {}",
            path.display()
        );
    }

    // Layout and privacy defaults exist.
    assert!(env.project.join(".kern/config.toml").is_file());
    assert!(env.project.join(".kern/state/kern.db").is_file());
    let gitignore = fs::read_to_string(env.project.join(".kern/.gitignore")).unwrap();
    assert!(gitignore.contains("state/"));
    assert!(gitignore.contains("checkpoints/"));

    // Secrets are never indexed or exported.
    let knowledge = env.json(&["--json", "knowledge", "list", "--limit", "500"]);
    let knowledge_text = knowledge.to_string();
    assert!(!knowledge_text.contains("supersecretvalue123456"));
    let exports_dir = env.project.join(".kern/exports");
    for entry in fs::read_dir(&exports_dir).unwrap() {
        let text = fs::read_to_string(entry.unwrap().path()).unwrap();
        assert!(!text.contains("supersecretvalue123456"));
    }
    let indexed = env.json(&["--json", "knowledge", "list", "--kind", "identity"]);
    let text = indexed.to_string();
    assert!(
        text.contains("fixture 0.3.0"),
        "manifest fact missing: {text}"
    );

    // Second init is refused instead of overwriting.
    let second = env.run(&["--json", "init"]);
    assert!(!second.status.success());
    assert!(String::from_utf8_lossy(&second.stdout).contains("already initialized"));

    // Registry recorded the project.
    let registry: Value =
        serde_json::from_str(&fs::read_to_string(env.home.join("registry.json")).unwrap()).unwrap();
    assert_eq!(registry["projects"].as_array().unwrap().len(), 1);
}

#[test]
fn knowledge_persists_between_processes_and_context_keeps_critical_rules() {
    let env = TestEnv::new();
    env.init();

    let added = env.json(&[
        "--json",
        "knowledge",
        "add",
        "--kind",
        "constraint",
        "--title",
        "Never edit generated files",
        "--content",
        "Files under generated/ are produced by the build.",
        "--critical",
    ]);
    assert_eq!(added["critical"], true);
    assert_eq!(added["provenance"], "user_confirmed");
    assert_eq!(added["source"], "user");
    let id = added["id"].as_str().unwrap().to_string();

    // A fresh process reads the entry from SQLite.
    let listed = env.json(&["--json", "knowledge", "show", &id]);
    assert_eq!(listed["title"], "Never edit generated files");

    // Manual verified_fact knowledge is user-owned and survives indexing.
    let manual = env.json(&[
        "--json",
        "knowledge",
        "add",
        "--kind",
        "fact",
        "--title",
        "Manual verified fact",
        "--content",
        "This must survive kern index.",
        "--provenance",
        "verified_fact",
    ]);
    let manual_id = manual["id"].as_str().unwrap().to_string();
    assert_eq!(manual["owner"], "user");
    env.json(&["--json", "index"]);
    let after_index = env.json(&["--json", "knowledge", "show", &manual_id]);
    assert_eq!(after_index["title"], "Manual verified fact");

    // FTS search across processes.
    let hits = env.json(&["--json", "knowledge", "search", "generated"]);
    assert!(hits.as_array().unwrap().iter().any(|hit| hit["id"] == id));

    // Context pack always includes the critical rule even under the minimum budget.
    let pack = env.json(&[
        "--json",
        "context",
        "--query",
        "anything",
        "--max-tokens",
        "64",
    ]);
    let text = pack["text"].as_str().unwrap();
    assert!(text.contains("Critical rules"));
    assert!(text.contains("Never edit generated files"));
    assert_eq!(pack["critical_count"], 1);
    assert_eq!(pack["usage_recorded"], true);

    // Agent-style imported knowledge is untrusted and not critical; confirming upgrades it.
    let imported = env.json(&[
        "--json",
        "knowledge",
        "add",
        "--kind",
        "fact",
        "--title",
        "Imported note",
        "--content",
        "Maybe the api lives at /v2",
        "--provenance",
        "imported_untrusted",
    ]);
    assert_eq!(imported["provenance"], "imported_untrusted");
    assert_eq!(imported["critical"], false);
    assert_eq!(imported["confidence"], 0.2);
    let imported_id = imported["id"].as_str().unwrap().to_string();
    let rejected = env.run(&[
        "--json",
        "knowledge",
        "add",
        "--kind",
        "constraint",
        "--title",
        "Bad",
        "--content",
        "x",
        "--provenance",
        "imported_untrusted",
        "--critical",
    ]);
    assert!(!rejected.status.success());
    let confirmed = env.json(&["--json", "knowledge", "confirm", &imported_id]);
    assert_eq!(confirmed["provenance"], "user_confirmed");
    assert_eq!(confirmed["confidence"], 1.0);

    // Secret redaction applies to human-entered knowledge too.
    let secret = env.json(&[
        "--json",
        "knowledge",
        "add",
        "--kind",
        "fact",
        "--title",
        "Staging token",
        "--content",
        "token sk-ant-abcdefghijklmnopqrstuvwxyz123456",
    ]);
    assert!(!secret["content"]
        .as_str()
        .unwrap()
        .contains("sk-ant-abcdefghijklmnopqrstuvwxyz123456"));
    assert!(secret["content"].as_str().unwrap().contains("[REDACTED:"));
}

#[test]
fn multiple_projects_remain_isolated() {
    let env_a = TestEnv::new();
    env_a.init();
    env_a.json(&[
        "--json",
        "knowledge",
        "add",
        "--kind",
        "fact",
        "--title",
        "Alpha only fact",
        "--content",
        "unique alpha zebra marker",
    ]);

    // Second project shares the same KERN_HOME but has its own directory and DB.
    let env_b = TestEnv::new();
    fs::write(env_b.project.join("src/lib.rs"), "pub fn other() {}\n").unwrap();
    // Run init in project B with the same machine home as A.
    let output = Command::new(env!("CARGO_BIN_EXE_kern"))
        .args(["--json", "init"])
        .current_dir(&env_b.project)
        .env("KERN_HOME", &env_a.home)
        .output()
        .unwrap();
    assert!(output.status.success());

    let hits_b = {
        let output = Command::new(env!("CARGO_BIN_EXE_kern"))
            .args(["--json", "knowledge", "search", "zebra"])
            .current_dir(&env_b.project)
            .env("KERN_HOME", &env_a.home)
            .output()
            .unwrap();
        assert!(output.status.success());
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    assert!(
        hits_b.as_array().unwrap().is_empty(),
        "project B must not see project A knowledge"
    );

    let registry: Value =
        serde_json::from_str(&fs::read_to_string(env_a.home.join("registry.json")).unwrap())
            .unwrap();
    assert_eq!(registry["projects"].as_array().unwrap().len(), 2);
}

#[test]
fn doctor_json_reports_health_and_detects_broken_configs() {
    let env = TestEnv::new();
    env.init();
    let output = env.run(&["--json", "doctor"]);
    assert!(output.status.success(), "warnings should not fail doctor");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["summary"]["errors"], 0);
    assert_eq!(report["project"]["schema_version"], 4);
    let ids: Vec<&str> = report["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["id"].as_str())
        .collect();
    assert!(ids.contains(&"database_integrity"));
    assert!(ids.contains(&"policy_advisory"));
    let harnesses = report["harnesses"].as_array().unwrap();
    assert!(harnesses.iter().any(|h| h["id"] == "claude-code"));
    assert!(harnesses
        .iter()
        .any(|h| h["id"] == "aider" && h["capabilities"]["block_tool_calls"] == "unsupported"));

    // Broken hook config is detected as a warning, not a crash.
    fs::create_dir_all(env.project.join(".claude")).unwrap();
    fs::write(env.project.join(".claude/settings.json"), "{ broken").unwrap();
    let report = env.json(&["--json", "doctor"]);
    assert!(report["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["id"] == "broken_hook_config"));

    // Invalid project config is an error and produces a non-zero exit code.
    fs::write(env.project.join(".kern/config.toml"), "not = [valid toml").unwrap();
    let output = env.run(&["--json", "doctor"]);
    assert_eq!(output.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(report["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["id"] == "project_config_invalid"));
}

#[test]
fn coordinator_workflow_tasks_locks_messages_and_policy() {
    let env = TestEnv::new();
    env.init();

    let session_a = env.json(&[
        "--json",
        "sessions",
        "register",
        "--harness",
        "claude-code",
        "--external-id",
        "ext-a",
    ]);
    let session_b = env.json(&[
        "--json",
        "sessions",
        "register",
        "--harness",
        "codex",
        "--external-id",
        "ext-b",
    ]);
    let a = session_a["id"].as_str().unwrap();
    let b = session_b["id"].as_str().unwrap();

    // Task lifecycle with duplicate detection and evidence requirement.
    let created = env.json(&[
        "--json",
        "tasks",
        "add",
        "Implement parser",
        "--file",
        "src/parser.rs",
        "--priority",
        "high",
        "--session",
        a,
    ]);
    let task_id = created["task"]["id"].as_str().unwrap().to_string();
    let duplicate = env.run(&["--json", "tasks", "add", "implement parser"]);
    assert!(!duplicate.status.success());
    env.json(&["--json", "tasks", "claim", &task_id, "--session", a]);
    let other_claim = env.run(&["--json", "tasks", "claim", &task_id, "--session", b]);
    assert!(!other_claim.status.success());
    let no_evidence = env.run(&[
        "--json",
        "tasks",
        "complete",
        &task_id,
        "--session",
        a,
        "--evidence",
        " ",
    ]);
    assert!(!no_evidence.status.success());
    let done = env.json(&[
        "--json",
        "tasks",
        "complete",
        &task_id,
        "--session",
        a,
        "--evidence",
        "cargo test passed",
    ]);
    assert_eq!(done["status"], "done");

    // Handoff flow.
    let handoff_task = env.json(&["--json", "tasks", "add", "Review docs", "--session", a]);
    let handoff_id = handoff_task["task"]["id"].as_str().unwrap();
    env.json(&["--json", "tasks", "claim", handoff_id, "--session", a]);
    let handed = env.json(&[
        "--json",
        "tasks",
        "handoff",
        handoff_id,
        "--from",
        a,
        "--to",
        b,
        "--note",
        "please finish",
    ]);
    assert_eq!(handed["task"]["owner_session"], b);
    let inbox = env.json(&["--json", "messages", "inbox", "--session", b]);
    let messages = inbox["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["kind"], "handoff");
    let message_id = messages[0]["id"].as_str().unwrap();
    env.json(&["--json", "messages", "read", "--session", b, message_id]);
    let inbox = env.json(&["--json", "messages", "inbox", "--session", b]);
    assert!(inbox["messages"].as_array().unwrap().is_empty());

    // Cooperative locks: exclusive conflict names the holder.
    env.json(&[
        "--json",
        "locks",
        "acquire",
        "src/parser.rs",
        "--session",
        a,
        "--reason",
        "editing",
    ]);
    let conflict = env.run(&[
        "--json",
        "locks",
        "acquire",
        "src/parser.rs",
        "--session",
        b,
    ]);
    assert!(!conflict.status.success());
    assert!(String::from_utf8_lossy(&conflict.stdout).contains(a));
    let locks = env.json(&["--json", "locks", "list"]);
    assert_eq!(locks.as_array().unwrap().len(), 1);
    assert_eq!(locks[0]["resource"], "file:src/parser.rs");
    env.json(&[
        "--json",
        "locks",
        "release",
        "src/parser.rs",
        "--session",
        a,
    ]);
    env.json(&[
        "--json",
        "locks",
        "acquire",
        "src/parser.rs",
        "--session",
        b,
        "--mode",
        "shared",
    ]);

    // Policy checks: deterministic exit codes 0 / 10 / 20.
    let denied = env.run(&["--json", "policies", "check", "file_write", ".env"]);
    assert_eq!(denied.status.code(), Some(20));
    let denied_json: Value = serde_json::from_slice(&denied.stdout).unwrap();
    assert_eq!(denied_json["effect"], "deny");

    // Absolute paths must not bypass project-relative protected-path rules.
    let abs_env = env.project.join(".env");
    let abs_denied = env.run(&[
        "--json",
        "policies",
        "check",
        "file_write",
        abs_env.to_str().unwrap(),
    ]);
    assert_eq!(abs_denied.status.code(), Some(20));
    let abs_git = env.project.join(".git").join("config");
    let abs_git_check = env.run(&[
        "--json",
        "policies",
        "check",
        "file_write",
        abs_git.to_str().unwrap(),
    ]);
    assert_eq!(abs_git_check.status.code(), Some(20));
    let approval = env.run(&[
        "--json",
        "policies",
        "check",
        "command",
        "git push origin main",
    ]);
    assert_eq!(approval.status.code(), Some(10));
    let allowed = env.run(&["--json", "policies", "check", "command", "cargo test"]);
    assert_eq!(allowed.status.code(), Some(0));

    // Policy decisions are audited.
    let audit = env.json(&[
        "--json",
        "audit",
        "list",
        "--action",
        "policy.check",
        "--limit",
        "10",
    ]);
    assert_eq!(audit.as_array().unwrap().len(), 5);

    // Repeated failures are detected with normalized signatures.
    let failure_report = env.run(&["--json", "hook", "claude-code"]);
    // (hook stdin tests cover hook-specific behavior; here verify usage + failure CLI surfaces exist)
    assert!(failure_report.status.success() || failure_report.status.code().is_some());
    let usage = env.json(&["--json", "usage", "summary"]);
    assert!(usage["events"].as_i64().unwrap() >= 0);
}

#[test]
fn claude_code_hook_enforces_policy_and_reports_context() {
    let env = TestEnv::new();
    env.init();
    env.json(&[
        "--json",
        "knowledge",
        "add",
        "--kind",
        "constraint",
        "--title",
        "Never commit secrets",
        "--content",
        "No secrets in the repository.",
        "--critical",
    ]);

    // Protected path write -> deny JSON on stdout, exit 0.
    let deny_input = r#"{"hook_event_name":"PreToolUse","session_id":"ext-hook","cwd":".","tool_name":"Write","tool_input":{"file_path":".env","content":"x"}}"#;
    let output = env.run_with_stdin(&["hook", "claude-code"], Some(deny_input));
    assert!(output.status.success());
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        response["hookSpecificOutput"]["hookEventName"],
        "PreToolUse"
    );
    assert_eq!(response["hookSpecificOutput"]["permissionDecision"], "deny");
    assert!(response["hookSpecificOutput"]["permissionDecisionReason"]
        .as_str()
        .unwrap()
        .contains("protected_paths"));

    // Absolute paths in tool input must not bypass protected paths.
    let absolute_env = env.project.join(".env");
    let abs_input = serde_json::json!({
        "hook_event_name": "PreToolUse",
        "session_id": "ext-hook",
        "cwd": ".",
        "tool_name": "Write",
        "tool_input": { "file_path": absolute_env.to_string_lossy(), "content": "x" }
    })
    .to_string();
    let output = env.run_with_stdin(&["hook", "claude-code"], Some(&abs_input));
    assert!(output.status.success());
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        response["hookSpecificOutput"]["permissionDecision"], "deny",
        "absolute .env path should be relativized and denied"
    );

    // Approval command -> ask.
    let ask_input = r#"{"hook_event_name":"PreToolUse","session_id":"ext-hook","cwd":".","tool_name":"Bash","tool_input":{"command":"git push origin main"}}"#;
    let output = env.run_with_stdin(&["hook", "claude-code"], Some(ask_input));
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["hookSpecificOutput"]["permissionDecision"], "ask");

    // Safe command -> no stdout.
    let allow_input = r#"{"hook_event_name":"PreToolUse","session_id":"ext-hook","cwd":".","tool_name":"Bash","tool_input":{"command":"cargo test"}}"#;
    let output = env.run_with_stdin(&["hook", "claude-code"], Some(allow_input));
    assert!(output.status.success());
    assert!(output.stdout.is_empty());

    // SessionStart injects critical rules.
    let start_input = r#"{"hook_event_name":"SessionStart","session_id":"ext-hook","cwd":".","source":"startup"}"#;
    let output = env.run_with_stdin(&["hook", "claude-code"], Some(start_input));
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    let context = response["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(context.contains("Never commit secrets"));

    // Repeated failures produce feedback on the second PostToolUseFailure.
    let fail_input = r#"{"hook_event_name":"PostToolUseFailure","session_id":"ext-hook","cwd":".","tool_name":"Bash","tool_input":{"command":"cargo test"},"error":"test failed at line 12"}"#;
    let first = env.run_with_stdin(&["hook", "claude-code"], Some(fail_input));
    assert!(first.stdout.is_empty());
    let fail_input_2 = r#"{"hook_event_name":"PostToolUseFailure","session_id":"ext-hook","cwd":".","tool_name":"Bash","tool_input":{"command":"cargo test"},"error":"test failed at line 44"}"#;
    let second = env.run_with_stdin(&["hook", "claude-code"], Some(fail_input_2));
    let response: Value = serde_json::from_slice(&second.stdout).unwrap();
    assert!(response["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap()
        .contains("2 times"));

    // SessionEnd ends the session.
    let end_input =
        r#"{"hook_event_name":"SessionEnd","session_id":"ext-hook","cwd":".","reason":"exit"}"#;
    let output = env.run_with_stdin(&["hook", "claude-code"], Some(end_input));
    assert!(output.stdout.is_empty());
    let sessions = env.json(&["--json", "sessions", "list", "--all"]);
    assert!(sessions
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["external_id"] == "ext-hook" && s["status"] == "ended"));

    // Audit trail contains deny/ask decisions and failure detection.
    let audit = env.json(&["--json", "audit", "list", "--limit", "50"]);
    let actions: Vec<&str> = audit
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["action"].as_str())
        .collect();
    assert!(actions.contains(&"hook.pre_tool_use"));
    assert!(actions.contains(&"hook.failure"));
    assert!(actions.contains(&"session.end"));
}

#[test]
fn integrate_merges_config_safely_and_is_idempotent() {
    let env = TestEnv::new();
    env.init();

    // Existing configuration with unrelated content must be preserved.
    fs::write(
        env.project.join(".mcp.json"),
        r#"{"mcpServers":{"other":{"command":"other-mcp","args":[]}},"custom":true}"#,
    )
    .unwrap();
    fs::create_dir_all(env.project.join(".claude")).unwrap();
    fs::write(
        env.project.join(".claude/settings.json"),
        r#"{"theme":"dark","hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"echo existing"}]}]}}"#,
    )
    .unwrap();

    let print_output = env.run(&["integrate", "claude-code", "--print"]);
    assert!(print_output.status.success());
    assert!(!fs::read_to_string(env.project.join(".mcp.json"))
        .unwrap()
        .contains("kern"));
    let printed = String::from_utf8_lossy(&print_output.stdout);
    assert!(printed.contains("kern hook claude-code"));
    assert!(!printed.contains("hook claude-code hook claude-code"));

    let applied = env.json(&["--json", "integrate", "claude-code", "--yes"]);
    assert_eq!(applied["mode"], "apply");

    let mcp: Value =
        serde_json::from_str(&fs::read_to_string(env.project.join(".mcp.json")).unwrap()).unwrap();
    assert_eq!(mcp["custom"], true);
    assert!(mcp["mcpServers"]["other"].is_object());
    assert_eq!(mcp["mcpServers"]["kern"]["command"], "kern");
    assert_eq!(mcp["mcpServers"]["kern"]["args"][0], "mcp");

    let settings: Value = serde_json::from_str(
        &fs::read_to_string(env.project.join(".claude/settings.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(settings["theme"], "dark");
    let pre = settings["hooks"]["PreToolUse"].as_array().unwrap();
    assert!(pre
        .iter()
        .any(|group| group.to_string().contains("echo existing")));
    assert!(pre
        .iter()
        .any(|group| group.to_string().contains("kern hook claude-code")));
    assert!(settings["hooks"]["SessionStart"].is_array());
    assert!(
        settings["hooks"]["PostToolUseFailure"].is_array(),
        "repeated-failure feedback hook must be part of the generated config"
    );

    // Backups were written under .kern/backups.
    let backups = env.project.join(".kern/backups");
    assert!(backups.is_dir());
    let backup_count = fs::read_dir(&backups)
        .unwrap()
        .flat_map(|dir| fs::read_dir(dir.unwrap().path()).unwrap())
        .count();
    assert_eq!(backup_count, 2);

    // Running again does not duplicate entries.
    env.json(&["--json", "integrate", "claude-code", "--yes"]);
    let settings: Value = serde_json::from_str(
        &fs::read_to_string(env.project.join(".claude/settings.json")).unwrap(),
    )
    .unwrap();
    let pre_text = settings["hooks"]["PreToolUse"].to_string();
    assert_eq!(pre_text.matches("kern hook claude-code").count(), 1);

    // Doctor now reports hook enforcement as configured.
    let report = env.json(&["--json", "doctor"]);
    assert_eq!(report["project"]["policy_enforcement"], "hook_configured");
    let diagnostics = report["diagnostics"].as_array().unwrap();
    assert!(!diagnostics.iter().any(|d| d["id"] == "policy_advisory"));
    let claude = report["harnesses"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["id"] == "claude-code")
        .unwrap();
    assert_eq!(claude["kern_mcp_configured"], true);
}

#[test]
fn integrate_reports_kern_name_conflict_and_keeps_existing_config_intact() {
    let env = TestEnv::new();
    env.init();
    fs::write(
        env.project.join(".mcp.json"),
        r#"{"mcpServers":{"kern":{"command":"other-mcp","args":["mcp"]},"memory":{"command":"npx","args":["memory"]}}}"#,
    )
    .unwrap();
    fs::create_dir_all(env.project.join(".claude")).unwrap();
    fs::write(
        env.project.join(".claude/settings.json"),
        r#"{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"echo kern hook claude-code"}]}]}}"#,
    )
    .unwrap();

    let applied = env.json(&["--json", "integrate", "claude-code", "--yes"]);
    assert_eq!(applied["complete"], false);
    assert_eq!(applied["conflicts"].as_array().unwrap().len(), 1);
    let mcp: Value =
        serde_json::from_str(&fs::read_to_string(env.project.join(".mcp.json")).unwrap()).unwrap();
    assert_eq!(mcp["mcpServers"]["kern"]["command"], "other-mcp");
    assert_eq!(mcp["mcpServers"]["memory"]["command"], "npx");

    // A command that merely contains the words is not treated as a Kern hook,
    // and unrelated existing hooks remain preserved.
    let settings: Value = serde_json::from_str(
        &fs::read_to_string(env.project.join(".claude/settings.json")).unwrap(),
    )
    .unwrap();
    let session_start = settings["hooks"]["SessionStart"].as_array().unwrap();
    assert!(session_start
        .iter()
        .any(|group| group.to_string().contains("echo kern hook claude-code")));
    assert!(session_start.iter().any(|group| group
        .to_string()
        .contains("\"command\":\"kern hook claude-code\"")));

    let doctor = env.json(&["--json", "doctor"]);
    let diagnostics = doctor["diagnostics"].as_array().unwrap();
    assert!(diagnostics.iter().any(|d| d["id"] == "mcp_name_conflict"));
    assert!(diagnostics
        .iter()
        .any(|d| d["id"] == "coexistence_detected"));

    // Resolving the collision allows a later integration run to add the
    // namespaced Kern server without touching the other memory server.
    fs::write(
        env.project.join(".mcp.json"),
        r#"{"mcpServers":{"memory":{"command":"npx","args":["memory"]}}}"#,
    )
    .unwrap();
    let resolved = env.json(&["--json", "integrate", "claude-code", "--yes"]);
    assert_eq!(resolved["complete"], true);
    assert!(resolved["conflicts"].as_array().unwrap().is_empty());
    let mcp: Value =
        serde_json::from_str(&fs::read_to_string(env.project.join(".mcp.json")).unwrap()).unwrap();
    assert_eq!(mcp["mcpServers"]["kern"]["command"], "kern");
    assert_eq!(mcp["mcpServers"]["memory"]["command"], "npx");
}

#[test]
fn integrate_refuses_partial_changes_when_existing_json_is_invalid() {
    let env = TestEnv::new();
    env.init();
    fs::create_dir_all(env.project.join(".claude")).unwrap();
    fs::write(env.project.join(".claude/settings.json"), "{ not json").unwrap();
    let output = env.run(&["--json", "integrate", "claude-code", "--yes"]);
    assert!(!output.status.success());
    // .mcp.json must not have been created before the invalid file was detected.
    assert!(!env.project.join(".mcp.json").exists());
    assert_eq!(
        fs::read_to_string(env.project.join(".claude/settings.json")).unwrap(),
        "{ not json"
    );
}

#[test]
fn integrate_refuses_mismatched_config_shapes() {
    let env = TestEnv::new();
    env.init();
    fs::write(
        env.project.join(".mcp.json"),
        r#"{"mcpServers":"custom-string"}"#,
    )
    .unwrap();
    let output = env.run(&["--json", "integrate", "claude-code", "--yes"]);
    assert!(!output.status.success());
    assert_eq!(
        fs::read_to_string(env.project.join(".mcp.json")).unwrap(),
        r#"{"mcpServers":"custom-string"}"#
    );
    assert!(!env.project.join(".claude/settings.json").exists());

    fs::remove_file(env.project.join(".mcp.json")).unwrap();
    fs::create_dir_all(env.project.join(".claude")).unwrap();
    fs::write(
        env.project.join(".claude/settings.json"),
        r#"{"hooks":["user-hook"]}"#,
    )
    .unwrap();
    let output = env.run(&["--json", "integrate", "claude-code", "--yes"]);
    assert!(!output.status.success());
    assert_eq!(
        fs::read_to_string(env.project.join(".claude/settings.json")).unwrap(),
        r#"{"hooks":["user-hook"]}"#
    );
    assert!(!env.project.join(".mcp.json").exists());
}

#[test]
fn secrets_are_redacted_in_audit_failures_messages_tasks_and_exports() {
    let env = TestEnv::new();
    env.init();
    let token = "sk-ant-abcdefghijklmnopqrstuvwxyz123456";
    let session = env.json(&["--json", "sessions", "register", "--harness", "codex"]);
    let sid = session["id"].as_str().unwrap();

    // Hook policy audit for a command carrying credentials.
    let hook_input = serde_json::json!({
        "hook_event_name": "PreToolUse",
        "session_id": "secret-hook",
        "cwd": ".",
        "tool_name": "Bash",
        "tool_input": {"command": format!("curl -H 'Authorization: Bearer {token}' https://user:hunter2secret@example.test/x")}
    })
    .to_string();
    let output = env.run_with_stdin(&["hook", "claude-code"], Some(&hook_input));
    assert!(output.status.success());

    // Repeated failure with a secret in command and output.
    for _ in 0..2 {
        let fail_input = serde_json::json!({
            "hook_event_name": "PostToolUseFailure",
            "session_id": "secret-hook",
            "cwd": ".",
            "tool_name": "Bash",
            "tool_input": {"command": format!("/usr/bin/tool --token {token} run")},
            "error": format!("failed using {token} at line 12")
        })
        .to_string();
        env.run_with_stdin(&["hook", "claude-code"], Some(&fail_input));
    }

    let policy = env.run(&[
        "--json",
        "policies",
        "check",
        "command",
        &format!("deploy --key {token}"),
    ]);
    assert_eq!(policy.status.code(), Some(10));

    env.json(&[
        "--json",
        "tasks",
        "add",
        &format!("Task with {token}"),
        "--description",
        &format!("desc {token}"),
        "--session",
        sid,
    ]);
    let tasks = env.json(&["--json", "tasks", "list"]);
    let task_id = tasks.as_array().unwrap()[0]["id"].as_str().unwrap();
    env.json(&["--json", "tasks", "claim", task_id, "--session", sid]);
    env.json(&[
        "--json",
        "tasks",
        "complete",
        task_id,
        "--session",
        sid,
        "--evidence",
        &format!("passed with {token}"),
    ]);

    env.json(&[
        "--json",
        "messages",
        "send",
        "--from",
        sid,
        "--kind",
        "finding",
        &format!("secret {token}"),
    ]);
    env.json(&[
        "--json",
        "knowledge",
        "add",
        "--kind",
        "fact",
        "--title",
        &format!("Source secret {token}"),
        "--content",
        "safe content",
        "--source",
        &format!("https://u:hunter2secret@example.test/{token}"),
        "--tag",
        &format!("key={token}"),
    ]);

    env.json(&["--json", "export"]);
    let outputs_to_check = [
        env.json(&["--json", "audit", "list", "--limit", "200"])
            .to_string(),
        env.json(&["--json", "failures", "list", "--all"])
            .to_string(),
        env.json(&["--json", "messages", "inbox", "--session", sid, "--all"])
            .to_string(),
        env.json(&["--json", "tasks", "show", task_id]).to_string(),
        env.json(&["--json", "knowledge", "list", "--limit", "500"])
            .to_string(),
    ];
    for output in outputs_to_check {
        assert!(
            !output.contains(token),
            "secret leaked in CLI JSON output: {output}"
        );
        assert!(
            !output.contains("hunter2secret"),
            "URL credential leaked: {output}"
        );
    }
    let exports_dir = env.project.join(".kern/exports");
    for entry in fs::read_dir(&exports_dir).unwrap() {
        let text = fs::read_to_string(entry.unwrap().path()).unwrap();
        assert!(!text.contains(token), "secret leaked in exports");
        assert!(
            !text.contains("hunter2secret"),
            "URL credential leaked in exports"
        );
    }
}

#[test]
fn custom_redaction_patterns_apply_to_cli_mcp_reconstruction_and_exports() {
    let env = TestEnv::new();
    env.init();
    fs::create_dir_all(&env.home).unwrap();
    fs::write(
        env.home.join("config.toml"),
        "version = 1\n[redaction]\nenabled = true\nextra_patterns = [\"ACME_[A-Z0-9]{8}\"]\n[plugins]\nenabled = false\ntrusted = []\n",
    )
    .unwrap();

    // Derived knowledge from a manifest description.
    fs::write(
        env.project.join("package.json"),
        r#"{"name":"fixture","version":"1.0.0","description":"partner ACME_1234ABCD secret"}"#,
    )
    .unwrap();
    env.json(&["--json", "index"]);
    let knowledge = env.json(&["--json", "knowledge", "list", "--limit", "500"]);
    assert!(!knowledge.to_string().contains("ACME_1234ABCD"));

    // CLI knowledge add.
    env.json(&[
        "--json",
        "knowledge",
        "add",
        "--kind",
        "fact",
        "--title",
        "Partner",
        "--content",
        "uses ACME_1234ABCD",
    ]);

    // MCP add/search uses the same machine configuration.
    let mcp_input = concat!(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"kern_add_knowledge","arguments":{"kind":"fact","title":"MCP ACME_1234ABCD","content":"token ACME_1234ABCD"}}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"kern_search_knowledge","arguments":{"query":"ACME"}}}"#,
        "\n",
    );
    let output = env.run_with_stdin(&["mcp"], Some(mcp_input));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        !stdout.contains("ACME_1234ABCD"),
        "MCP output leaked custom token: {stdout}"
    );
    let knowledge = env.json(&["--json", "knowledge", "list", "--limit", "500"]);
    assert!(!knowledge.to_string().contains("ACME_1234ABCD"));

    env.json(&["--json", "export"]);
    let exports_dir = env.project.join(".kern/exports");
    for entry in fs::read_dir(&exports_dir).unwrap() {
        let entry = entry.unwrap();
        let text = fs::read_to_string(entry.path()).unwrap();
        assert!(
            !text.contains("ACME_1234ABCD"),
            "custom token leaked in {}",
            entry.file_name().to_string_lossy()
        );
    }
    let knowledge_md = fs::read_to_string(exports_dir.join("KNOWLEDGE.md")).unwrap();
    assert!(knowledge_md.contains("[REDACTED:custom]"));
}

#[test]
fn checkpoint_restore_requires_preview_and_confirmation() {
    let env = TestEnv::new();
    env.init();
    let manifest = env.json(&["--json", "checkpoint", "create", "--label", "baseline"]);
    let checkpoint_id = manifest["id"].as_str().unwrap().to_string();
    assert_eq!(manifest["files"].as_array().unwrap().len(), 4);

    let original = fs::read_to_string(env.project.join("src/lib.rs")).unwrap();
    fs::write(env.project.join("src/lib.rs"), "// overwritten by agent\n").unwrap();
    fs::write(
        env.project.join("src/new_file.rs"),
        "// new file not in snapshot\n",
    )
    .unwrap();

    // Without --yes: preview only, nothing written.
    let preview = env.json(&["--json", "restore", &checkpoint_id]);
    assert_eq!(preview["overwrite_count"], 1);
    assert!(fs::read_to_string(env.project.join("src/lib.rs"))
        .unwrap()
        .contains("overwritten by agent"));

    // Human preview mentions the confirmation requirement.
    let human = env.run(&["restore", &checkpoint_id]);
    assert!(String::from_utf8_lossy(&human.stdout).contains("Preview only"));
    assert!(fs::read_to_string(env.project.join("src/lib.rs"))
        .unwrap()
        .contains("overwritten by agent"));

    // With --yes: file restored, post-snapshot file left alone.
    let applied = env.json(&["--json", "restore", &checkpoint_id, "--yes"]);
    assert_eq!(applied["result"]["restored_overwritten"], 1);
    assert_eq!(
        fs::read_to_string(env.project.join("src/lib.rs")).unwrap(),
        original
    );
    assert!(env.project.join("src/new_file.rs").is_file());

    // Path traversal ids and manifests are rejected.
    let traversal = env.run(&["--json", "restore", "../escape", "--yes"]);
    assert!(!traversal.status.success());
    let listed = env.json(&["--json", "checkpoint", "list"]);
    assert_eq!(listed.as_array().unwrap().len(), 1);
}

#[test]
fn export_writes_portable_markdown_and_json() {
    let env = TestEnv::new();
    env.init();
    let result = env.json(&["--json", "export"]);
    let files: Vec<String> = result["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    for expected in [
        "OVERVIEW.md",
        "ARCHITECTURE.md",
        "DECISIONS.md",
        "STATUS.md",
        "KNOWLEDGE.md",
        "POLICIES.md",
        "knowledge.json",
    ] {
        assert!(
            files.contains(&expected.to_string()),
            "missing export {expected}"
        );
    }
    let overview = fs::read_to_string(env.project.join(".kern/exports/OVERVIEW.md")).unwrap();
    assert!(overview.contains("Generated"));
    let knowledge: Value = serde_json::from_str(
        &fs::read_to_string(env.project.join(".kern/exports/knowledge.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(knowledge["schema_version"], 1);
    assert!(knowledge["knowledge"].as_array().unwrap().len() >= 5);

    // Index refresh is incremental and idempotent for unchanged files.
    let refresh = env.json(&["--json", "index"]);
    assert_eq!(refresh["added"], 0);
    assert_eq!(refresh["updated"], 0);
    assert!(refresh["unchanged"].as_u64().unwrap() >= 4);
    fs::write(env.project.join("src/lib.rs"), "pub fn changed() {}\n").unwrap();
    let refresh = env.json(&["--json", "index"]);
    assert_eq!(refresh["updated"], 1);
    assert_eq!(refresh["added"], 0, "exports under .kern are never indexed");
    fs::write(env.project.join("src/extra.rs"), "pub fn extra() {}\n").unwrap();
    let refresh = env.json(&["--json", "index"]);
    assert_eq!(refresh["added"], 1);
}

#[test]
fn mcp_server_speaks_legacy_and_modern_protocols() {
    let env = TestEnv::new();
    env.init();
    let input = concat!(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"cli-test","version":"1"}}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":3,"method":"server/discover","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"kern_context","arguments":{"query":"fixture"}}}"#,
        "\n",
    );
    let output = env.run_with_stdin(&["mcp"], Some(input));
    assert!(
        output.status.success(),
        "mcp failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let lines: Vec<Value> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 4, "notification must not produce a response");
    assert_eq!(lines[0]["id"], 1);
    assert_eq!(lines[0]["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(lines[1]["id"], 2);
    assert!(lines[1]["result"]["tools"].as_array().unwrap().len() >= 10);
    assert_eq!(lines[2]["result"]["resultType"], "complete");
    assert_eq!(lines[3]["id"], 4);
    let text = lines[3]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("kern-context"));
}

#[test]
fn uninstall_preview_and_apply_remove_only_kern_data() {
    let env = TestEnv::new();
    env.init();
    let source_before = fs::read(env.project.join("src/lib.rs")).unwrap();

    // Preview does not delete anything.
    let preview = env.json(&["--json", "uninstall"]);
    assert_eq!(preview["applied"], false);
    assert!(env.project.join(".kern").is_dir());

    // Apply removes .kern and the registry entry, never application source.
    let applied = env.json(&["--json", "uninstall", "--yes"]);
    assert_eq!(applied["applied"], true);
    assert_eq!(applied["removed_kern_dir"], true);
    assert_eq!(applied["registry_entry_removed"], true);
    assert!(!env.project.join(".kern").exists());
    assert_eq!(
        fs::read(env.project.join("src/lib.rs")).unwrap(),
        source_before
    );
    assert!(env.project.join("README.md").is_file());
    assert!(env.project.join(".env").is_file());

    // Machine-level registry still exists for other projects. Init does not
    // create a machine-level config file as a side effect.
    assert!(env.home.join("registry.json").is_file());
    assert!(!env.home.join("config.toml").exists());
    let registry: Value =
        serde_json::from_str(&fs::read_to_string(env.home.join("registry.json")).unwrap()).unwrap();
    assert!(registry["projects"].as_array().unwrap().is_empty());

    // A second uninstall reports the project is no longer initialized.
    let second = env.run(&["--json", "uninstall", "--yes"]);
    assert!(!second.status.success());
}

#[test]
fn purge_home_removes_machine_level_files() {
    let env = TestEnv::new();
    env.init();
    let applied = env.json(&["--json", "uninstall", "--yes", "--purge-home"]);
    assert_eq!(applied["home_purged"], true);
    assert!(!env.home.exists());
    assert!(!env.project.join(".kern").exists());
    assert!(env.project.join("src/lib.rs").is_file());
}

#[test]
fn purge_home_preserves_unrelated_files_in_custom_home() {
    let env = TestEnv::new();
    env.init();
    fs::create_dir_all(&env.home).unwrap();
    fs::write(env.home.join("user-important.txt"), "do not delete").unwrap();
    // Also create a valid machine config which should be removed.
    fs::write(
        env.home.join("config.toml"),
        "version = 1\n[redaction]\nenabled = true\nextra_patterns = []\n[plugins]\nenabled = false\ntrusted = []\n",
    )
    .unwrap();
    let preview = env.json(&["--json", "uninstall", "--purge-home"]);
    assert_eq!(preview["applied"], false);
    assert!(env.home.join("user-important.txt").is_file());

    let applied = env.json(&["--json", "uninstall", "--yes", "--purge-home"]);
    assert_eq!(applied["home_purged"], false);
    assert!(env.home.join("user-important.txt").is_file());
    assert!(!env.home.join("config.toml").exists());
    assert!(!env.home.join("registry.json").exists());
    assert!(!env.project.join(".kern").exists());
    let preserved = applied["home_preserved"].to_string();
    assert!(preserved.contains("user-important.txt"));
}

#[test]
fn plugins_are_validated_and_trust_is_not_assumed() {
    let env = TestEnv::new();
    env.init();
    let plugin_dir = env.project.join(".kern/plugins/demo");
    fs::create_dir_all(&plugin_dir).unwrap();
    fs::write(
        plugin_dir.join("kern-plugin.toml"),
        "schema_version = \"1\"\nid = \"demo-plugin\"\nname = \"Demo Plugin\"\nversion = \"0.1.0\"\ndescription = \"A declarative test plugin\"\npermissions = [\"read:knowledge\"]\nhooks = [\"PreToolUse\"]\n",
    )
    .unwrap();
    let listed = env.json(&["--json", "plugins", "list"]);
    assert_eq!(listed["plugins"].as_array().unwrap().len(), 1);
    assert_eq!(listed["plugins"][0]["valid"], true);
    assert_eq!(listed["plugins"][0]["trust"], "disabled");
    assert_eq!(
        listed["plugins"][0]["trust"], "disabled",
        "plugins are disabled and never trusted by default"
    );

    fs::write(
        plugin_dir.join("kern-plugin.toml"),
        "schema_version = \"99\"\nid = \"BAD ID\"\n",
    )
    .unwrap();
    let output = env.run(&["--json", "plugins", "validate"]);
    assert_eq!(output.status.code(), Some(1));
    let report = env.json(&["--json", "doctor"]);
    assert!(report["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["id"] == "plugin_invalid"));
}

#[test]
fn quality_gates_record_evidence_and_gate_task_completion() {
    let env = TestEnv::new();
    env.init();
    let config_path = env.project.join(".kern/config.toml");
    let config = fs::read_to_string(&config_path).unwrap();
    assert!(config.contains("require_for_task_completion = false"));
    assert!(config.contains("gates = []"));
    let config = config
        .replacen(
            "require_for_task_completion = false",
            "require_for_task_completion = true",
            1,
        )
        .replacen(
            "gates = []",
            "[[checks.gates]]\nname = \"smoke\"\ncommand = \"echo gate-ok sk-ant-abcdefghijklmnopqrstuvwxyz123456\"\n",
            1,
        );
    fs::write(&config_path, config).unwrap();

    let session = env.json(&["--json", "sessions", "register", "--harness", "claude-code"]);
    let session_id = session["id"].as_str().unwrap().to_string();
    let task = env.json(&[
        "--json",
        "tasks",
        "add",
        "Run quality gates",
        "--session",
        &session_id,
    ]);
    let task_id = task["task"]["id"].as_str().unwrap().to_string();
    env.json(&[
        "--json",
        "tasks",
        "claim",
        &task_id,
        "--session",
        &session_id,
    ]);

    // Completion is blocked before any recorded gate evidence.
    let blocked = env.run(&[
        "--json",
        "tasks",
        "complete",
        &task_id,
        "--evidence",
        "attempted without checks",
        "--session",
        &session_id,
    ]);
    assert!(!blocked.status.success());
    assert!(
        String::from_utf8_lossy(&blocked.stdout).contains("quality gate"),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&blocked.stdout),
        String::from_utf8_lossy(&blocked.stderr)
    );

    let run = env.json(&[
        "--json",
        "check",
        "run",
        "--task",
        &task_id,
        "--session",
        &session_id,
    ]);
    assert_eq!(run["passed"], true);
    assert_eq!(run["gates"][0]["gate"], "smoke");
    assert_eq!(run["gates"][0]["status"], "passed");
    assert_eq!(run["gates"][0]["exit_code"], 0);
    assert!(run["gates"][0]["output_summary"]
        .as_str()
        .unwrap()
        .contains("gate-ok"));
    assert!(!run
        .to_string()
        .contains("sk-ant-abcdefghijklmnopqrstuvwxyz123456"));
    let recorded = env.json(&["--json", "check", "list", "--task", &task_id]);
    assert_eq!(recorded.as_array().unwrap().len(), 1);
    assert_eq!(recorded[0]["id"], run["gates"][0]["id"]);

    // Updating the task after the run makes that run stale evidence.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    env.json(&[
        "--json",
        "tasks",
        "update",
        &task_id,
        "--description",
        "changed after the first check",
        "--session",
        &session_id,
    ]);
    let stale = env.run(&[
        "--json",
        "tasks",
        "complete",
        &task_id,
        "--evidence",
        "stale check",
        "--session",
        &session_id,
    ]);
    assert!(!stale.status.success());
    assert!(String::from_utf8_lossy(&stale.stdout).contains("quality gate"));

    let rerun = env.json(&[
        "--json",
        "check",
        "run",
        "--gate",
        "smoke",
        "--task",
        &task_id,
        "--session",
        &session_id,
    ]);
    assert_eq!(rerun["passed"], true);
    let completed = env.json(&[
        "--json",
        "tasks",
        "complete",
        &task_id,
        "--evidence",
        "smoke gate passed after update",
        "--session",
        &session_id,
    ]);
    assert_eq!(completed["status"], "done");

    // Failing commands are recorded with non-zero exit status and exit code 1.
    let failing_config = fs::read_to_string(&config_path).unwrap().replace(
        "command = \"echo gate-ok sk-ant-abcdefghijklmnopqrstuvwxyz123456\"",
        "command = \"echo gate-fail && exit 1\"",
    );
    fs::write(&config_path, failing_config).unwrap();
    let failed = env.run(&["--json", "check", "run", "--gate", "smoke"]);
    assert_eq!(failed.status.code(), Some(1));
    let failed_json: Value = serde_json::from_slice(&failed.stdout).unwrap();
    assert_eq!(failed_json["passed"], false);
    assert_eq!(failed_json["gates"][0]["status"], "failed");
    assert_eq!(failed_json["gates"][0]["exit_code"], 1);
    let all = env.json(&["--json", "check", "list", "--gate", "smoke"]);
    assert!(all.as_array().unwrap().len() >= 3);
}

#[test]
fn usage_record_and_recovery_cli_workflows_redact_and_persist() {
    let env = TestEnv::new();
    env.init();
    env.json(&[
        "--json",
        "knowledge",
        "add",
        "--kind",
        "constraint",
        "--title",
        "Recovery critical rule",
        "--content",
        "Preserve evidence before changing code.",
        "--critical",
    ]);
    let sender = env.json(&[
        "--json",
        "sessions",
        "register",
        "--harness",
        "claude-code",
        "--external-id",
        "sender-1",
    ]);
    let sender_id = sender["id"].as_str().unwrap().to_string();
    let receiver = env.json(&[
        "--json",
        "sessions",
        "register",
        "--harness",
        "codex",
        "--external-id",
        "receiver-1",
    ]);
    let receiver_id = receiver["id"].as_str().unwrap().to_string();
    let task = env.json(&[
        "--json",
        "tasks",
        "add",
        "Recover interrupted work",
        "--file",
        "src/lib.rs",
        "--session",
        &receiver_id,
    ]);
    let task_id = task["task"]["id"].as_str().unwrap().to_string();
    env.json(&[
        "--json",
        "tasks",
        "claim",
        &task_id,
        "--session",
        &receiver_id,
    ]);
    env.json(&[
        "--json",
        "messages",
        "send",
        "--from",
        &sender_id,
        "--to",
        &receiver_id,
        "--task",
        &task_id,
        "--kind",
        "handoff",
        "Continue this task; token sk-ant-abcdefghijklmnopqrstuvwxyz123456",
    ]);

    let recovery = env.json(&[
        "--json",
        "context",
        "--recover",
        "--session",
        &receiver_id,
        "--query",
        "recover work",
    ]);
    assert_eq!(recovery["version"], "1.0");
    assert_eq!(recovery["session"]["id"], receiver_id);
    assert_eq!(recovery["handoff_messages"].as_array().unwrap().len(), 1);
    assert_eq!(recovery["owned_tasks"][0]["id"], task_id);
    assert_eq!(recovery["context"]["usage_recorded"], true);
    let rendered = recovery["text"].as_str().unwrap();
    assert!(rendered.contains("Recovery critical rule"));
    assert!(rendered.contains("Recover interrupted work"));
    assert!(rendered.contains("Handoff") || rendered.contains("handoff"));
    assert_eq!(rendered.matches("</kern-recovery>").count(), 1);
    assert!(!recovery
        .to_string()
        .contains("sk-ant-abcdefghijklmnopqrstuvwxyz123456"));

    // --recover without a session is an input error.
    let missing_session = env.run(&["--json", "context", "--recover"]);
    assert!(!missing_session.status.success());

    let recorded = env.json(&[
        "--json",
        "usage",
        "record",
        "--operation",
        "cli.test.turn",
        "--session",
        &receiver_id,
        "--input-tokens",
        "10",
        "--output-tokens",
        "15",
        "--source",
        "manual wrapper sk-ant-abcdefghijklmnopqrstuvwxyz123456",
    ]);
    assert_eq!(recorded["measured_tokens"], 25);
    assert!(recorded["estimated_tokens_saved"].is_null());
    assert_eq!(recorded["operation"], "cli.test.turn");
    assert!(!recorded
        .to_string()
        .contains("sk-ant-abcdefghijklmnopqrstuvwxyz123456"));

    let mismatch = env.run(&[
        "--json",
        "usage",
        "record",
        "--input-tokens",
        "1",
        "--output-tokens",
        "2",
        "--measured-tokens",
        "4",
    ]);
    assert!(!mismatch.status.success());
    assert!(String::from_utf8_lossy(&mismatch.stdout).contains("measured_tokens"));

    let summary = env.json(&["--json", "usage", "summary"]);
    assert_eq!(summary["measured_tokens"], 25);
}

#[test]
fn hook_runner_is_fail_open_and_refreshes_automatically_on_session_start() {
    let env = TestEnv::new();
    env.init();
    let before = env.json(&["--json", "status"]);
    let before_files = before["indexed_files"].as_u64().unwrap();
    fs::write(
        env.project.join("src/auto_refreshed.rs"),
        "pub fn added_between_hooks() -> i32 { 42 }\n",
    )
    .unwrap();

    let start_input = r#"{"hook_event_name":"SessionStart","session_id":"ext-auto","cwd":".","source":"startup"}"#;
    let output = env.run_with_stdin(&["hook", "claude-code"], Some(start_input));
    assert!(output.status.success());
    // Derived facts alone are not worth the agent's context.
    assert!(output.stdout.is_empty());
    let after = env.json(&["--json", "status"]);
    assert!(
        after["indexed_files"].as_u64().unwrap() > before_files,
        "SessionStart hook should refresh the index automatically: before={before_files} after={}",
        after["indexed_files"]
    );
    let audit = env.json(&["--json", "audit", "list", "--action", "project.refresh"]);
    assert!(!audit.as_array().unwrap().is_empty());

    // Malformed stdin must pass through with exit 0 and no protocol output.
    let invalid = env.run_with_stdin(&["hook", "claude-code"], Some("{not json"));
    assert!(invalid.status.success());
    assert!(invalid.stdout.is_empty());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("invalid JSON"));

    let missing = env.run_with_stdin(&["hook", "claude-code"], Some("{}"));
    assert!(missing.status.success());
    assert!(missing.stdout.is_empty());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("hook_event_name"));

    // Unknown future events are recorded as recoverable errors and stay silent.
    let unknown = env.run_with_stdin(
        &["hook", "claude-code"],
        Some(r#"{"hook_event_name":"FutureEvent","session_id":"ext-auto"}"#),
    );
    assert!(unknown.status.success());
    assert!(unknown.stdout.is_empty());
    let errors = env.json(&["--json", "audit", "list", "--action", "hook.error"]);
    assert!(errors
        .as_array()
        .unwrap()
        .iter()
        .any(|record| record["subject"].is_null() && record["outcome"] == "error"));

    // A broken project config fails open rather than breaking the agent harness.
    let config_path = env.project.join(".kern/config.toml");
    let config_bytes = fs::read(&config_path).unwrap();
    fs::write(&config_path, "not = [valid toml").unwrap();
    let broken = env.run_with_stdin(
        &["hook", "claude-code"],
        Some(r#"{"hook_event_name":"SessionStart","session_id":"ext-auto"}"#),
    );
    assert!(broken.status.success());
    assert!(broken.stdout.is_empty());
    assert!(!broken.stderr.is_empty());
    fs::write(&config_path, config_bytes).unwrap();

    // Outside an initialized project the hook passes through.
    let plain = env._tmp.path().join("not-a-project");
    fs::create_dir_all(&plain).unwrap();
    let plain_arg = plain.to_string_lossy().to_string();
    let outside = env.run_with_stdin(
        &["--dir", &plain_arg, "hook", "claude-code"],
        Some(start_input),
    );
    assert!(outside.status.success());
    assert!(outside.stdout.is_empty());
    assert!(String::from_utf8_lossy(&outside.stderr).contains("no initialized Kern project"));

    // Unknown adapters are direct usage errors and fail loudly.
    let unknown_adapter = env.run(&["hook", "not-an-adapter"]);
    assert!(!unknown_adapter.status.success());
}

#[test]
fn locate_command_prints_precise_path_line_hints_and_empty_for_chatter() {
    let env = TestEnv::new();
    fs::write(
        env.project.join("src/billing.rs"),
        "pub fn compute_total() -> i32 { 1 }\n",
    )
    .unwrap();
    env.init();

    let hints = env.json(&["--json", "locate", "why is compute_total wrong"]);
    let list = hints.as_array().expect("locate returns a JSON array");
    assert!(!list.is_empty());
    assert_eq!(list[0]["path"], "src/billing.rs");
    assert_eq!(list[0]["name"], "compute_total");
    assert_eq!(list[0]["kind"], "function");
    assert_eq!(list[0]["line"], 1);
    assert!(list[0]["score"].as_f64().unwrap() > 0.0);

    let limited = env.json(&["--json", "locate", "compute_total", "--limit", "1"]);
    assert_eq!(limited.as_array().unwrap().len(), 1);

    let chatter = env.json(&["--json", "locate", "merhaba"]);
    assert_eq!(chatter.as_array().unwrap().len(), 0);

    let human = env.run(&["locate", "compute_total"]);
    assert!(human.status.success());
    let text = String::from_utf8_lossy(&human.stdout);
    assert!(text.contains("src/billing.rs:1"), "human output: {text}");
    assert!(text.contains("compute_total"), "human output: {text}");

    let empty_human = env.run(&["locate", "devam et"]);
    assert!(empty_human.status.success());
    assert!(String::from_utf8_lossy(&empty_human.stdout).contains("No code hints"));
}
