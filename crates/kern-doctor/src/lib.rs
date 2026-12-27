//! Read-only diagnostics for Kern projects and their environment.
//!
//! `kern doctor` answers four questions without changing anything on disk:
//! what is installed, what is configured, what is stale or conflicting, and
//! where are the gaps between policy expectations and actual enforcement.
//!
//! The project database is opened with `SQLITE_OPEN_READ_ONLY`; no migrations,
//! repairs or writes happen here. Repairs are explicit user commands.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use kern_core::config::{GlobalConfig, ProjectConfig};
use kern_core::ids::{now_rfc3339, timestamp_after_seconds, timestamp_days_ago};
use kern_core::paths::{paths_equal, KernPaths, ProjectPaths};
use kern_core::registry::Registry;
use kern_core::Result;
use kern_protocol::capability::{
    builtin_adapters, AdapterManifest, Capabilities, Mechanism, Support, Verification,
};
use kern_sdk::{discover_plugins, evaluate_trust, PluginTrust};
use kern_storage::{AuditFilter, Store, TaskFilter, SCHEMA_VERSION};

/// Severity of a diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Ok,
    Info,
    Warning,
    Error,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Ok => "ok",
            Severity::Info => "info",
            Severity::Warning => "warning",
            Severity::Error => "error",
        }
    }
}

impl std::fmt::Display for Severity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Diagnostic {
    pub id: String,
    pub category: String,
    pub severity: Severity,
    pub title: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remediation: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConfigFileStatus {
    pub path: String,
    pub exists: bool,
    pub valid: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HarnessStatus {
    pub id: String,
    pub display_name: String,
    /// Whether a matching executable was found on `PATH`.
    pub installed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub executable: Option<String>,
    pub verification: Verification,
    pub runtime_tested: bool,
    pub mechanisms: Vec<Mechanism>,
    pub capabilities: Capabilities,
    pub mcp_client: Support,
    pub hook_config_present: bool,
    pub hook_configs: Vec<ConfigFileStatus>,
    pub kern_mcp_configured: bool,
    pub notes: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyEnforcement {
    /// At least one hook config in the project invokes `kern hook`.
    HookConfigured,
    /// Policy rules exist but no Kern hook configuration was detected.
    AdvisoryOnly,
    /// No policy rules are configured.
    NoPolicies,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProjectReport {
    pub name: String,
    pub root: String,
    pub config_path: String,
    pub db_path: String,
    pub schema_version: Option<i64>,
    pub expected_schema_version: i64,
    pub knowledge_total: Option<i64>,
    pub stale_knowledge: Option<i64>,
    pub indexed_files: Option<i64>,
    pub active_sessions: Option<usize>,
    pub stale_sessions: Option<usize>,
    pub expired_locks: Option<usize>,
    pub open_tasks: Option<usize>,
    pub policy_enforcement: PolicyEnforcement,
    pub kern_hook_configured: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DoctorSummary {
    pub ok: usize,
    pub info: usize,
    pub warnings: usize,
    pub errors: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DoctorReport {
    pub generated_at: String,
    pub kern_version: String,
    pub home: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<ProjectReport>,
    pub harnesses: Vec<HarnessStatus>,
    pub coexistence: CoexistenceReport,
    pub diagnostics: Vec<Diagnostic>,
    pub summary: DoctorSummary,
}

/// Fixed namespaces Kern uses so it can coexist with other memory, hook and
/// MCP systems without a module-toggle or profile matrix.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CoexistenceReport {
    pub mcp_server_key: String,
    pub tool_prefix: String,
    pub resource_scheme: String,
    /// Other memory/instruction/hook/MCP systems observed read-only.
    pub detected_systems: Vec<String>,
    /// Concrete collisions that require user attention before integration can
    /// fully apply (for example an unrelated MCP server already named `kern`).
    pub conflicts: Vec<String>,
}

impl Default for CoexistenceReport {
    fn default() -> Self {
        Self {
            mcp_server_key: "kern".into(),
            tool_prefix: "kern_".into(),
            resource_scheme: "kern://".into(),
            detected_systems: Vec::new(),
            conflicts: Vec::new(),
        }
    }
}

impl DoctorReport {
    pub fn has_errors(&self) -> bool {
        self.summary.errors > 0
    }
}

/// Executable names probed on `PATH` for each adapter id.
fn executable_names(adapter_id: &str) -> &'static [&'static str] {
    match adapter_id {
        "claude-code" => &["claude"],
        "claude-desktop" => &[],
        "codex" => &["codex"],
        "gemini-cli" => &["gemini"],
        "opencode" => &["opencode"],
        "cursor" => &["cursor", "cursor-agent"],
        "windsurf" => &["windsurf", "devin"],
        "copilot" => &["copilot"],
        "cline" => &["cline"],
        "roo-code" => &[],
        "kilo-code" => &["kilo", "kilocode"],
        "antigravity" => &["antigravity"],
        "t3-code" => &["t3"],
        "aider" => &["aider"],
        _ => &[],
    }
}

/// Project-relative paths worth checking for each harness.
/// Format: (path, kind) where kind is "hook", "mcp" or "other".
fn project_config_candidates(adapter_id: &str) -> &'static [(&'static str, &'static str)] {
    match adapter_id {
        "claude-code" => &[
            (".claude/settings.json", "hook"),
            (".claude/settings.local.json", "hook"),
            (".mcp.json", "mcp"),
        ],
        "codex" => &[
            (".codex/hooks.json", "hook"),
            (".codex/config.toml", "hook"),
        ],
        "gemini-cli" => &[(".gemini/settings.json", "hook")],
        "opencode" => &[
            ("opencode.json", "hook"),
            ("opencode.jsonc", "other"),
            (".opencode/plugins", "hook"),
        ],
        "cursor" => &[(".cursor/hooks.json", "hook"), (".cursor/mcp.json", "mcp")],
        "windsurf" => &[
            (".devin/hooks.v1.json", "hook"),
            (".windsurf/hooks.json", "hook"),
            (".devin/mcp_config.json", "mcp"),
        ],
        "copilot" => &[
            (".github/hooks", "hook"),
            (".github/copilot/settings.json", "hook"),
            (".github/copilot/settings.local.json", "hook"),
            (".mcp.json", "mcp"),
        ],
        "cline" => &[
            (".cline/hooks", "hook"),
            (".clinerules/hooks", "hook"),
            (".cline/plugins", "hook"),
        ],
        "roo-code" => &[(".roo/mcp.json", "mcp")],
        "kilo-code" => &[
            ("kilo.json", "hook"),
            ("kilo.jsonc", "other"),
            (".kilo/plugin", "hook"),
        ],
        "antigravity" => &[
            (".agents/hooks.json", "hook"),
            (".agents/mcp_config.json", "mcp"),
        ],
        "t3-code" => &[("t3.json", "other")],
        "aider" => &[(".aider.conf.yml", "other")],
        _ => &[],
    }
}

/// Project-relative Claude Code settings files that can carry a blocking
/// `PreToolUse` hook. Only the Claude Code hook adapter is implemented and
/// documented as blocking in Phase 1, so other harness config files are never
/// counted as enforcement evidence.
fn claude_code_settings_candidates() -> &'static [&'static str] {
    &[".claude/settings.json", ".claude/settings.local.json"]
}

#[derive(Debug, Clone)]
pub struct EnvProbe {
    pub path_env: Option<OsString>,
    pub home_dir: Option<PathBuf>,
}

impl EnvProbe {
    fn from_process() -> Self {
        let home_dir = std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("USERPROFILE")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
            });
        Self {
            path_env: std::env::var_os("PATH"),
            home_dir,
        }
    }

    /// Find an executable by name on the probe `PATH`.
    fn find_executable(&self, name: &str) -> Option<PathBuf> {
        let path_env = self.path_env.as_ref()?;
        let extensions: Vec<String> = if cfg!(windows) {
            std::env::var("PATHEXT")
                .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string())
                .split(';')
                .filter(|s| !s.is_empty())
                .map(|s| s.to_ascii_lowercase())
                .collect()
        } else {
            Vec::new()
        };
        for dir in std::env::split_paths(path_env) {
            if dir.as_os_str().is_empty() {
                continue;
            }
            if cfg!(windows) {
                for ext in &extensions {
                    let candidate = dir.join(format!("{name}{ext}"));
                    if candidate.is_file() {
                        return Some(candidate);
                    }
                }
                // Fall back to exact name for extensionless scripts.
                let exact = dir.join(name);
                if exact.is_file() {
                    return Some(exact);
                }
            } else {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        None
    }
}

fn expand_tilde(path: &str, home_dir: Option<&Path>) -> Option<PathBuf> {
    let rest = path.strip_prefix("~/")?;
    home_dir.map(|home| home.join(rest))
}

/// Inspect a single config file: existence and syntax validity.
/// Directories (e.g. `.github/hooks`) are reported as existing directories.
fn inspect_config_file(path: &Path, rel_display: &str) -> (ConfigFileStatus, Option<Diagnostic>) {
    if !path.exists() {
        return (
            ConfigFileStatus {
                path: rel_display.to_string(),
                exists: false,
                valid: true,
                error: None,
            },
            None,
        );
    }
    if path.is_dir() {
        // Directory-based hook/plugin folders: validate each JSON/TOML file inside.
        let mut first_error: Option<String> = None;
        if let Ok(entries) = fs::read_dir(path) {
            let mut paths: Vec<PathBuf> = entries
                .filter_map(|entry| entry.ok().map(|e| e.path()))
                .collect();
            paths.sort();
            for entry_path in paths {
                if entry_path.is_file() {
                    if let Some((_, err)) = validate_syntax(&entry_path) {
                        if first_error.is_none() {
                            first_error = Some(err.message.clone());
                        }
                    }
                }
            }
        }
        let valid = first_error.is_none();
        let status = ConfigFileStatus {
            path: rel_display.to_string(),
            exists: true,
            valid,
            error: first_error.clone(),
        };
        let diagnostic = first_error.map(|err| Diagnostic {
            id: "broken_hook_config".into(),
            category: "configuration".into(),
            severity: Severity::Warning,
            title: "Broken hook configuration".into(),
            message: format!("{rel_display}: {err}"),
            remediation: Some(
                "Fix the syntax error or remove the broken file; Kern will not rewrite harness configs for you."
                    .into(),
            ),
        });
        return (status, diagnostic);
    }
    match validate_syntax(path) {
        None => (
            ConfigFileStatus {
                path: rel_display.to_string(),
                exists: true,
                valid: true,
                error: None,
            },
            None,
        ),
        Some((_, diagnostic)) => {
            let status = ConfigFileStatus {
                path: rel_display.to_string(),
                exists: true,
                valid: false,
                error: Some(diagnostic.message.clone()),
            };
            (status, Some(diagnostic))
        }
    }
}

/// Parse JSON/TOML config files to detect syntax errors. Other formats
/// (JSONC/YAML/unknown) are accepted as present without strict parsing.
fn validate_syntax(path: &Path) -> Option<(String, Diagnostic)> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let display = path.display().to_string();
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if ext == "json" {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) => {
                return Some((
                    display.clone(),
                    Diagnostic {
                        id: "broken_hook_config".into(),
                        category: "configuration".into(),
                        severity: Severity::Warning,
                        title: "Unreadable hook configuration".into(),
                        message: format!("{display}: {err}"),
                        remediation: Some("Check file permissions and encoding.".into()),
                    },
                ))
            }
        };
        if text.trim().is_empty() {
            return None;
        }
        match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(_) => None,
            Err(err) => Some((
                display.clone(),
                Diagnostic {
                    id: "broken_hook_config".into(),
                    category: "configuration".into(),
                    severity: Severity::Warning,
                    title: "Broken hook configuration".into(),
                    message: format!("{display}: invalid JSON: {err}"),
                    remediation: Some(
                        "Fix the JSON syntax error or remove the file. Kern never rewrites harness configs automatically."
                            .into(),
                    ),
                },
            )),
        }
    } else if ext == "toml" && name != "kern-plugin.toml" {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) => {
                return Some((
                    display.clone(),
                    Diagnostic {
                        id: "broken_integration_config".into(),
                        category: "configuration".into(),
                        severity: Severity::Warning,
                        title: "Unreadable configuration".into(),
                        message: format!("{display}: {err}"),
                        remediation: Some("Check file permissions and encoding.".into()),
                    },
                ))
            }
        };
        match toml::from_str::<toml::Value>(&text) {
            Ok(_) => None,
            Err(err) => Some((
                display.clone(),
                Diagnostic {
                    id: "broken_hook_config".into(),
                    category: "configuration".into(),
                    severity: Severity::Warning,
                    title: "Broken hook configuration".into(),
                    message: format!("{display}: invalid TOML: {err}"),
                    remediation: Some("Fix the TOML syntax error.".into()),
                },
            )),
        }
    } else {
        None
    }
}

/// Heuristic detection of a Kern MCP server entry in known config files.
fn kern_mcp_configured(files: &[PathBuf]) -> bool {
    for path in files {
        let Ok(metadata) = fs::metadata(path) else {
            continue;
        };
        if !metadata.is_file() || metadata.len() > 2 * 1024 * 1024 {
            continue;
        }
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if ext == "toml" {
            if let Ok(value) = toml::from_str::<toml::Value>(&text) {
                if value
                    .get("mcp_servers")
                    .and_then(|servers| servers.get("kern"))
                    .is_some()
                {
                    return true;
                }
            }
            continue;
        }
        if ext == "json" {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) {
                let candidates = [
                    value.pointer("/mcpServers/kern"),
                    value.pointer("/mcp/servers/kern"),
                    value.pointer("/servers/kern"),
                ];
                if candidates.iter().any(|candidate| candidate.is_some()) {
                    return true;
                }
            }
        }
        // Lenient fallback for JSONC or unusual wrappers: look for both a
        // "kern" key/name and an "mcp" reference in the same file.
        if text.contains("\"kern\"") && text.to_ascii_lowercase().contains("mcp") {
            return true;
        }
    }
    false
}

/// Structured detection: valid Claude Code settings JSON with hook handlers
/// whose command invokes `kern hook claude-code`, keyed by hook event name.
/// Passing substrings in unrelated config files does not count as enforcement.
fn kern_hook_event_map(project_root: &Path) -> BTreeMap<String, String> {
    let mut events = BTreeMap::new();
    for rel in claude_code_settings_candidates() {
        let path = project_root.join(rel);
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        let Some(hooks_map) = value.get("hooks").and_then(|hooks| hooks.as_object()) else {
            continue;
        };
        for (event, groups) in hooks_map {
            let Some(groups) = groups.as_array() else {
                continue;
            };
            for group in groups {
                let Some(handlers) = group.get("hooks").and_then(|hooks| hooks.as_array()) else {
                    continue;
                };
                for handler in handlers {
                    let handler_type = handler.get("type").and_then(|t| t.as_str());
                    if handler_type.is_some_and(|kind| kind != "command") {
                        continue;
                    }
                    if let Some(command) = handler.get("command").and_then(|c| c.as_str()) {
                        if kern_adapter_claude_code::command_invokes_kern_hook(command) {
                            events
                                .entry(event.clone())
                                .or_insert_with(|| format!("{rel}: {command}"));
                        }
                    }
                }
            }
        }
    }
    events
}

const PROJECT_INSTRUCTION_FILES: &[&str] = &[
    "CLAUDE.md",
    "CLAUDE.local.md",
    "AGENTS.md",
    "GEMINI.md",
    ".cursorrules",
    ".github/copilot-instructions.md",
    "opencode.json",
    "opencode.jsonc",
];

const PROJECT_MCP_FILES: &[&str] = &[
    ".mcp.json",
    ".claude/settings.json",
    ".claude/settings.local.json",
    ".cursor/mcp.json",
    ".cursor/hooks.json",
    ".codex/config.toml",
    "opencode.json",
    ".agents/mcp_config.json",
    ".devin/mcp_config.json",
    ".windsurf/mcp_config.json",
    ".roo/mcp.json",
    ".cline/data/settings/cline_mcp_settings.json",
];

const HOME_MCP_FILES: &[&str] = &[
    ".claude.json",
    ".codex/config.toml",
    ".config/opencode/opencode.json",
    ".cursor/mcp.json",
    ".gemini/settings.json",
    ".t3/userdata/settings.json",
    ".cline/data/settings/cline_mcp_settings.json",
    ".copilot/mcp-config.json",
];

const MEMORY_MCP_HINTS: &[&str] = &[
    "memory",
    "mem0",
    "basic-memory",
    "serena",
    "graphiti",
    "chroma",
    "recall",
    "knowledge-graph",
];

fn command_is_kern(command: &str) -> bool {
    let exe = command
        .trim()
        .trim_matches(|ch| ch == '"' || ch == '\'')
        .replace('\\', "/");
    let base = exe.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
    let base = base.strip_suffix(".exe").unwrap_or(&base);
    base == "kern"
}

fn json_entry_invokes_kern(entry: &serde_json::Value) -> bool {
    let Some(object) = entry.as_object() else {
        return false;
    };
    let Some(command) = object.get("command").and_then(serde_json::Value::as_str) else {
        return false;
    };
    if !command_is_kern(command) {
        return false;
    }
    object
        .get("args")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|args| {
            args.iter()
                .filter_map(serde_json::Value::as_str)
                .any(|arg| arg == "mcp")
        })
}

fn toml_entry_invokes_kern(entry: &toml::Value) -> bool {
    let Some(table) = entry.as_table() else {
        return false;
    };
    let Some(command) = table.get("command").and_then(toml::Value::as_str) else {
        return false;
    };
    if !command_is_kern(command) {
        return false;
    }
    table
        .get("args")
        .and_then(toml::Value::as_array)
        .is_some_and(|args| {
            args.iter()
                .filter_map(toml::Value::as_str)
                .any(|arg| arg == "mcp")
        })
}

fn classify_mcp_server(
    name: &str,
    invokes_kern: bool,
    display: &str,
    report: &mut CoexistenceReport,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if name == "kern" {
        if !invokes_kern {
            let message = format!(
                "{display}: existing MCP server `kern` does not invoke `kern mcp`; it is treated as a collision and details are hidden"
            );
            report.conflicts.push(message.clone());
            push_diagnostic(
                diagnostics,
                "mcp_name_conflict",
                "coexistence",
                Severity::Warning,
                "Existing MCP server uses the `kern` name",
                message,
                Some("Rename or remove the existing `kern` server entry manually, or merge the Kern server under a different key. Kern never overwrites it automatically."),
            );
        }
        return;
    }
    let lower = name.to_ascii_lowercase();
    if MEMORY_MCP_HINTS.iter().any(|hint| lower.contains(hint)) {
        report
            .detected_systems
            .push(format!("mcp:{display}#{name}"));
    }
}

fn inspect_mcp_json(
    path: &Path,
    display: &str,
    report: &mut CoexistenceReport,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Ok(metadata) = fs::metadata(path) else {
        return;
    };
    if !metadata.is_file() || metadata.len() > 2 * 1024 * 1024 {
        return;
    }
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return;
    };
    let Some(servers) = value
        .get("mcpServers")
        .and_then(serde_json::Value::as_object)
        .or_else(|| {
            value
                .pointer("/mcp/servers")
                .and_then(serde_json::Value::as_object)
        })
    else {
        return;
    };
    for (name, entry) in servers {
        classify_mcp_server(
            name,
            json_entry_invokes_kern(entry),
            display,
            report,
            diagnostics,
        );
    }
}

fn inspect_mcp_toml(
    path: &Path,
    display: &str,
    report: &mut CoexistenceReport,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Ok(metadata) = fs::metadata(path) else {
        return;
    };
    if !metadata.is_file() || metadata.len() > 2 * 1024 * 1024 {
        return;
    }
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    let Ok(value) = toml::from_str::<toml::Value>(&text) else {
        return;
    };
    let Some(servers) = value.get("mcp_servers").and_then(toml::Value::as_table) else {
        return;
    };
    for (name, entry) in servers {
        classify_mcp_server(
            name,
            toml_entry_invokes_kern(entry),
            display,
            report,
            diagnostics,
        );
    }
}

fn inspect_mcp_config(
    path: &Path,
    display: &str,
    report: &mut CoexistenceReport,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if !path.is_file() {
        return;
    }
    match path
        .extension()
        .map(|ext| ext.to_string_lossy().to_ascii_lowercase())
        .as_deref()
    {
        Some("toml") => inspect_mcp_toml(path, display, report, diagnostics),
        Some("json") => inspect_mcp_json(path, display, report, diagnostics),
        _ => {}
    }
}

fn inspect_coexistence(
    project: &ProjectPaths,
    probe: &EnvProbe,
    diagnostics: &mut Vec<Diagnostic>,
) -> CoexistenceReport {
    let mut report = CoexistenceReport::default();

    for rel in PROJECT_INSTRUCTION_FILES {
        if project.root.join(rel).is_file() {
            report.detected_systems.push(format!("instructions:{rel}"));
        }
    }
    for rel in [".codex/hooks.json", ".cursor/hooks.json"] {
        if project.root.join(rel).is_file() {
            report.detected_systems.push(format!("hooks:{rel}"));
        }
    }
    // Existing non-Kern hook handlers in Claude Code settings are preserved by
    // integration; list them as coexisting automation.
    for rel in [".claude/settings.json", ".claude/settings.local.json"] {
        let path = project.root.join(rel);
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        let Some(hooks) = value.get("hooks").and_then(serde_json::Value::as_object) else {
            continue;
        };
        for (event, groups) in hooks {
            let has_other = groups
                .as_array()
                .map(|groups| {
                    groups.iter().any(|group| {
                        group
                            .get("hooks")
                            .and_then(serde_json::Value::as_array)
                            .map(|handlers| {
                                handlers.iter().any(|handler| {
                                    handler
                                        .get("command")
                                        .and_then(serde_json::Value::as_str)
                                        .is_some_and(|command| {
                                            !kern_adapter_claude_code::command_invokes_kern_hook(
                                                command,
                                            )
                                        })
                                })
                            })
                            .unwrap_or(false)
                    })
                })
                .unwrap_or(false);
            if has_other {
                report.detected_systems.push(format!("hooks:{rel}#{event}"));
            }
        }
    }
    for rel in PROJECT_MCP_FILES {
        let path = project.root.join(rel);
        inspect_mcp_config(&path, rel, &mut report, diagnostics);
    }
    if let Some(home) = &probe.home_dir {
        for rel in HOME_MCP_FILES {
            let path = home.join(rel);
            let display = format!("~/{}", rel.replace('\\', "/"));
            inspect_mcp_config(&path, &display, &mut report, diagnostics);
        }
    }

    report.detected_systems.sort();
    report.detected_systems.dedup();
    report.conflicts.sort();
    report.conflicts.dedup();
    if !report.detected_systems.is_empty() {
        push_diagnostic(
            diagnostics,
            "coexistence_detected",
            "coexistence",
            Severity::Info,
            "Other project memory/hook/MCP systems detected",
            format!(
                "Read-only coexistence scan found: {}. Kern keeps its own namespaces (`kern` MCP server, `kern_*` tools, `kern://` resources, project-local `.kern/` storage).",
                report.detected_systems.join(", ")
            ),
            Some("No action is required when these systems are intentional. Kern integration preserves existing entries and reports collisions instead of overwriting them."),
        );
    }
    report
}

fn policy_has_rules(config: &ProjectConfig) -> bool {
    let p = &config.policy;
    !p.protected_paths.is_empty()
        || !p.restricted_commands.is_empty()
        || !p.approval_commands.is_empty()
        || !p.restricted_dependencies.is_empty()
        || !p.rules.is_empty()
}

fn push_diagnostic(
    diagnostics: &mut Vec<Diagnostic>,
    id: &str,
    category: &str,
    severity: Severity,
    title: &str,
    message: impl Into<String>,
    remediation: Option<&str>,
) {
    diagnostics.push(Diagnostic {
        id: id.to_string(),
        category: category.to_string(),
        severity,
        title: title.to_string(),
        message: message.into(),
        remediation: remediation.map(str::to_string),
    });
}

/// Run the read-only doctor using the current process environment.
pub fn run_doctor(project: Option<&ProjectPaths>, kerns: &KernPaths) -> Result<DoctorReport> {
    let probe = EnvProbe::from_process();
    Ok(run_doctor_with_env(project, kerns, &probe))
}

/// Run the read-only doctor with explicit compiled-in environment probing.
/// Used by tests to inject a synthetic `PATH` or home directory.
pub fn run_doctor_with_env(
    project: Option<&ProjectPaths>,
    kerns: &KernPaths,
    probe: &EnvProbe,
) -> DoctorReport {
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    let generated_at = now_rfc3339();

    // ---------------- machine level ----------------
    let global_config_path = kerns.global_config();
    let global = if global_config_path.exists() {
        match GlobalConfig::load(&global_config_path) {
            Ok(config) => {
                push_diagnostic(
                    &mut diagnostics,
                    "global_config",
                    "configuration",
                    Severity::Ok,
                    "Machine configuration loaded",
                    format!("Loaded {}", global_config_path.display()),
                    None,
                );
                config
            }
            Err(err) => {
                push_diagnostic(
                    &mut diagnostics,
                    "global_config_invalid",
                    "configuration",
                    Severity::Error,
                    "Invalid machine configuration",
                    format!("{}: {err}", global_config_path.display()),
                    Some(&format!(
                        "Fix the TOML or delete {} to fall back to defaults.",
                        global_config_path.display()
                    )),
                );
                GlobalConfig::default()
            }
        }
    } else {
        push_diagnostic(
            &mut diagnostics,
            "global_config_default",
            "configuration",
            Severity::Info,
            "Machine configuration uses defaults",
            format!(
                "No file at {}; built-in defaults are in effect (created on first run by the CLI).",
                global_config_path.display()
            ),
            None,
        );
        GlobalConfig::default()
    };

    let registry_path = kerns.registry();
    if registry_path.exists() {
        match Registry::load(&registry_path) {
            Ok(registry) => {
                if let Some(project) = project {
                    let registered = registry
                        .projects
                        .iter()
                        .any(|record| paths_equal(Path::new(&record.path), &project.root));
                    if registered {
                        push_diagnostic(
                            &mut diagnostics,
                            "project_registered",
                            "configuration",
                            Severity::Ok,
                            "Project is registered",
                            "Project appears in the machine registry.",
                            None,
                        );
                    } else {
                        push_diagnostic(
                            &mut diagnostics,
                            "project_not_registered",
                            "configuration",
                            Severity::Info,
                            "Project is not registered",
                            format!(
                                "{} does not appear in {}. Project data is unaffected; the registry only lists projects for convenience.",
                                project.root.display(),
                                registry_path.display()
                            ),
                            None,
                        );
                    }
                }
            }
            Err(err) => push_diagnostic(
                &mut diagnostics,
                "registry_corrupt",
                "configuration",
                Severity::Warning,
                "Machine registry is unreadable",
                format!("{}: {err}", registry_path.display()),
                Some("The registry is a convenience index; project data is unaffected. Remove or repair the file."),
            ),
        }
    }

    // ---------------- project level ----------------
    let mut project_report = None;
    let mut coexistence = CoexistenceReport::default();
    let mut auto_refresh_enabled = None;
    let mut auto_refresh_interval_seconds = 60u64;

    match project {
        None => {
            push_diagnostic(
                &mut diagnostics,
                "no_project",
                "project",
                Severity::Info,
                "No initialized project discovered",
                "Run `kern init` inside a project to enable project diagnostics.",
                None,
            );
        }
        Some(project) => {
            let root_name = project
                .root
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "project".into());
            let mut report = ProjectReport {
                name: root_name,
                root: project.root.to_string_lossy().to_string(),
                config_path: project.config.to_string_lossy().to_string(),
                db_path: project.db.to_string_lossy().to_string(),
                schema_version: None,
                expected_schema_version: SCHEMA_VERSION,
                knowledge_total: None,
                stale_knowledge: None,
                indexed_files: None,
                active_sessions: None,
                stale_sessions: None,
                expired_locks: None,
                open_tasks: None,
                policy_enforcement: PolicyEnforcement::NoPolicies,
                kern_hook_configured: false,
            };

            // Project config
            let config = if project.config.exists() {
                match ProjectConfig::load(&project.config) {
                    Ok(config) => {
                        report.name = config.effective_name(&project.root);
                        push_diagnostic(
                            &mut diagnostics,
                            "project_config",
                            "configuration",
                            Severity::Ok,
                            "Project configuration loaded",
                            format!("Loaded {}", project.config.display()),
                            None,
                        );
                        config
                    }
                    Err(err) => {
                        push_diagnostic(
                            &mut diagnostics,
                            "project_config_invalid",
                            "configuration",
                            Severity::Error,
                            "Invalid project configuration",
                            format!("{}: {err}", project.config.display()),
                            Some("Fix the TOML or restore a valid config.toml; policies cannot be trusted until it parses."),
                        );
                        ProjectConfig::default()
                    }
                }
            } else {
                push_diagnostic(
                    &mut diagnostics,
                    "project_config_missing",
                    "configuration",
                    Severity::Error,
                    "Project config is missing",
                    format!("{} does not exist.", project.config.display()),
                    Some("Restore .kern/config.toml or re-initialize after removing .kern (existing source is never touched by init)."),
                );
                ProjectConfig::default()
            };

            // Coexistence detection is read-only and never rewrites other
            // systems' memory, hooks or MCP entries.
            coexistence = inspect_coexistence(project, probe, &mut diagnostics);

            // Hook detection and policy enforcement expectations
            auto_refresh_enabled = Some(config.automation.auto_refresh);
            auto_refresh_interval_seconds = config.automation.refresh_interval_seconds;
            let hook_events = kern_hook_event_map(&project.root);
            let detected_hook = hook_events.get("PreToolUse").cloned();
            let kern_hook_detected = detected_hook.is_some();
            report.kern_hook_configured = kern_hook_detected;
            let has_policies = policy_has_rules(&config);
            if !has_policies {
                report.policy_enforcement = PolicyEnforcement::NoPolicies;
            } else if kern_hook_detected {
                report.policy_enforcement = PolicyEnforcement::HookConfigured;
                push_diagnostic(
                    &mut diagnostics,
                    "policy_hook_detected",
                    "policy",
                    Severity::Ok,
                    "Kern PreToolUse hook configuration detected",
                    format!(
                        "Claude Code PreToolUse hook detected ({}). Policies can be enforced by that adapter for tool events it receives; other harnesses are still advisory.",
                        detected_hook.as_deref().unwrap_or("hook configured")
                    ),
                    None,
                );
            } else {
                report.policy_enforcement = PolicyEnforcement::AdvisoryOnly;
                push_diagnostic(
                    &mut diagnostics,
                    "policy_advisory",
                    "policy",
                    Severity::Warning,
                    "Policies are advisory only",
                    format!(
                        "{} policy rule(s) are configured, but no Kern hook configuration was detected in this project. MCP policy checks and CLI checks cannot block actions.",
                        count_policy_rules(&config)
                    ),
                    Some("Configure a blocking hook for a capable harness (see `kern integrate claude-code --print`). Treat Kern policies as guardrails, not a sandbox."),
                );
            }

            if kern_hook_detected && probe.find_executable("kern").is_none() {
                push_diagnostic(
                    &mut diagnostics,
                    "kern_binary_not_on_path",
                    "automation",
                    Severity::Warning,
                    "Kern executable was not found on PATH for hook commands",
                    "A Claude Code hook invokes `kern hook claude-code`, but `kern` was not found on PATH in the environment doctor inspected. Hooks may fail to start if the harness inherits a PATH without the installed binary.",
                    Some("Install `kern` on the harness PATH or replace the hook command with an absolute path to the Kern binary, then restart the harness."),
                );
            }

            if config.automation.auto_refresh && kern_hook_detected {
                let required = ["SessionStart", "UserPromptSubmit", "Stop", "SessionEnd"];
                let missing: Vec<&str> = required
                    .iter()
                    .copied()
                    .filter(|event| !hook_events.contains_key(*event))
                    .collect();
                if !missing.is_empty() {
                    push_diagnostic(
                        &mut diagnostics,
                        "automation_hook_incomplete",
                        "automation",
                        Severity::Warning,
                        "Kern hooks do not cover all automatic lifecycle events",
                        format!(
                            "A PreToolUse Kern hook is configured, but no structured Kern command was found for: {}.",
                            missing.join(", ")
                        ),
                        Some("Re-run `kern integrate claude-code --yes` to merge missing lifecycle hooks while preserving existing hooks."),
                    );
                }
            }

            // Database checks (read-only)
            if !project.db.is_file() {
                push_diagnostic(
                    &mut diagnostics,
                    "database_missing",
                    "storage",
                    Severity::Error,
                    "Project database is missing",
                    format!("{} does not exist.", project.db.display()),
                    Some("The database is authoritative. Restore it from backup or re-derive knowledge by re-initializing a fresh .kern directory."),
                );
            } else {
                match Store::open_read_only(&project.db) {
                    Err(err) => push_diagnostic(
                        &mut diagnostics,
                        "database_unreadable",
                        "storage",
                        Severity::Error,
                        "Project database cannot be opened read-only",
                        format!("{}: {err}", project.db.display()),
                        Some("Ensure no other process holds an exclusive lock on the database and file permissions are readable."),
                    ),
                    Ok(store) => {
                        check_schema(&store, &mut report, &mut diagnostics);
                        check_integrity(&store, &mut diagnostics);
                        check_fts(&store, &mut diagnostics);
                        check_knowledge(&store, &config, &mut report, &mut diagnostics);
                        check_index_freshness(project, &config, &store, &mut diagnostics);
                        check_exports(project, &mut diagnostics);
                        check_coordination(&store, &config, &mut report, &mut diagnostics);
                        check_retention(&store, &config, &mut diagnostics);
                    }
                }
            }

            // Plugin manifests
            check_plugins(project, &global, &mut diagnostics);

            // Checkpoints
            check_checkpoints(project, &mut diagnostics);

            project_report = Some(report);
        }
    }

    // ---------------- harnesses ----------------
    let adapters = builtin_adapters();
    let mut harness_statuses = Vec::new();
    let installed_count = adapters
        .iter()
        .filter(|adapter| {
            executable_names(&adapter.id)
                .iter()
                .any(|name| probe.find_executable(name).is_some())
        })
        .count();
    if installed_count == 0 {
        push_diagnostic(
            &mut diagnostics,
            "no_harnesses_detected",
            "integration",
            Severity::Info,
            "No known agent harness executables found on PATH",
            "Kern still works standalone: knowledge, context packs, policies, tasks, locks and audit are available via CLI and MCP.",
            None,
        );
    }

    for adapter in &adapters {
        let status = inspect_harness(adapter, project, probe, &mut diagnostics);
        harness_statuses.push(status);
    }

    if project.is_some() && auto_refresh_enabled == Some(true) {
        let hook_configured = project_report
            .as_ref()
            .is_some_and(|report| report.kern_hook_configured);
        let mcp_configured = harness_statuses
            .iter()
            .any(|status| status.kern_mcp_configured);
        if hook_configured || mcp_configured {
            let via = match (hook_configured, mcp_configured) {
                (true, true) => "Claude Code hooks and MCP",
                (true, false) => "Claude Code hooks",
                (false, true) => "MCP server configuration",
                (false, false) => "none",
            };
            push_diagnostic(
                &mut diagnostics,
                "automation_wired",
                "automation",
                Severity::Ok,
                "Automatic refresh is wired",
                format!(
                    "Automatic refresh is enabled (interval {}s) and integration is detected via {via}. Routine manual `kern index` is not required.",
                    auto_refresh_interval_seconds
                ),
                None,
            );
        } else {
            push_diagnostic(
                &mut diagnostics,
                "automation_not_wired",
                "automation",
                Severity::Info,
                "Automatic refresh is not wired to a harness yet",
                "Kern can refresh automatically when hooks or the MCP server are connected, but no Kern hook or MCP configuration was detected in this project or its harness configs.",
                Some("Run `kern integrate claude-code --yes` (after reviewing `--print`) or configure the Kern MCP server once in your harness. Manual `kern index` remains available."),
            );
        }
    }

    // Summary
    let mut summary = DoctorSummary::default();
    for diagnostic in &diagnostics {
        match diagnostic.severity {
            Severity::Ok => summary.ok += 1,
            Severity::Info => summary.info += 1,
            Severity::Warning => summary.warnings += 1,
            Severity::Error => summary.errors += 1,
        }
    }

    DoctorReport {
        generated_at,
        kern_version: kern_core::VERSION.to_string(),
        home: kerns.home.to_string_lossy().to_string(),
        project: project_report,
        harnesses: harness_statuses,
        coexistence,
        diagnostics,
        summary,
    }
}

fn count_policy_rules(config: &ProjectConfig) -> usize {
    let p = &config.policy;
    p.protected_paths.len()
        + p.restricted_commands.len()
        + p.approval_commands.len()
        + p.restricted_dependencies.len()
        + p.rules.len()
}

fn check_schema(store: &Store, report: &mut ProjectReport, diagnostics: &mut Vec<Diagnostic>) {
    match store.schema_version() {
        Ok(version) => {
            report.schema_version = Some(version);
            if version == SCHEMA_VERSION {
                push_diagnostic(
                    diagnostics,
                    "database_schema",
                    "storage",
                    Severity::Ok,
                    "Database schema is current",
                    format!("Schema version {version} (expected {SCHEMA_VERSION})."),
                    None,
                );
            } else if version > SCHEMA_VERSION {
                push_diagnostic(
                    diagnostics,
                    "database_schema_newer",
                    "storage",
                    Severity::Error,
                    "Database schema is newer than this binary",
                    format!(
                        "Database schema version {version} is newer than supported version {SCHEMA_VERSION}."
                    ),
                    Some("Upgrade the Kern binary; do not downgrade the database."),
                );
            } else {
                push_diagnostic(
                    diagnostics,
                    "database_schema_older",
                    "storage",
                    Severity::Warning,
                    "Database schema is older than this binary",
                    format!(
                        "Database schema version {version} is older than supported version {SCHEMA_VERSION}. Doctor is read-only and did not migrate it."
                    ),
                    Some("Run any normal Kern command that opens the store (for example `kern status`) to apply migrations."),
                );
            }
        }
        Err(err) => push_diagnostic(
            diagnostics,
            "database_schema_unreadable",
            "storage",
            Severity::Error,
            "Database schema version unreadable",
            err.to_string(),
            None,
        ),
    }
}

fn check_integrity(store: &Store, diagnostics: &mut Vec<Diagnostic>) {
    match store.integrity_check() {
        Ok(reports) if reports.len() == 1 && reports[0] == "ok" => push_diagnostic(
            diagnostics,
            "database_integrity",
            "storage",
            Severity::Ok,
            "Database integrity check passed",
            "PRAGMA integrity_check returned ok.",
            None,
        ),
        Ok(reports) => push_diagnostic(
            diagnostics,
            "database_corrupt",
            "storage",
            Severity::Error,
            "Database integrity check reported problems",
            reports.join("; "),
            Some("Back up the database file and restore from a known-good copy."),
        ),
        Err(err) => push_diagnostic(
            diagnostics,
            "database_integrity_unreadable",
            "storage",
            Severity::Error,
            "Database integrity check failed to run",
            err.to_string(),
            None,
        ),
    }
}

fn check_fts(store: &Store, diagnostics: &mut Vec<Diagnostic>) {
    if store.has_fts5() {
        push_diagnostic(
            diagnostics,
            "fts5_available",
            "storage",
            Severity::Ok,
            "FTS5 knowledge index is available",
            "Knowledge full-text search table is present.",
            None,
        );
    } else {
        push_diagnostic(
            diagnostics,
            "fts5_missing",
            "storage",
            Severity::Error,
            "FTS5 knowledge index is missing",
            "The knowledge_fts virtual table could not be queried.",
            Some("Restore the database or rebuild the FTS index with `kern knowledge rebuild-index`."),
        );
    }
}

fn check_knowledge(
    store: &Store,
    config: &ProjectConfig,
    report: &mut ProjectReport,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let counts = match store.knowledge_counts() {
        Ok(counts) => counts,
        Err(err) => {
            push_diagnostic(
                diagnostics,
                "knowledge_counts_unreadable",
                "knowledge",
                Severity::Error,
                "Knowledge counts could not be read",
                err.to_string(),
                None,
            );
            return;
        }
    };
    report.knowledge_total = Some(counts.total);
    report.stale_knowledge = Some(counts.stale);

    if counts.total == 0 {
        push_diagnostic(
            diagnostics,
            "no_knowledge",
            "knowledge",
            Severity::Warning,
            "No project knowledge recorded",
            "The knowledge table is empty; agents will not receive project intelligence.",
            Some("Run `kern index` to scan the project and derive knowledge."),
        );
    } else {
        push_diagnostic(
            diagnostics,
            "knowledge_present",
            "knowledge",
            Severity::Ok,
            "Project knowledge present",
            format!(
                "{} entries ({} critical, {} stale).",
                counts.total, counts.critical, counts.stale
            ),
            None,
        );
    }

    if counts.stale > 0 {
        push_diagnostic(
            diagnostics,
            "stale_knowledge",
            "knowledge",
            Severity::Warning,
            "Stale knowledge entries detected",
            format!(
                "{} knowledge entries are marked stale because their source files changed or were removed.",
                counts.stale
            ),
            Some("Run `kern index` to incrementally refresh the index and re-derive knowledge."),
        );
    }

    // Freshness check against context.freshness_days.
    let cutoff = timestamp_days_ago(config.context.freshness_days);
    match store.list_knowledge(&kern_storage::KnowledgeFilter {
        include_stale: false,
        ..Default::default()
    }) {
        Ok(entries) => {
            let old_count = entries
                .iter()
                .filter(|entry| entry.observed_at.as_str() < cutoff.as_str())
                .count();
            if old_count > 0 {
                push_diagnostic(
                    diagnostics,
                    "knowledge_freshness",
                    "knowledge",
                    Severity::Warning,
                    "Some knowledge entries are older than the freshness window",
                    format!(
                        "{old_count} fresh entries were observed more than {} day(s) ago and will be penalized in context ranking.",
                        config.context.freshness_days
                    ),
                    Some("Review or re-verify stale-by-age knowledge; refresh derived facts with `kern index`."),
                );
            }
        }
        Err(err) => push_diagnostic(
            diagnostics,
            "knowledge_list_unreadable",
            "knowledge",
            Severity::Error,
            "Knowledge entries could not be listed",
            err.to_string(),
            None,
        ),
    }

    match store.count_indexed_files() {
        Ok(0) => push_diagnostic(
            diagnostics,
            "no_indexed_files",
            "knowledge",
            Severity::Warning,
            "No project files are indexed",
            "The incremental file index is empty.",
            Some("Run `kern index` from the project root."),
        ),
        Ok(count) => {
            report.indexed_files = Some(count);
            push_diagnostic(
                diagnostics,
                "indexed_files",
                "knowledge",
                Severity::Ok,
                "Project files are indexed",
                format!("{count} files tracked in the incremental index."),
                None,
            );
        }
        Err(err) => push_diagnostic(
            diagnostics,
            "indexed_files_unreadable",
            "knowledge",
            Severity::Error,
            "Indexed file count could not be read",
            err.to_string(),
            None,
        ),
    }
}

fn check_index_freshness(
    project: &ProjectPaths,
    config: &ProjectConfig,
    store: &Store,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let scan = match kern_project::scan_project(project, config) {
        Ok(scan) => scan,
        Err(err) => {
            push_diagnostic(
                diagnostics,
                "index_scan_failed",
                "knowledge",
                Severity::Warning,
                "Project files could not be scanned for freshness",
                err.to_string(),
                Some("Check file permissions and run `kern doctor --json` for details."),
            );
            return;
        }
    };
    let existing = match store.list_indexed_files() {
        Ok(existing) => existing,
        Err(err) => {
            push_diagnostic(
                diagnostics,
                "indexed_files_unreadable",
                "knowledge",
                Severity::Error,
                "Indexed files could not be read for freshness comparison",
                err.to_string(),
                None,
            );
            return;
        }
    };
    let diff = kern_project::diff_files(&scan.files, &existing);
    let added = diff.new_files.len();
    let changed = diff.changed_files.len();
    let removed = diff.removed_paths.len();
    if added == 0 && changed == 0 && removed == 0 {
        push_diagnostic(
            diagnostics,
            "index_fresh",
            "knowledge",
            Severity::Ok,
            "Project index is fresh",
            format!(
                "{} indexed file(s) match the working tree by SHA-256.",
                scan.files.len()
            ),
            None,
        );
    } else {
        push_diagnostic(
            diagnostics,
            "index_stale",
            "knowledge",
            Severity::Warning,
            "Project index is out of date",
            format!(
                "{added} new, {changed} changed and {removed} removed file(s) are not reflected in the index."
            ),
            Some("Run `kern index` now, or connect hooks/MCP once so refresh happens automatically on session and prompt events."),
        );
    }
}

fn check_exports(project: &ProjectPaths, diagnostics: &mut Vec<Diagnostic>) {
    let overview = project.exports_dir.join("OVERVIEW.md");
    if overview.is_file() {
        push_diagnostic(
            diagnostics,
            "exports_present",
            "knowledge",
            Severity::Ok,
            "Generated exports present",
            format!(
                "Markdown exports exist in {}.",
                project.exports_dir.display()
            ),
            None,
        );
    } else {
        push_diagnostic(
            diagnostics,
            "exports_missing",
            "knowledge",
            Severity::Info,
            "No generated exports found",
            "Human-readable Markdown and JSON exports are optional but make knowledge portable and reviewable.",
            Some("Run `kern export` to write .kern/exports/."),
        );
    }
}

fn check_coordination(
    store: &Store,
    config: &ProjectConfig,
    report: &mut ProjectReport,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let now = now_rfc3339();
    let cutoff = timestamp_after_seconds(-(config.coordination.session_stale_seconds as i64));

    match store.list_sessions(true, 1000) {
        Ok(active) => {
            report.active_sessions = Some(active.len());
            let active_ids: HashSet<&str> = active.iter().map(|s| s.id.as_str()).collect();
            match store.stale_sessions(&cutoff) {
                Ok(stale) => {
                    report.stale_sessions = Some(stale.len());
                    if !stale.is_empty() {
                        let ids: Vec<&str> = stale.iter().take(5).map(|s| s.id.as_str()).collect();
                        push_diagnostic(
                            diagnostics,
                            "stale_sessions",
                            "coordination",
                            Severity::Warning,
                            "Stale active sessions detected",
                            format!(
                                "{} active session(s) have not sent a heartbeat in the last {}s: {}",
                                stale.len(),
                                config.coordination.session_stale_seconds,
                                ids.join(", ")
                            ),
                            Some("End abandoned sessions with `kern sessions end <id>` or send a heartbeat with `kern sessions heartbeat <id>`."),
                        );
                    }
                }
                Err(err) => push_diagnostic(
                    diagnostics,
                    "stale_sessions_unreadable",
                    "coordination",
                    Severity::Error,
                    "Stale sessions could not be checked",
                    err.to_string(),
                    None,
                ),
            }

            match store.list_locks(true) {
                Ok(locks) => {
                    let expired: Vec<_> = locks
                        .iter()
                        .filter(|lock| lock.expires_at.as_str() <= now.as_str())
                        .collect();
                    report.expired_locks = Some(expired.len());
                    if !expired.is_empty() {
                        push_diagnostic(
                            diagnostics,
                            "expired_locks",
                            "coordination",
                            Severity::Warning,
                            "Expired cooperative locks remain",
                            format!(
                                "{} lock(s) are past their expiry time and still stored.",
                                expired.len()
                            ),
                            Some("Run `kern locks expire` to reap expired locks."),
                        );
                    }
                    let orphaned: Vec<_> = locks
                        .iter()
                        .filter(|lock| lock.expires_at.as_str() > now.as_str())
                        .filter(|lock| !active_ids.contains(lock.session_id.as_str()))
                        .collect();
                    if !orphaned.is_empty() {
                        let resources: Vec<&str> = orphaned
                            .iter()
                            .take(5)
                            .map(|l| l.resource.as_str())
                            .collect();
                        push_diagnostic(
                            diagnostics,
                            "orphaned_locks",
                            "coordination",
                            Severity::Warning,
                            "Locks are held by inactive sessions",
                            format!(
                                "{} active lock(s) are held by ended or unknown sessions: {}",
                                orphaned.len(),
                                resources.join(", ")
                            ),
                            Some("Release these locks with `kern locks release <resource> --force` after confirming no agent is using them."),
                        );
                    }
                }
                Err(err) => push_diagnostic(
                    diagnostics,
                    "locks_unreadable",
                    "coordination",
                    Severity::Error,
                    "Locks could not be read",
                    err.to_string(),
                    None,
                ),
            }

            match store.list_tasks(
                &TaskFilter {
                    include_terminal: false,
                    ..TaskFilter::default()
                },
                500,
            ) {
                Ok(tasks) => {
                    report.open_tasks = Some(tasks.len());
                    let unowned: Vec<&str> = tasks
                        .iter()
                        .filter(|task| {
                            task.status == kern_core::models::TaskStatus::InProgress
                                && task.owner_session.is_none()
                        })
                        .map(|task| task.id.as_str())
                        .collect();
                    if !unowned.is_empty() {
                        push_diagnostic(
                            diagnostics,
                            "unowned_tasks",
                            "coordination",
                            Severity::Warning,
                            "In-progress tasks have no owner",
                            format!("{} in-progress task(s) have no owner session: {}", unowned.len(), unowned.join(", ")),
                            Some("Claim or release these tasks with `kern tasks claim` / `kern tasks release`."),
                        );
                    }

                    // Owner no longer active
                    let orphaned_tasks: Vec<&str> = tasks
                        .iter()
                        .filter(|task| {
                            task.owner_session
                                .as_deref()
                                .is_some_and(|owner| !active_ids.contains(owner))
                        })
                        .map(|task| task.id.as_str())
                        .collect();
                    if !orphaned_tasks.is_empty() {
                        push_diagnostic(
                            diagnostics,
                            "orphaned_tasks",
                            "coordination",
                            Severity::Warning,
                            "Tasks are owned by inactive sessions",
                            format!(
                                "{} non-terminal task(s) are owned by ended or unknown sessions: {}",
                                orphaned_tasks.len(),
                                orphaned_tasks.join(", ")
                            ),
                            Some("Transfer ownership with `kern tasks handoff` or release with `kern tasks release --force`."),
                        );
                    }

                    // Overlapping declared files between tasks with different owners
                    let mut conflicts: Vec<String> = Vec::new();
                    let mut by_file: BTreeMap<&str, Vec<&kern_core::models::Task>> =
                        BTreeMap::new();
                    for task in &tasks {
                        for file in &task.files {
                            by_file.entry(file.as_str()).or_default().push(task);
                        }
                    }
                    for (file, owners) in by_file {
                        if owners.len() < 2 {
                            continue;
                        }
                        let distinct: HashSet<Option<&str>> =
                            owners.iter().map(|t| t.owner_session.as_deref()).collect();
                        if distinct.len() > 1 && distinct.iter().any(|owner| owner.is_some()) {
                            let ids: Vec<&str> = owners.iter().map(|t| t.id.as_str()).collect();
                            conflicts.push(format!("{file} ({})", ids.join(", ")));
                        }
                    }
                    if !conflicts.is_empty() {
                        push_diagnostic(
                            diagnostics,
                            "task_conflicts",
                            "coordination",
                            Severity::Warning,
                            "Overlapping task ownership detected",
                            format!(
                                "Multiple non-terminal tasks with different owners declare the same files: {}",
                                conflicts.join("; ")
                            ),
                            Some("Coordinate with other sessions or use `kern tasks list` / messages before editing shared files."),
                        );
                    }
                }
                Err(err) => push_diagnostic(
                    diagnostics,
                    "tasks_unreadable",
                    "coordination",
                    Severity::Error,
                    "Tasks could not be read",
                    err.to_string(),
                    None,
                ),
            }
        }
        Err(err) => push_diagnostic(
            diagnostics,
            "sessions_unreadable",
            "coordination",
            Severity::Error,
            "Sessions could not be read",
            err.to_string(),
            None,
        ),
    }
}

fn check_retention(store: &Store, config: &ProjectConfig, diagnostics: &mut Vec<Diagnostic>) {
    let audit_cutoff = timestamp_days_ago(config.retention.audit_days);
    if let Ok(total) = store.count_audit() {
        let old = store
            .list_audit(&AuditFilter {
                since: None,
                limit: 1_000_000,
                ..Default::default()
            })
            .map(|records| {
                records
                    .iter()
                    .filter(|record| record.ts.as_str() < audit_cutoff.as_str())
                    .count()
            })
            .unwrap_or(0);
        if old > 0 {
            push_diagnostic(
                diagnostics,
                "audit_retention",
                "audit",
                Severity::Info,
                "Audit records exceed retention window",
                format!(
                    "{old} of {total} audit records are older than {} day(s). Nothing is deleted automatically.",
                    config.retention.audit_days
                ),
                Some("Run `kern audit prune` to apply configured retention."),
            );
        }
    }
    let sessions_cutoff = timestamp_days_ago(config.retention.ended_sessions_days);
    if let Ok(ended) = store.list_sessions(false, 1000) {
        let old_ended = ended
            .iter()
            .filter(|s| s.status == kern_core::models::SessionStatus::Ended)
            .filter(|s| s.last_seen_at.as_str() < sessions_cutoff.as_str())
            .count();
        if old_ended > 0 {
            push_diagnostic(
                diagnostics,
                "session_retention",
                "audit",
                Severity::Info,
                "Ended sessions exceed retention window",
                format!(
                    "{old_ended} ended session(s) are older than {} day(s).",
                    config.retention.ended_sessions_days
                ),
                Some("Run `kern audit prune` to apply configured retention."),
            );
        }
    }
}

fn check_plugins(project: &ProjectPaths, global: &GlobalConfig, diagnostics: &mut Vec<Diagnostic>) {
    if !project.plugins_dir.is_dir() {
        return;
    }
    let discovered = discover_plugins(&project.plugins_dir);
    for plugin in &discovered {
        let display = plugin.id.clone().unwrap_or_else(|| {
            plugin
                .directory
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "unknown".into())
        });
        match (&plugin.manifest, &plugin.error) {
            (Some(manifest), _) => match evaluate_trust(&global.plugins, manifest) {
                PluginTrust::Loadable => push_diagnostic(
                    diagnostics,
                    "plugin_trusted",
                    "plugins",
                    Severity::Ok,
                    "Plugin manifest is valid and trusted",
                    format!(
                        "Plugin `{}` is valid and trusted in config. Phase 1 validates manifests only; no plugin code is executed.",
                        manifest.id
                    ),
                    None,
                ),
                PluginTrust::Disabled | PluginTrust::Untrusted => push_diagnostic(
                    diagnostics,
                    "plugin_not_trusted",
                    "plugins",
                    Severity::Info,
                    "Plugin manifest present but not trusted",
                    format!(
                        "Plugin `{}` is valid but is not enabled/trusted in ~/.kern/config.toml. No plugin code is executed in Phase 1.",
                        manifest.id
                    ),
                    Some("Add the plugin id to plugins.trusted and set plugins.enabled = true only after reviewing it."),
                ),
                PluginTrust::Invalid => {}
            },
            (None, _) => push_diagnostic(
                diagnostics,
                "plugin_invalid",
                "plugins",
                Severity::Warning,
                "Invalid plugin manifest",
                format!(
                    "{}: {}",
                    plugin.manifest_path.display(),
                    plugin
                        .error
                        .clone()
                        .unwrap_or_else(|| format!("plugin `{display}` could not be loaded"))
                ),
                Some("Fix the manifest at .kern/plugins/<name>/kern-plugin.toml; invalid plugins are never loaded."),
            ),
        }
    }
}

fn check_checkpoints(project: &ProjectPaths, diagnostics: &mut Vec<Diagnostic>) {
    if !project.checkpoints_dir.is_dir() {
        return;
    }
    let mut corrupt = Vec::new();
    if let Ok(entries) = fs::read_dir(&project.checkpoints_dir) {
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|path| path.is_dir())
            .collect();
        paths.sort();
        for dir in paths {
            let id = dir
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            if let Err(err) = kern_project::load_checkpoint(project, &id) {
                corrupt.push(format!("{id}: {err}"));
            }
        }
    }
    if !corrupt.is_empty() {
        push_diagnostic(
            diagnostics,
            "checkpoint_corrupt",
            "checkpoints",
            Severity::Warning,
            "Corrupt checkpoint manifests detected",
            corrupt.join("; "),
            Some("Restore is refused for corrupt checkpoints. Remove the affected .kern/checkpoints/<id> directory after reviewing it."),
        );
    }
}

fn inspect_harness(
    adapter: &AdapterManifest,
    project: Option<&ProjectPaths>,
    probe: &EnvProbe,
    diagnostics: &mut Vec<Diagnostic>,
) -> HarnessStatus {
    let executable: Option<PathBuf> = executable_names(&adapter.id)
        .iter()
        .find_map(|name| probe.find_executable(name));
    let installed = executable.is_some();

    let mut hook_configs = Vec::new();
    let mut hook_config_present = false;
    let mut mcp_files: Vec<PathBuf> = Vec::new();

    if let Some(project) = project {
        for (rel, kind) in project_config_candidates(&adapter.id) {
            let full = project.root.join(rel);
            let (status, diagnostic) = inspect_config_file(&full, rel);
            if status.exists && matches!(*kind, "hook") {
                hook_config_present = true;
            }
            if status.exists && matches!(*kind, "mcp") {
                mcp_files.push(full.clone());
            }
            if let Some(diagnostic) = diagnostic {
                diagnostics.push(diagnostic);
            }
            hook_configs.push(status);
        }
    }

    // Machine-level MCP config locations a user would plausibly use.
    if let Some(home) = &probe.home_dir {
        let home_mcp_candidates: &[&str] = match adapter.id.as_str() {
            "claude-code" => &[".claude.json"],
            "claude-desktop" => &[
                "Library/Application Support/Claude/claude_desktop_config.json",
                ".config/Claude/claude_desktop_config.json",
            ],
            "codex" => &[".codex/config.toml"],
            "gemini-cli" => &[".gemini/settings.json"],
            "cursor" => &[".cursor/mcp.json"],
            "opencode" => &[".config/opencode/opencode.json"],
            "windsurf" => &[
                ".codeium/windsurf/mcp_config.json",
                ".config/devin/mcp_config.json",
            ],
            "copilot" => &[".copilot/mcp-config.json"],
            "cline" => &[".cline/data/settings/cline_mcp_settings.json"],
            "t3-code" => &[".t3/userdata/settings.json"],
            _ => &[],
        };
        for rel in home_mcp_candidates {
            let path = home.join(rel);
            if path.is_file() {
                mcp_files.push(path);
            }
        }
        // Global instructions existence is checked only via tilde hook paths
        // for reporting; we do not read user instruction files here.
        for hook_path in &adapter.hook_config_paths {
            if let Some(path) = expand_tilde(hook_path, Some(home)) {
                if path.is_file() {
                    let (status, diagnostic) = inspect_config_file(&path, hook_path.as_str());
                    if status.exists {
                        hook_config_present = true;
                    }
                    if let Some(diagnostic) = diagnostic {
                        diagnostics.push(diagnostic);
                    }
                    hook_configs.push(status);
                }
            }
        }
    }

    // Deduplicate mcp files before heuristic detection.
    let mut seen = HashSet::new();
    mcp_files.retain(|path| seen.insert(path.clone()));
    let mcp_configured = kern_mcp_configured(&mcp_files);

    if installed && !mcp_configured && adapter.mcp.client == Support::Supported {
        push_diagnostic(
            diagnostics,
            "mcp_not_configured",
            "integration",
            Severity::Info,
            &format!("Kern MCP is not configured for {}", adapter.display_name),
            format!(
                "{} was found on PATH but no Kern MCP server entry was detected in its project or user config.",
                executable
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| adapter.display_name.clone())
            ),
            Some("Add a stdio MCP server `kern` with args `[\"mcp\"]` in the harness config (see docs/guide/mcp.md)."),
        );
    }
    if installed && adapter.capabilities.block_tool_calls == Support::Unsupported {
        // Nothing to warn about: some harnesses integrate through MCP only.
    }

    HarnessStatus {
        id: adapter.id.clone(),
        display_name: adapter.display_name.clone(),
        installed,
        executable: executable.map(|p| p.display().to_string()),
        verification: adapter.verification,
        runtime_tested: adapter.runtime_tested,
        mechanisms: adapter.mechanisms.clone(),
        capabilities: adapter.capabilities,
        mcp_client: adapter.mcp.client,
        hook_config_present,
        hook_configs,
        kern_mcp_configured: mcp_configured,
        notes: adapter.notes.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kern_core::models::{LockMode, NewAudit, NewKnowledge, NewSession, NewTask};
    use kern_core::provenance::{KnowledgeKind, Provenance};
    use kern_project::InitOptions;
    use kern_storage::Store;
    use std::fs;

    /// Simulate time passing or external state changes between store handles.
    fn exec_db(path: &Path, sql: &str) {
        let conn = rusqlite::Connection::open(path).unwrap();
        conn.execute_batch(sql).unwrap();
    }

    fn init_project(root: &Path, home: &Path) -> (ProjectPaths, KernPaths) {
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"docfixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        fs::write(root.join("src/lib.rs"), "pub fn hi() {}\n").unwrap();
        fs::write(root.join("README.md"), "# Doc Fixture\n\nA test project.\n").unwrap();
        let project = ProjectPaths::new(root);
        let kerns = KernPaths::with_home(home);
        kern_project::initialize_project(
            &project,
            &kerns,
            &GlobalConfig::default(),
            &InitOptions::default(),
        )
        .unwrap();
        (project, kerns)
    }

    fn env_with_path(path_dir: Option<&Path>, home: &Path) -> EnvProbe {
        EnvProbe {
            path_env: path_dir.map(|p| p.as_os_str().to_os_string()),
            home_dir: Some(home.to_path_buf()),
        }
    }

    fn find<'a>(report: &'a DoctorReport, id: &str) -> Option<&'a Diagnostic> {
        report.diagnostics.iter().find(|d| d.id == id)
    }

    #[test]
    fn healthy_project_has_no_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let (project, kerns) = init_project(&tmp.path().join("proj"), &tmp.path().join("home"));
        let report = run_doctor_with_env(Some(&project), &kerns, &env_with_path(None, tmp.path()));
        assert_eq!(
            report.summary.errors, 0,
            "diagnostics: {:#?}",
            report.diagnostics
        );
        assert!(find(&report, "database_integrity").is_some());
        assert!(find(&report, "database_schema").is_some());
        assert!(find(&report, "knowledge_present").is_some());
        assert_eq!(
            report.project.as_ref().unwrap().policy_enforcement,
            PolicyEnforcement::AdvisoryOnly
        );
        assert!(find(&report, "policy_advisory").is_some());
        assert!(find(&report, "no_harnesses_detected").is_some());
    }

    #[test]
    fn doctor_is_read_only() {
        let tmp = tempfile::tempdir().unwrap();
        let (project, kerns) = init_project(&tmp.path().join("proj"), &tmp.path().join("home"));
        let before = fs::read(&project.db).unwrap();
        let before_exports = fs::read(project.exports_dir.join("OVERVIEW.md")).unwrap();
        let report = run_doctor_with_env(Some(&project), &kerns, &env_with_path(None, tmp.path()));
        assert!(!report.diagnostics.is_empty());
        let after = fs::read(&project.db).unwrap();
        let after_exports = fs::read(project.exports_dir.join("OVERVIEW.md")).unwrap();
        assert_eq!(before, after, "doctor must not modify the database");
        assert_eq!(before_exports, after_exports);
        // No unexpected new files under .kern (WAL/SHM may already exist).
        let state_files: Vec<String> = fs::read_dir(&project.state_dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().to_string()))
            .collect();
        for name in &state_files {
            assert!(
                ["kern.db", "kern.db-wal", "kern.db-shm"].contains(&name.as_str()),
                "unexpected state file: {name}"
            );
        }
    }

    #[test]
    fn broken_hook_config_and_policy_hook_detection() {
        let tmp = tempfile::tempdir().unwrap();
        let (project, kerns) = init_project(&tmp.path().join("proj"), &tmp.path().join("home"));
        fs::create_dir_all(project.root.join(".claude")).unwrap();
        fs::write(project.root.join(".claude/settings.json"), "{ not json").unwrap();
        let report = run_doctor_with_env(Some(&project), &kerns, &env_with_path(None, tmp.path()));
        assert!(find(&report, "broken_hook_config").is_some());
        assert!(find(&report, "policy_advisory").is_some());

        // Valid config that invokes the Kern hook clears the advisory warning.
        fs::write(
            project.root.join(".claude/settings.json"),
            r#"{"hooks":{"PreToolUse":[{"matcher":"*","hooks":[{"type":"command","command":"kern hook claude-code"}]}]}}"#,
        )
        .unwrap();
        let report = run_doctor_with_env(Some(&project), &kerns, &env_with_path(None, tmp.path()));
        assert!(find(&report, "broken_hook_config").is_none());
        assert!(find(&report, "policy_advisory").is_none());
        assert_eq!(
            report.project.as_ref().unwrap().policy_enforcement,
            PolicyEnforcement::HookConfigured
        );
    }

    #[test]
    fn enforcement_detection_requires_structured_claude_pretooluse_hook() {
        let tmp = tempfile::tempdir().unwrap();
        let (project, kerns) = init_project(&tmp.path().join("proj"), &tmp.path().join("home"));
        // Substring in an unrelated config file is not enforcement evidence.
        fs::create_dir_all(project.root.join(".cursor")).unwrap();
        fs::write(
            project.root.join(".cursor/hooks.json"),
            r#"{"version":1,"hooks":{"preToolUse":[{"command":"kern hook claude-code"}]}}"#,
        )
        .unwrap();
        let report = run_doctor_with_env(Some(&project), &kerns, &env_with_path(None, tmp.path()));
        assert!(find(&report, "policy_advisory").is_some());
        assert!(!report.project.as_ref().unwrap().kern_hook_configured);

        // A Claude settings file with only SessionStart is not blocking tool enforcement.
        fs::create_dir_all(project.root.join(".claude")).unwrap();
        fs::write(
            project.root.join(".claude/settings.json"),
            r#"{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"kern hook claude-code"}]}]}}"#,
        )
        .unwrap();
        let report = run_doctor_with_env(Some(&project), &kerns, &env_with_path(None, tmp.path()));
        assert!(find(&report, "policy_advisory").is_some());

        // Non-command handler types are ignored.
        fs::write(
            project.root.join(".claude/settings.json"),
            r#"{"hooks":{"PreToolUse":[{"hooks":[{"type":"prompt","command":"kern hook claude-code"}]}]}}"#,
        )
        .unwrap();
        let report = run_doctor_with_env(Some(&project), &kerns, &env_with_path(None, tmp.path()));
        assert!(find(&report, "policy_advisory").is_some());

        // Proper structured PreToolUse command handler counts.
        fs::write(
            project.root.join(".claude/settings.json"),
            r#"{"hooks":{"PreToolUse":[{"matcher":"*","hooks":[{"type":"command","command":"/usr/local/bin/kern.exe hook claude-code"}]}]}}"#,
        )
        .unwrap();
        let report = run_doctor_with_env(Some(&project), &kerns, &env_with_path(None, tmp.path()));
        assert!(find(&report, "policy_hook_detected").is_some());
        assert!(!find(&report, "policy_advisory").is_some());
        assert!(report.project.as_ref().unwrap().kern_hook_configured);
        // The synthetic PATH has no kern executable, so doctor warns about
        // hook command resolution without failing the project.
        assert!(find(&report, "kern_binary_not_on_path").is_some());

        // The current, narrower PreToolUse matcher also counts as enforcement.
        fs::write(
            project.root.join(".claude/settings.json"),
            r#"{"hooks":{"PreToolUse":[{"matcher":"Bash|PowerShell|Edit|Write|MultiEdit|NotebookEdit","hooks":[{"type":"command","command":"kern hook claude-code"}]}]}}"#,
        )
        .unwrap();
        let report = run_doctor_with_env(Some(&project), &kerns, &env_with_path(None, tmp.path()));
        assert!(find(&report, "policy_hook_detected").is_some());
        assert!(!find(&report, "policy_advisory").is_some());
        assert!(report.project.as_ref().unwrap().kern_hook_configured);
    }

    #[test]
    fn invalid_project_config_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let (project, kerns) = init_project(&tmp.path().join("proj"), &tmp.path().join("home"));
        fs::write(&project.config, "this is = [not valid toml").unwrap();
        let report = run_doctor_with_env(Some(&project), &kerns, &env_with_path(None, tmp.path()));
        assert!(report.has_errors());
        assert!(find(&report, "project_config_invalid").is_some());
    }

    #[test]
    fn stale_knowledge_locks_sessions_and_tasks_are_reported() {
        let tmp = tempfile::tempdir().unwrap();
        let (project, kerns) = init_project(&tmp.path().join("proj"), &tmp.path().join("home"));
        let mut store = Store::open(&project.db).unwrap();
        let session = store
            .register_session(&NewSession::new("claude-code"))
            .unwrap();
        store
            .set_session_last_seen(&session.id, "2020-01-01T00:00:00Z")
            .unwrap();
        store
            .acquire_lock(
                "file:src/lib.rs",
                &session.id,
                LockMode::Exclusive,
                None,
                60,
            )
            .unwrap();
        store
            .insert_knowledge(&NewKnowledge {
                kind: KnowledgeKind::Fact,
                title: "Old fact".into(),
                content: "Old fact content".into(),
                provenance: Provenance::VerifiedFact,
                source: Some("test".into()),
                source_path: Some("old.txt".into()),
                confidence: None,
                critical: false,
                tags: vec![],
                observed_at: Some("2001-01-01T00:00:00Z".into()),
                valid_until: None,
                owner: None,
            })
            .unwrap();
        store
            .mark_stale_by_source_path("old.txt", "2026-01-01T00:00:00Z")
            .unwrap();
        store
            .insert_knowledge(&NewKnowledge {
                kind: KnowledgeKind::Fact,
                title: "Aged but fresh fact".into(),
                content: "Observed long ago and never marked stale".into(),
                provenance: Provenance::VerifiedFact,
                source: Some("manual".into()),
                source_path: None,
                confidence: None,
                critical: false,
                tags: vec![],
                observed_at: Some("2001-01-01T00:00:00Z".into()),
                valid_until: None,
                owner: None,
            })
            .unwrap();
        let mut task = NewTask::new("Unowned work");
        task.files = vec!["src/lib.rs".into()];
        let task = store.create_task(&task).unwrap();
        store
            .append_audit(&NewAudit::info("test.old", serde_json::json!({})))
            .unwrap();
        drop(store);
        exec_db(
            &project.db,
            "UPDATE locks SET expires_at = '2000-01-01T00:00:00Z';
             UPDATE tasks SET status = 'in_progress', owner_session = NULL;
             UPDATE audit SET ts = '2000-01-01T00:00:00Z';",
        );
        let _ = task;

        let report = run_doctor_with_env(Some(&project), &kerns, &env_with_path(None, tmp.path()));
        assert!(find(&report, "stale_knowledge").is_some());
        assert!(find(&report, "stale_sessions").is_some());
        assert!(find(&report, "expired_locks").is_some());
        assert!(find(&report, "unowned_tasks").is_some());
        assert!(find(&report, "audit_retention").is_some());
        assert!(find(&report, "knowledge_freshness").is_some());
        let pr = report.project.as_ref().unwrap();
        assert_eq!(pr.stale_knowledge, Some(1));
        assert_eq!(pr.expired_locks, Some(1));
    }

    #[test]
    fn broken_plugin_manifest_is_reported() {
        let tmp = tempfile::tempdir().unwrap();
        let (project, kerns) = init_project(&tmp.path().join("proj"), &tmp.path().join("home"));
        fs::create_dir_all(project.plugins_dir.join("bad")).unwrap();
        fs::write(
            project.plugins_dir.join("bad/kern-plugin.toml"),
            "schema_version = \"99\"\nid = \"Bad ID!\"\nname = \"\"\n",
        )
        .unwrap();
        let report = run_doctor_with_env(Some(&project), &kerns, &env_with_path(None, tmp.path()));
        assert!(find(&report, "plugin_invalid").is_some());
    }

    #[test]
    fn installed_harness_detected_via_path_probe() {
        let tmp = tempfile::tempdir().unwrap();
        let (project, kerns) = init_project(&tmp.path().join("proj"), &tmp.path().join("home"));
        let bin = tmp.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        let exe_name = if cfg!(windows) {
            "claude.exe"
        } else {
            "claude"
        };
        fs::write(bin.join(exe_name), "fake").unwrap();
        let probe = env_with_path(Some(&bin), tmp.path());
        let report = run_doctor_with_env(Some(&project), &kerns, &probe);
        let claude = report
            .harnesses
            .iter()
            .find(|h| h.id == "claude-code")
            .unwrap();
        assert!(claude.installed);
        assert!(claude.executable.as_deref().unwrap().ends_with(exe_name));
        assert!(find(&report, "mcp_not_configured").is_some());
    }

    #[test]
    fn coexistence_detects_other_systems_and_kern_name_collisions() {
        let tmp = tempfile::tempdir().unwrap();
        let (project, kerns) = init_project(&tmp.path().join("proj"), &tmp.path().join("home"));
        fs::write(project.root.join("CLAUDE.md"), "# Project notes\n").unwrap();
        fs::write(
            project.root.join(".mcp.json"),
            r#"{"mcpServers":{"kern":{"command":"other-agent","args":["mcp"]},"memory":{"command":"npx","args":["@modelcontextprotocol/server-memory"]}}}"#,
        )
        .unwrap();
        let home = tmp.path().join("home");
        fs::create_dir_all(home.join(".codex")).unwrap();
        fs::write(
            home.join(".codex/config.toml"),
            "[mcp_servers.mem0]\ncommand = \"mem0-mcp\"\nargs = []\n",
        )
        .unwrap();
        let report = run_doctor_with_env(Some(&project), &kerns, &env_with_path(None, &home));
        assert!(!report.has_errors());
        assert!(report
            .coexistence
            .detected_systems
            .iter()
            .any(|item| item == "instructions:CLAUDE.md"));
        assert!(report
            .coexistence
            .detected_systems
            .iter()
            .any(|item| item == "mcp:.mcp.json#memory"));
        assert!(report
            .coexistence
            .detected_systems
            .iter()
            .any(|item| item == "mcp:~/.codex/config.toml#mem0"));
        assert_eq!(report.coexistence.conflicts.len(), 1);
        assert!(find(&report, "mcp_name_conflict").is_some());
        assert!(find(&report, "coexistence_detected").is_some());
        assert_eq!(report.coexistence.mcp_server_key, "kern");
        assert_eq!(report.coexistence.tool_prefix, "kern_");

        // A real Kern entry is namespaced correctly and is not a conflict.
        fs::write(
            project.root.join(".mcp.json"),
            r#"{"mcpServers":{"kern":{"command":"kern","args":["mcp"]},"memory":{"command":"npx","args":["memory"]}}}"#,
        )
        .unwrap();
        let report = run_doctor_with_env(Some(&project), &kerns, &env_with_path(None, &home));
        assert!(report.coexistence.conflicts.is_empty());
        assert!(find(&report, "mcp_name_conflict").is_none());
        assert!(report
            .coexistence
            .detected_systems
            .iter()
            .any(|item| item == "mcp:.mcp.json#memory"));
    }

    #[test]
    fn machine_level_mcp_config_is_detected() {
        let tmp = tempfile::tempdir().unwrap();
        let (project, kerns) = init_project(&tmp.path().join("proj"), &tmp.path().join("home"));
        fs::write(
            project.root.join(".mcp.json"),
            r#"{"mcpServers":{"kern":{"command":"kern","args":["mcp"]}}}"#,
        )
        .unwrap();
        let report = run_doctor_with_env(Some(&project), &kerns, &env_with_path(None, tmp.path()));
        let claude = report
            .harnesses
            .iter()
            .find(|h| h.id == "claude-code")
            .unwrap();
        assert!(claude.kern_mcp_configured);
    }

    #[test]
    fn no_project_still_checks_environment() {
        let tmp = tempfile::tempdir().unwrap();
        let kerns = KernPaths::with_home(tmp.path().join("home"));
        let report = run_doctor_with_env(None, &kerns, &env_with_path(None, tmp.path()));
        assert!(report.project.is_none());
        assert!(find(&report, "no_project").is_some());
        assert!(report.summary.errors == 0);
    }

    #[test]
    fn invalid_global_config_is_reported() {
        let tmp = tempfile::tempdir().unwrap();
        let kerns = KernPaths::with_home(tmp.path().join("home"));
        kerns.ensure_home().unwrap();
        fs::write(kerns.global_config(), "version = [").unwrap();
        let report = run_doctor_with_env(None, &kerns, &env_with_path(None, tmp.path()));
        assert!(find(&report, "global_config_invalid").is_some());
        assert!(report.has_errors());
    }
}
