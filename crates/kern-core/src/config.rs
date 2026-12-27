//! Layered configuration: machine-level global config and per-project config.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

use crate::error::{KernError, Result};
use crate::paths::{KernPaths, ProjectPaths};
use crate::{DEFAULT_CONTEXT_TOKENS, KERN_DIR};

/// Machine-level configuration stored in `~/.kern/config.toml`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct GlobalConfig {
    pub version: u32,
    pub redaction: RedactionConfig,
    pub plugins: PluginsConfig,
}

impl Default for GlobalConfig {
    fn default() -> Self {
        Self {
            version: 1,
            redaction: RedactionConfig::default(),
            plugins: PluginsConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RedactionConfig {
    /// Redact detected secrets from stored/exported content. Defaults to on.
    pub enabled: bool,
    pub extra_patterns: Vec<String>,
}

impl Default for RedactionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            extra_patterns: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PluginsConfig {
    /// Plugins are disabled by default; nothing is loaded or executed unless
    /// explicitly trusted by the developer.
    pub enabled: bool,
    pub trusted: Vec<String>,
}

impl GlobalConfig {
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = fs::read_to_string(path)?;
        let config: GlobalConfig = toml::from_str(&text)?;
        config.validate()?;
        Ok(config)
    }

    pub fn load_or_create(paths: &KernPaths) -> Result<Self> {
        let path = paths.global_config();
        if path.exists() {
            Self::load(&path)
        } else {
            let config = Self::default();
            paths.ensure_home()?;
            config.save(&path)?;
            Ok(config)
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let text = toml::to_string_pretty(self)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, text)?;
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        for pattern in &self.redaction.extra_patterns {
            let regex = regex::Regex::new(pattern).map_err(|err| {
                KernError::Config(format!("invalid redaction pattern `{pattern}`: {err}"))
            })?;
            if regex.is_match("") {
                return Err(KernError::Config(format!(
                    "redaction pattern `{pattern}` must not match empty text"
                )));
            }
        }
        Ok(())
    }
}

/// Project configuration stored in `<project>/.kern/config.toml`.
///
/// This file is safe to share: it contains no secrets, transcripts or
/// operational data. It is parsed as trusted configuration because only the
/// developer writes it; imported content can never modify it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ProjectConfig {
    pub project: ProjectSection,
    pub context: ContextSection,
    pub indexing: IndexingSection,
    pub policy: PolicySection,
    pub retention: RetentionSection,
    pub coordination: CoordinationSection,
    pub automation: AutomationSection,
    pub checks: ChecksSection,
    /// Adapter-specific settings. Values are opaque to core and interpreted by
    /// the matching adapter after capability checks.
    pub integrations: toml::Table,
}

impl Default for ProjectConfig {
    fn default() -> Self {
        Self {
            project: ProjectSection::default(),
            context: ContextSection::default(),
            indexing: IndexingSection::default(),
            policy: PolicySection::default(),
            retention: RetentionSection::default(),
            coordination: CoordinationSection::default(),
            automation: AutomationSection::default(),
            checks: ChecksSection::default(),
            integrations: toml::Table::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ProjectSection {
    /// Display name. When empty, the project directory name is used.
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ContextSection {
    /// Maximum estimated tokens for a generated context pack.
    pub max_tokens: usize,
    /// Maximum number of knowledge entries in a context pack.
    pub max_items: usize,
    /// Entries observed longer ago than this are flagged as stale in context.
    pub freshness_days: u32,
}

impl Default for ContextSection {
    fn default() -> Self {
        Self {
            max_tokens: DEFAULT_CONTEXT_TOKENS,
            max_items: 40,
            freshness_days: 90,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct IndexingSection {
    /// Additional glob patterns excluded from indexing (in addition to
    /// built-in ignores and `.gitignore`-style defaults).
    pub exclude: Vec<String>,
    pub max_file_bytes: u64,
    pub follow_symlinks: bool,
}

impl Default for IndexingSection {
    fn default() -> Self {
        Self {
            exclude: Vec::new(),
            max_file_bytes: 512 * 1024,
            follow_symlinks: false,
        }
    }
}

/// A single deterministic policy rule.
///
/// Evaluation order is documented in `kern-policy`: explicit deny wins over
/// require_approval, which wins over allow, which wins over the default.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PolicyRule {
    pub id: String,
    pub description: String,
    /// Action kind: `file_write`, `file_delete`, `command`, `dependency_add`,
    /// `deploy`, `network`, or `*`.
    pub action: String,
    /// Optional glob or regex `target` matched against the action target.
    pub target: String,
    /// `deny`, `require_approval`, `allow`, or `audit`.
    pub effect: String,
}

impl PolicyRule {
    pub fn new(
        id: impl Into<String>,
        description: impl Into<String>,
        action: impl Into<String>,
        target: impl Into<String>,
        effect: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            description: description.into(),
            action: action.into(),
            target: target.into(),
            effect: effect.into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PolicySection {
    /// Glob patterns for paths agents must never modify or delete.
    pub protected_paths: Vec<String>,
    /// Glob patterns for commands that are denied.
    pub restricted_commands: Vec<String>,
    /// Glob patterns for commands that require explicit human approval.
    pub approval_commands: Vec<String>,
    /// Package names/patterns that must not be added as dependencies.
    pub restricted_dependencies: Vec<String>,
    /// Additional structured rules.
    pub rules: Vec<PolicyRule>,
}

impl Default for PolicySection {
    fn default() -> Self {
        Self {
            protected_paths: vec![
                ".env".into(),
                ".env.*".into(),
                "**/.env".into(),
                "**/.env.*".into(),
                "**/*.pem".into(),
                "**/*.key".into(),
                ".git/**".into(),
                "**/.git/**".into(),
                ".kern/state/**".into(),
                "**/.kern/state/**".into(),
                ".kern/backups/**".into(),
                "**/.kern/backups/**".into(),
            ],
            restricted_commands: vec![
                "rm -rf /".into(),
                "rm -rf /*".into(),
                "rm -rf ~".into(),
                "mkfs*".into(),
                "dd if=* of=/dev/*".into(),
                "shutdown*".into(),
                "reboot*".into(),
                "git push --force*".into(),
                "git push -f*".into(),
            ],
            approval_commands: vec![
                "git push*".into(),
                "git clean -*f*".into(),
                "git clean --force*".into(),
                "git reset --hard*".into(),
                "deploy*".into(),
                "npm publish*".into(),
                "cargo publish*".into(),
            ],
            restricted_dependencies: Vec::new(),
            rules: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RetentionSection {
    pub audit_days: u32,
    pub usage_days: u32,
    pub ended_sessions_days: u32,
}

impl Default for RetentionSection {
    fn default() -> Self {
        Self {
            audit_days: 90,
            usage_days: 180,
            ended_sessions_days: 30,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CoordinationSection {
    /// Default time-to-live for cooperative locks.
    pub lock_ttl_seconds: u64,
    /// Sessions that have not sent a heartbeat for this long are reported stale.
    pub session_stale_seconds: u64,
}

impl Default for CoordinationSection {
    fn default() -> Self {
        Self {
            lock_ttl_seconds: 1800,
            session_stale_seconds: 300,
        }
    }
}

/// Invisible-by-default automation settings.
///
/// Once hooks or the MCP server are connected, Kern refreshes the index and
/// derived knowledge at session lifecycle and prompt boundaries without
/// requiring routine manual `kern index` calls. Refresh is throttled by
/// `refresh_interval_seconds` except at forced lifecycle boundaries.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AutomationSection {
    /// Refresh the project index automatically from hooks and MCP sessions.
    pub auto_refresh: bool,
    /// Minimum seconds between non-forced automatic refreshes. Zero refreshes
    /// on every eligible trigger.
    pub refresh_interval_seconds: u64,
}

impl Default for AutomationSection {
    fn default() -> Self {
        Self {
            auto_refresh: true,
            refresh_interval_seconds: 60,
        }
    }
}

/// One developer-configured local quality gate command.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CheckGate {
    pub name: String,
    pub command: String,
}

/// Quality gate settings and recorded local check commands.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ChecksSection {
    /// When true, task completion requires a passing check run (newer than the
    /// task's last update) for every configured gate, recorded with `--task`.
    pub require_for_task_completion: bool,
    /// Per-gate execution timeout in seconds (1..=3600).
    pub timeout_seconds: u64,
    /// Commands executed locally by `kern check run`. They are trusted
    /// developer configuration, never derived from imported knowledge.
    pub gates: Vec<CheckGate>,
}

impl Default for ChecksSection {
    fn default() -> Self {
        Self {
            require_for_task_completion: false,
            timeout_seconds: 300,
            gates: Vec::new(),
        }
    }
}

impl ProjectConfig {
    pub fn load(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path).map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                KernError::Config(format!("missing config file {}", path.display()))
            } else {
                KernError::Io(err)
            }
        })?;
        let config: ProjectConfig = toml::from_str(&text)?;
        config.validate()?;
        Ok(config)
    }

    pub fn load_from_project(project: &ProjectPaths) -> Result<Self> {
        Self::load(&project.config)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let text = toml::to_string_pretty(self)?;
        fs::write(path, text)?;
        Ok(())
    }

    /// Validate every pattern and rule so misconfiguration fails loudly
    /// instead of silently disabling enforcement.
    pub fn validate(&self) -> Result<()> {
        if self.context.max_tokens < 64 {
            return Err(KernError::Config(
                "context.max_tokens must be at least 64".into(),
            ));
        }
        if self.context.max_items == 0 {
            return Err(KernError::Config(
                "context.max_items must be greater than 0".into(),
            ));
        }
        if self.automation.refresh_interval_seconds > 31_536_000 {
            return Err(KernError::Config(
                "automation.refresh_interval_seconds must be at most 31536000".into(),
            ));
        }
        if self.checks.timeout_seconds == 0 || self.checks.timeout_seconds > 3600 {
            return Err(KernError::Config(
                "checks.timeout_seconds must be between 1 and 3600".into(),
            ));
        }
        if self.checks.gates.len() > 50 {
            return Err(KernError::Config(
                "checks.gates may contain at most 50 gates".into(),
            ));
        }
        let mut gate_names = std::collections::BTreeSet::new();
        for gate in &self.checks.gates {
            let name = gate.name.trim();
            if name.is_empty() {
                return Err(KernError::Config(
                    "check gate name must not be empty".into(),
                ));
            }
            if name.chars().count() > 100 {
                return Err(KernError::Config(
                    "check gate name must be at most 100 characters".into(),
                ));
            }
            if !gate_names.insert(name) {
                return Err(KernError::Config(format!(
                    "duplicate check gate name `{name}`"
                )));
            }
            if gate.command.trim().is_empty() {
                return Err(KernError::Config(format!(
                    "check gate `{name}` command must not be empty"
                )));
            }
        }
        for pattern in self
            .policy
            .protected_paths
            .iter()
            .chain(self.policy.restricted_commands.iter())
            .chain(self.policy.approval_commands.iter())
            .chain(self.policy.restricted_dependencies.iter())
            .chain(self.indexing.exclude.iter())
        {
            globset::GlobBuilder::new(pattern)
                .backslash_escape(false)
                .build()
                .map_err(|err| {
                    KernError::Config(format!("invalid glob pattern `{pattern}`: {err}"))
                })?;
        }
        let mut seen_ids = std::collections::BTreeSet::new();
        for rule in &self.policy.rules {
            if rule.id.trim().is_empty() {
                return Err(KernError::Config("policy rule id must not be empty".into()));
            }
            if !seen_ids.insert(rule.id.as_str()) {
                return Err(KernError::Config(format!(
                    "duplicate policy rule id `{}`",
                    rule.id
                )));
            }
            let effect = rule.effect.trim().to_ascii_lowercase().replace('-', "_");
            if !matches!(
                effect.as_str(),
                "deny" | "require_approval" | "requireapproval" | "approval" | "allow" | "audit"
            ) {
                return Err(KernError::Config(format!(
                    "policy rule `{}` has invalid effect `{}`",
                    rule.id, rule.effect
                )));
            }
            if rule.action.trim() != "*" {
                crate::action::parse_action_kind(&rule.action)?;
            }
            if !rule.target.is_empty() && rule.target != "*" {
                globset::GlobBuilder::new(&rule.target)
                    .backslash_escape(false)
                    .literal_separator(false)
                    .build()
                    .map_err(|err| {
                        KernError::Config(format!(
                            "policy rule `{}` has invalid target `{}`: {err}",
                            rule.id, rule.target
                        ))
                    })?;
            }
        }
        Ok(())
    }

    /// Effective project name (falls back to the directory name).
    pub fn effective_name(&self, project_root: &Path) -> String {
        if !self.project.name.trim().is_empty() {
            return self.project.name.trim().to_string();
        }
        project_root
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| "project".to_string())
    }
}

/// Write the project-local `.kern/.gitignore` that keeps operational data
/// (database, audit logs, checkpoints) out of version control by default.
pub fn write_kern_gitignore(project: &ProjectPaths) -> Result<()> {
    let contents = "\
# Generated by Kern. Operational data stays private by default.\n\
state/\n\
checkpoints/\n\
backups/\n\
*.db\n\
*.db-*\n\
*.sqlite\n\
*.sqlite-*\n\
*.log\n\
*.tmp\n\
.ignore\n\
";
    let path = project.kern_dir.join(".gitignore");
    fs::write(path, contents)?;
    write_kern_search_ignore(project)
}

/// Keep Kern's own files out of ripgrep-based searches: an agent looking for
/// project code should never pay for hits in generated exports.
pub fn write_kern_search_ignore(project: &ProjectPaths) -> Result<()> {
    let path = project.kern_dir.join(".ignore");
    if !path.exists() {
        fs::write(
            path,
            "# Generated by Kern: skip these files in code search.\n*\n",
        )?;
    }
    Ok(())
}

/// Marker comment placed at the top of generated config files.
pub const CONFIG_HEADER: &str = "\
# Kern project configuration (safe to commit).\n\
# Operational data lives under .kern/state/ and is ignored by .kern/.gitignore.\n";

/// Load project configuration from a discovered project, failing with a clear
/// message when the project is not initialized.
pub fn load_project_config(project: &ProjectPaths) -> Result<ProjectConfig> {
    if !project.config.exists() {
        return Err(KernError::NotInitialized(project.root.clone()));
    }
    ProjectConfig::load(&project.config)
}

/// Helper used by CLI output.
pub fn kern_dir_name() -> &'static str {
    KERN_DIR
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_valid() {
        ProjectConfig::default().validate().unwrap();
    }

    #[test]
    fn invalid_glob_is_rejected() {
        let mut config = ProjectConfig::default();
        config.policy.protected_paths.push("[".into());
        assert!(config.validate().is_err());
    }

    #[test]
    fn duplicate_rule_ids_are_rejected() {
        let mut config = ProjectConfig::default();
        config
            .policy
            .rules
            .push(PolicyRule::new("r1", "d", "command", "sudo *", "deny"));
        config
            .policy
            .rules
            .push(PolicyRule::new("r1", "d", "command", "ssh *", "deny"));
        assert!(config.validate().is_err());
    }

    #[test]
    fn config_round_trips_through_toml() {
        let config = ProjectConfig::default();
        let text = toml::to_string_pretty(&config).unwrap();
        let parsed: ProjectConfig = toml::from_str(&text).unwrap();
        assert_eq!(config, parsed);
    }

    #[test]
    fn older_config_without_automation_uses_defaults() {
        let config: ProjectConfig = toml::from_str("[project]\nname = \"old\"\n").unwrap();
        assert_eq!(config.project.name, "old");
        assert!(config.automation.auto_refresh);
        assert_eq!(config.automation.refresh_interval_seconds, 60);
    }

    #[test]
    fn absurd_refresh_interval_is_rejected() {
        let mut config = ProjectConfig::default();
        config.automation.refresh_interval_seconds = 31_536_001;
        assert!(config.validate().is_err());
    }

    #[test]
    fn check_gates_validate_names_commands_and_timeout() {
        let mut config = ProjectConfig::default();
        assert!(!config.checks.require_for_task_completion);
        assert_eq!(config.checks.timeout_seconds, 300);
        config.checks.gates = vec![
            CheckGate {
                name: "fmt".into(),
                command: "cargo fmt --all -- --check".into(),
            },
            CheckGate {
                name: "test".into(),
                command: "cargo test".into(),
            },
        ];
        config.validate().unwrap();

        let mut duplicate = config.clone();
        duplicate.checks.gates[1].name = "fmt".into();
        assert!(duplicate.validate().is_err());

        let mut blank = config.clone();
        blank.checks.gates[0].command = "   ".into();
        assert!(blank.validate().is_err());

        let mut timeout = config.clone();
        timeout.checks.timeout_seconds = 0;
        assert!(timeout.validate().is_err());
    }
}
