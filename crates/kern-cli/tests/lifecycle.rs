//! End-to-end lifecycle tests: reversible integration, uninstall and clone
//! adoption. Every test uses an isolated temporary KERN_HOME.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{json, Value};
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
        fs::write(
            project.join("Cargo.toml"),
            "[package]\nname = \"fixture\"\nversion = \"0.3.0\"\nedition = \"2021\"\n\n[dependencies]\nserde = \"1.0\"\n",
        )
        .unwrap();
        fs::write(
            project.join("src/lib.rs"),
            "pub fn add(a: i32, b: i32) -> i32 { a + b }\n",
        )
        .unwrap();
        fs::write(project.join("README.md"), "# Fixture Project\n").unwrap();
        Self {
            _tmp: tmp,
            home,
            project,
        }
    }

    fn run(&self, args: &[&str]) -> Output {
        let exe = env!("CARGO_BIN_EXE_kern");
        Command::new(exe)
            .args(args)
            .current_dir(&self.project)
            .env("KERN_HOME", &self.home)
            .output()
            .expect("run kern")
    }

    fn run_in(&self, dir: &Path, args: &[&str]) -> Output {
        let exe = env!("CARGO_BIN_EXE_kern");
        Command::new(exe)
            .args(args)
            .current_dir(dir)
            .env("KERN_HOME", &self.home)
            .output()
            .expect("run kern")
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

fn object_keys(value: &Value) -> Vec<String> {
    value
        .as_object()
        .expect("JSON object")
        .keys()
        .cloned()
        .collect()
}

fn write_settings(project: &Path, value: &Value) -> String {
    fs::create_dir_all(project.join(".claude")).unwrap();
    let mut text = serde_json::to_string_pretty(value).unwrap();
    text.push('\n');
    fs::write(project.join(".claude/settings.json"), &text).unwrap();
    text
}

fn write_mcp(project: &Path, value: &Value) -> String {
    let mut text = serde_json::to_string_pretty(value).unwrap();
    text.push('\n');
    fs::write(project.join(".mcp.json"), &text).unwrap();
    text
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

fn foreign_settings() -> Value {
    json!({
        "permissions": {
            "allow": ["Bash(cargo test)", "Read(README.md)"],
            "deny": ["Read(.env)"]
        },
        "theme": "dark",
        "hooks": {
            "PreToolUse": [
                {
                    "matcher": "Bash",
                    "hooks": [
                        { "type": "command", "command": "echo existing pre", "timeout": 5 }
                    ]
                }
            ],
            "Stop": [
                {
                    "hooks": [
                        { "type": "command", "command": "echo existing stop" }
                    ]
                }
            ]
        }
    })
}

fn foreign_mcp() -> Value {
    json!({
        "custom": true,
        "mcpServers": {
            "other": { "command": "other-mcp", "args": ["serve"] },
            "memory": { "command": "npx", "args": ["memory"] }
        }
    })
}

fn backup_files_count(root: &Path) -> usize {
    fn walk(dir: &Path) -> usize {
        let Ok(entries) = fs::read_dir(dir) else {
            return 0;
        };
        entries
            .flatten()
            .map(|entry| {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path)
                } else {
                    1
                }
            })
            .sum()
    }
    walk(root)
}

#[test]
fn integrate_then_remove_restores_foreign_config_semantics_and_order() {
    let env = TestEnv::new();
    env.init();
    let original_settings = foreign_settings();
    let original_mcp = foreign_mcp();
    write_settings(&env.project, &original_settings);
    write_mcp(&env.project, &original_mcp);

    let applied = env.json(&["--json", "integrate", "claude-code", "--yes"]);
    assert_eq!(applied["mode"], "apply");
    let settings = read_json(&env.project.join(".claude/settings.json"));
    assert_eq!(
        settings["hooks"]["PreToolUse"][1]["matcher"],
        "Bash|PowerShell|Edit|Write|MultiEdit|NotebookEdit"
    );
    assert_eq!(
        settings["hooks"]["PostToolUse"][0]["matcher"],
        "Bash|PowerShell"
    );

    // Preview does not change either file.
    let settings_after_integrate =
        fs::read_to_string(env.project.join(".claude/settings.json")).unwrap();
    let preview = env.json(&["--json", "integrate", "claude-code", "--remove"]);
    assert_eq!(preview["mode"], "remove");
    assert_eq!(preview["applied"], false);
    assert!(!preview["actions"].as_array().unwrap().is_empty());
    assert_eq!(
        fs::read_to_string(env.project.join(".claude/settings.json")).unwrap(),
        settings_after_integrate
    );

    let removed = env.json(&["--json", "integrate", "claude-code", "--remove", "--yes"]);
    assert_eq!(removed["mode"], "remove");
    assert_eq!(removed["applied"], true);
    assert_eq!(removed["changed"], true);

    let restored_settings = read_json(&env.project.join(".claude/settings.json"));
    assert_eq!(restored_settings, original_settings);
    assert_eq!(
        object_keys(&restored_settings),
        object_keys(&original_settings),
        "top-level key order must be preserved"
    );
    assert_eq!(
        object_keys(&restored_settings["hooks"]),
        object_keys(&original_settings["hooks"]),
        "hook event order must be preserved"
    );

    let restored_mcp = read_json(&env.project.join(".mcp.json"));
    assert_eq!(restored_mcp, original_mcp);
    assert_eq!(object_keys(&restored_mcp), object_keys(&original_mcp));
    assert_eq!(
        object_keys(&restored_mcp["mcpServers"]),
        object_keys(&original_mcp["mcpServers"])
    );
}

#[test]
fn integrate_remove_deletes_files_only_when_they_become_empty() {
    let env = TestEnv::new();
    env.init();
    env.json(&["--json", "integrate", "claude-code", "--yes"]);
    assert!(env.project.join(".claude/settings.json").is_file());
    assert!(env.project.join(".mcp.json").is_file());

    let removed = env.json(&["--json", "integrate", "claude-code", "--remove", "--yes"]);
    assert_eq!(removed["changed"], true);
    assert!(!env.project.join(".claude/settings.json").exists());
    assert!(!env.project.join(".mcp.json").exists());
    let deleted = removed["deleted_files"].as_array().unwrap();
    assert!(deleted.iter().any(|v| v == ".claude/settings.json"));
    assert!(deleted.iter().any(|v| v == ".mcp.json"));

    // A foreign mcpServers.kern entry is never removed.
    write_mcp(
        &env.project,
        &json!({
            "mcpServers": {
                "kern": { "command": "other-mcp", "args": ["mcp"] }
            }
        }),
    );
    let removed = env.json(&["--json", "integrate", "claude-code", "--remove", "--yes"]);
    assert_eq!(removed["changed"], false);
    assert_eq!(
        read_json(&env.project.join(".mcp.json"))["mcpServers"]["kern"]["command"],
        "other-mcp"
    );
}

#[test]
fn integrate_remove_refuses_malformed_json_without_changes() {
    let env = TestEnv::new();
    env.init();
    env.json(&["--json", "integrate", "claude-code", "--yes"]);
    let settings_before = fs::read_to_string(env.project.join(".claude/settings.json")).unwrap();
    fs::write(env.project.join(".mcp.json"), "{ broken").unwrap();

    let output = env.run(&["--json", "integrate", "claude-code", "--remove", "--yes"]);
    assert!(!output.status.success());
    let payload: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(payload["error"].as_str().unwrap().contains("invalid JSON"));
    assert_eq!(
        fs::read_to_string(env.project.join(".claude/settings.json")).unwrap(),
        settings_before
    );
    assert_eq!(
        fs::read_to_string(env.project.join(".mcp.json")).unwrap(),
        "{ broken"
    );
}

#[test]
fn uninstall_removes_kern_traces_and_preserves_backups() {
    let env = TestEnv::new();
    env.init();
    let original_settings = foreign_settings();
    let original_mcp = foreign_mcp();
    write_settings(&env.project, &original_settings);
    write_mcp(&env.project, &original_mcp);
    env.json(&["--json", "integrate", "claude-code", "--yes"]);
    assert!(backup_files_count(&env.project.join(".kern/backups")) >= 2);

    let preview = env.json(&["--json", "uninstall"]);
    assert_eq!(preview["applied"], false);
    assert!(!preview["integration_removal"]["actions"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(preview["backups_move_to"].as_str().is_some());
    assert!(env.project.join(".kern").is_dir());
    let still_integrated = read_json(&env.project.join(".claude/settings.json"));
    assert!(still_integrated["hooks"]["PreToolUse"]
        .to_string()
        .contains("kern hook claude-code"));

    let applied = env.json(&["--json", "uninstall", "--yes"]);
    assert_eq!(applied["applied"], true);
    assert_eq!(applied["removed_kern_dir"], true);
    assert_eq!(applied["registry_entry_removed"], true);
    assert!(!env.project.join(".kern").exists());

    let restored_settings = read_json(&env.project.join(".claude/settings.json"));
    assert_eq!(restored_settings, original_settings);
    assert_eq!(
        object_keys(&restored_settings["hooks"]),
        object_keys(&original_settings["hooks"])
    );
    let restored_mcp = read_json(&env.project.join(".mcp.json"));
    assert_eq!(restored_mcp, original_mcp);
    let settings_text = fs::read_to_string(env.project.join(".claude/settings.json")).unwrap();
    let mcp_text = fs::read_to_string(env.project.join(".mcp.json")).unwrap();
    assert!(!settings_text.contains("kern hook claude-code"));
    assert!(!mcp_text.contains("\"kern\""));

    let moved_to = PathBuf::from(applied["backups_moved_to"].as_str().unwrap());
    assert!(moved_to.is_dir());
    assert!(moved_to.starts_with(env.home.join("backups")));
    assert!(backup_files_count(&moved_to) >= 2);
}

#[test]
fn uninstall_keep_integration_leaves_hooks_and_moves_backups() {
    let env = TestEnv::new();
    env.init();
    write_settings(&env.project, &foreign_settings());
    write_mcp(&env.project, &foreign_mcp());
    env.json(&["--json", "integrate", "claude-code", "--yes"]);
    let settings_before = fs::read_to_string(env.project.join(".claude/settings.json")).unwrap();
    let mcp_before = fs::read_to_string(env.project.join(".mcp.json")).unwrap();

    let preview = env.json(&["--json", "uninstall", "--keep-integration"]);
    assert_eq!(preview["applied"], false);
    assert!(preview["integration_removal"].is_null());
    assert!(preview["backups_move_to"].as_str().is_some());

    let applied = env.json(&["--json", "uninstall", "--yes", "--keep-integration"]);
    assert_eq!(applied["applied"], true);
    assert!(applied["integration_removal"].is_null());
    assert!(!env.project.join(".kern").exists());
    assert_eq!(
        fs::read_to_string(env.project.join(".claude/settings.json")).unwrap(),
        settings_before
    );
    assert_eq!(
        fs::read_to_string(env.project.join(".mcp.json")).unwrap(),
        mcp_before
    );
    let moved_to = PathBuf::from(applied["backups_moved_to"].as_str().unwrap());
    assert!(backup_files_count(&moved_to) >= 2);
}

#[test]
fn uninstall_aborts_before_deleting_kern_when_config_is_malformed() {
    let env = TestEnv::new();
    env.init();
    env.json(&["--json", "integrate", "claude-code", "--yes"]);
    fs::write(env.project.join(".claude/settings.json"), "{ not json").unwrap();

    let output = env.run(&["--json", "uninstall", "--yes"]);
    assert!(!output.status.success());
    let payload: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(payload["error"].as_str().unwrap().contains("invalid JSON"));
    assert!(env.project.join(".kern").is_dir());
    assert_eq!(
        fs::read_to_string(env.project.join(".claude/settings.json")).unwrap(),
        "{ not json"
    );
}

#[test]
fn uninstall_before_human_output_prints_preserved_backup_path() {
    let env = TestEnv::new();
    env.init();
    env.json(&["--json", "integrate", "claude-code", "--yes"]);
    let output = env.run(&["uninstall", "--yes"]);
    assert!(
        output.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("Moved backups to"), "{text}");
    assert!(text.contains("backups"), "{text}");
}

#[test]
fn fresh_clone_with_committed_config_is_adopted() {
    let env = TestEnv::new();
    env.init();
    let config_bytes = fs::read(env.project.join(".kern/config.toml")).unwrap();

    // Simulate a fresh git clone: only the committed config is present.
    let clone = env.project.parent().unwrap().join("clone");
    fs::create_dir_all(clone.join("src")).unwrap();
    fs::create_dir_all(clone.join(".kern")).unwrap();
    fs::write(
        clone.join("Cargo.toml"),
        "[package]\nname = \"fixture\"\nversion = \"0.3.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(
        clone.join("src/lib.rs"),
        "pub fn add(a: i32, b: i32) -> i32 { a + b }\n",
    )
    .unwrap();
    fs::write(clone.join("README.md"), "# Clone\n").unwrap();
    fs::write(clone.join(".kern/config.toml"), &config_bytes).unwrap();

    let output = env.run_in(&clone, &["--json", "init"]);
    assert!(
        output.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["adopted"], true);
    assert_eq!(report["name"], "project");
    assert!(report["files_indexed"].as_u64().unwrap() >= 3);
    assert!(report["knowledge_created"].as_u64().unwrap() > 0);
    assert_eq!(
        fs::read(clone.join(".kern/config.toml")).unwrap(),
        config_bytes,
        "adoption must keep config.toml byte for byte"
    );
    assert!(clone.join(".kern/.gitignore").is_file());
    assert!(clone.join(".kern/state/kern.db").is_file());
    assert!(clone.join(".kern/exports/OVERVIEW.md").is_file());
    let store_ok = env.run_in(&clone, &["--json", "status"]);
    assert!(store_ok.status.success());

    let registry: Value =
        serde_json::from_str(&fs::read_to_string(env.home.join("registry.json")).unwrap()).unwrap();
    assert!(registry["projects"]
        .as_array()
        .unwrap()
        .iter()
        .any(|record| record["path"]
            .as_str()
            .is_some_and(|path| Path::new(path).ends_with("clone"))));

    // A second init still fails because the database now exists.
    let second = env.run_in(&clone, &["--json", "init"]);
    assert!(!second.status.success());
    assert!(String::from_utf8_lossy(&second.stdout).contains("already initialized"));

    // Human output mentions adoption on another fresh clone.
    let clone2 = env.project.parent().unwrap().join("clone2");
    fs::create_dir_all(clone2.join("src")).unwrap();
    fs::create_dir_all(clone2.join(".kern")).unwrap();
    fs::write(clone2.join("src/lib.rs"), "pub fn hi() {}\n").unwrap();
    fs::write(clone2.join(".kern/config.toml"), &config_bytes).unwrap();
    let human = env.run_in(&clone2, &["init"]);
    assert!(
        human.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&human.stdout),
        String::from_utf8_lossy(&human.stderr)
    );
    let text = String::from_utf8_lossy(&human.stdout);
    assert!(text.to_lowercase().contains("adopt"), "{text}");
    assert_eq!(
        fs::read(clone2.join(".kern/config.toml")).unwrap(),
        config_bytes
    );
}

#[test]
fn fresh_clone_with_invalid_config_fails_without_writing() {
    let env = TestEnv::new();
    let clone = env.project.parent().unwrap().join("broken-clone");
    fs::create_dir_all(clone.join(".kern")).unwrap();
    fs::write(clone.join("README.md"), "# Broken\n").unwrap();
    let invalid = "this is = [not valid toml\n";
    fs::write(clone.join(".kern/config.toml"), invalid).unwrap();

    let output = env.run_in(&clone, &["--json", "init"]);
    assert!(!output.status.success());
    let payload: Value = serde_json::from_slice(&output.stdout).unwrap();
    let error = payload["error"].as_str().unwrap();
    assert!(
        error.contains("config") || error.contains("adopt"),
        "unclear error: {error}"
    );
    assert_eq!(
        fs::read_to_string(clone.join(".kern/config.toml")).unwrap(),
        invalid
    );
    let entries: Vec<String> = fs::read_dir(clone.join(".kern"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(entries, vec!["config.toml"]);
    assert!(!clone.join(".kern/state/kern.db").exists());
    assert!(!clone.join(".kern/exports").exists());
    assert!(
        !env.home.exists(),
        "failed adoption must not write machine state"
    );
}

#[test]
fn integrate_upgrades_old_wildcard_matcher_and_timeout_in_place() {
    let env = TestEnv::new();
    env.init();
    let old_settings = json!({
        "theme": "dark",
        "hooks": {
            "PreToolUse": [
                {
                    "matcher": "*",
                    "hooks": [
                        {
                            "type": "command",
                            "command": "kern hook claude-code",
                            "timeout": 5
                        }
                    ]
                },
                {
                    "matcher": "Read",
                    "hooks": [
                        {
                            "type": "command",
                            "command": "echo foreign"
                        }
                    ]
                }
            ],
            "PostToolUse": [
                {
                    "hooks": [
                        {
                            "type": "command",
                            "command": "kern hook claude-code",
                            "timeout": 10
                        }
                    ]
                }
            ],
            "PostToolUseFailure": [
                {
                    "hooks": [
                        {
                            "type": "command",
                            "command": "kern hook claude-code",
                            "timeout": 10
                        }
                    ]
                }
            ]
        }
    });
    write_settings(&env.project, &old_settings);

    let applied = env.json(&["--json", "integrate", "claude-code", "--yes"]);
    assert_eq!(applied["mode"], "apply");
    let actions = applied["actions"].to_string();
    assert!(
        actions.contains("updated PreToolUse Kern hook"),
        "{actions}"
    );
    assert!(actions.contains("added SessionStart hook"), "{actions}");

    let settings = read_json(&env.project.join(".claude/settings.json"));
    let pre = settings["hooks"]["PreToolUse"].as_array().unwrap();
    assert_eq!(pre.len(), 2, "foreign hook must stay and no duplicate");
    assert_eq!(
        pre[0]["matcher"],
        "Bash|PowerShell|Edit|Write|MultiEdit|NotebookEdit"
    );
    assert_eq!(pre[0]["hooks"][0]["timeout"], 10);
    assert_eq!(pre[0]["hooks"][0]["command"], "kern hook claude-code");
    assert_eq!(pre[1]["matcher"], "Read");
    assert_eq!(pre[1]["hooks"][0]["command"], "echo foreign");
    assert_eq!(
        settings["hooks"]["PostToolUse"][0]["matcher"],
        "Bash|PowerShell"
    );
    assert_eq!(
        settings["hooks"]["PostToolUseFailure"][0]["matcher"],
        "Bash|PowerShell"
    );
    assert!(settings["hooks"]["SessionStart"].is_array());
    assert_eq!(
        settings["hooks"]["PreToolUse"]
            .to_string()
            .matches("kern hook claude-code")
            .count(),
        1
    );

    // The new matcher still counts as policy enforcement in doctor.
    let report = env.json(&["--json", "doctor"]);
    assert_eq!(report["project"]["policy_enforcement"], "hook_configured");
    assert!(!report["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .any(|diag| diag["id"] == "policy_advisory"));

    // Second run is idempotent: no duplicate hooks and no "updated" actions.
    let second = env.json(&["--json", "integrate", "claude-code", "--yes"]);
    let second_actions = second["actions"].to_string();
    assert!(
        !second_actions.contains("updated PreToolUse Kern hook"),
        "{second_actions}"
    );
    let settings_after = read_json(&env.project.join(".claude/settings.json"));
    assert_eq!(
        settings_after["hooks"]["PreToolUse"]
            .to_string()
            .matches("kern hook claude-code")
            .count(),
        1
    );
    assert_eq!(
        settings_after["hooks"].as_object().unwrap().len(),
        settings["hooks"].as_object().unwrap().len()
    );
}
