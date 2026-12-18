//! Versioned plugin manifests, permission model and trust evaluation.
//!
//! Phase 1 of the plugin system is **declarative only**: a plugin is a
//! directory containing a `kernel-plugin.toml` manifest. Nothing in this crate
//! loads, executes or links plugin code. Discovery merely parses manifests and
//! reports errors per directory; [`evaluate_trust`] only says whether a
//! manifest *would* be eligible for loading in a future phase, and only when
//! plugins are enabled and the plugin id is explicitly listed in the
//! developer-controlled global configuration.
//!
//! Manifests describe capabilities the plugin may request. Requests are
//! declarations, not grants: a manifest can never grant itself trust, and an
//! untrusted or disabled plugin is reported as such regardless of what its
//! manifest claims.

use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use kernel_core::config::PluginsConfig;
use kernel_core::error::KernelError;

/// Manifest schema version understood by this build.
pub const PLUGIN_SCHEMA_VERSION: &str = "1";

/// File name expected inside each plugin directory.
pub const MANIFEST_FILE_NAME: &str = "kernel-plugin.toml";

/// Capability a plugin may request in its manifest.
///
/// The canonical identifier (used by [`fmt::Display`] and [`FromStr`]) is the
/// colon form such as `read:knowledge`. Serde uses the snake_case form
/// (`read_knowledge`) while deserialization accepts both spellings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Permission {
    ReadKnowledge,
    WriteKnowledge,
    ReadTasks,
    WriteTasks,
    ReadCoordination,
    WriteCoordination,
    ReadAudit,
    McpTools,
    HookEvents,
}

impl Permission {
    /// Every permission known to schema version 1.
    pub const ALL: [Permission; 9] = [
        Permission::ReadKnowledge,
        Permission::WriteKnowledge,
        Permission::ReadTasks,
        Permission::WriteTasks,
        Permission::ReadCoordination,
        Permission::WriteCoordination,
        Permission::ReadAudit,
        Permission::McpTools,
        Permission::HookEvents,
    ];

    /// Canonical identifier in `namespace:capability` form.
    pub fn as_str(self) -> &'static str {
        match self {
            Permission::ReadKnowledge => "read:knowledge",
            Permission::WriteKnowledge => "write:knowledge",
            Permission::ReadTasks => "read:tasks",
            Permission::WriteTasks => "write:tasks",
            Permission::ReadCoordination => "read:coordination",
            Permission::WriteCoordination => "write:coordination",
            Permission::ReadAudit => "read:audit",
            Permission::McpTools => "mcp:tools",
            Permission::HookEvents => "hook:events",
        }
    }

    /// Snake_case identifier used in serialized output.
    pub fn serde_name(self) -> &'static str {
        match self {
            Permission::ReadKnowledge => "read_knowledge",
            Permission::WriteKnowledge => "write_knowledge",
            Permission::ReadTasks => "read_tasks",
            Permission::WriteTasks => "write_tasks",
            Permission::ReadCoordination => "read_coordination",
            Permission::WriteCoordination => "write_coordination",
            Permission::ReadAudit => "read_audit",
            Permission::McpTools => "mcp_tools",
            Permission::HookEvents => "hook_events",
        }
    }
}

impl fmt::Display for Permission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Permission {
    type Err = KernelError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let normalized = value.trim().to_ascii_lowercase();
        match normalized.as_str() {
            "read:knowledge" | "read_knowledge" | "knowledge:read" => Ok(Permission::ReadKnowledge),
            "write:knowledge" | "write_knowledge" | "knowledge:write" => {
                Ok(Permission::WriteKnowledge)
            }
            "read:tasks" | "read_tasks" | "tasks:read" => Ok(Permission::ReadTasks),
            "write:tasks" | "write_tasks" | "tasks:write" => Ok(Permission::WriteTasks),
            "read:coordination" | "read_coordination" | "coordination:read" => {
                Ok(Permission::ReadCoordination)
            }
            "write:coordination" | "write_coordination" | "coordination:write" => {
                Ok(Permission::WriteCoordination)
            }
            "read:audit" | "read_audit" | "audit:read" => Ok(Permission::ReadAudit),
            "mcp:tools" | "mcp_tools" | "tools:mcp" => Ok(Permission::McpTools),
            "hook:events" | "hook_events" | "hooks:events" | "events:hook" => {
                Ok(Permission::HookEvents)
            }
            other => Err(KernelError::InvalidInput(format!(
                "unknown plugin permission `{other}`"
            ))),
        }
    }
}

impl Serialize for Permission {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.serde_name())
    }
}

impl<'de> Deserialize<'de> for Permission {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        raw.parse::<Permission>().map_err(D::Error::custom)
    }
}

/// Parsed `kernel-plugin.toml` manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginManifest {
    pub schema_version: String,
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    #[serde(default)]
    pub permissions: Vec<Permission>,
    #[serde(default)]
    pub hooks: Vec<String>,
    #[serde(default)]
    pub authors: Vec<String>,
}

/// Parse and validate a TOML manifest. Errors are human-readable and include
/// the location reported by the TOML parser where available.
pub fn parse_manifest(text: &str) -> Result<PluginManifest, String> {
    let manifest: PluginManifest =
        toml::from_str(text).map_err(|err| format!("invalid plugin manifest: {err}"))?;
    validate_manifest(&manifest)?;
    Ok(manifest)
}

/// Validate a manifest against schema version 1 rules.
pub fn validate_manifest(manifest: &PluginManifest) -> Result<(), String> {
    if manifest.schema_version.trim() != PLUGIN_SCHEMA_VERSION {
        return Err(format!(
            "unsupported plugin schema_version `{}` (expected `{PLUGIN_SCHEMA_VERSION}`)",
            manifest.schema_version
        ));
    }
    validate_plugin_id(&manifest.id)?;
    let id = manifest.id.as_str();
    if manifest.name.trim().is_empty() {
        return Err(format!("plugin `{id}`: name must not be empty"));
    }
    validate_version(&manifest.version).map_err(|message| format!("plugin `{id}`: {message}"))?;
    if manifest.description.trim().is_empty() {
        return Err(format!("plugin `{id}`: description must not be empty"));
    }
    if manifest.hooks.iter().any(|hook| hook.trim().is_empty()) {
        return Err(format!("plugin `{id}`: hooks must not contain empty names"));
    }
    Ok(())
}

fn validate_plugin_id(id: &str) -> Result<(), String> {
    let bytes = id.as_bytes();
    let valid_length = (2..=64).contains(&bytes.len());
    let valid_first = bytes
        .first()
        .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit());
    let valid_rest = bytes.iter().skip(1).all(|byte| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-' || *byte == b'_'
    });
    if valid_length && valid_first && valid_rest {
        Ok(())
    } else {
        Err(format!(
            "plugin id `{id}` is invalid: expected 2-64 characters of lowercase letters, digits, `-` or `_`, starting with a letter or digit"
        ))
    }
}

fn validate_version(version: &str) -> Result<(), String> {
    if version.is_empty() {
        return Err("version must not be empty".to_string());
    }
    if version.trim() != version {
        return Err(format!(
            "version `{version}` must not contain surrounding whitespace"
        ));
    }
    if !version
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '+' | '-'))
    {
        return Err(format!(
            "version `{version}` may only contain letters, digits, `.`, `+` and `-`"
        ));
    }
    Ok(())
}

/// Read, parse and validate a manifest file.
pub fn load_manifest(path: &Path) -> Result<PluginManifest, String> {
    let text = fs::read_to_string(path)
        .map_err(|err| format!("failed to read plugin manifest {}: {err}", path.display()))?;
    parse_manifest(&text).map_err(|err| format!("{}: {err}", path.display()))
}

/// Trust state of a discovered plugin.
///
/// Only [`PluginTrust::Loadable`] would permit loading in a future phase.
/// Phase 1 never loads plugin code, so even `Loadable` is informational.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginTrust {
    /// Plugins are enabled and this plugin's id is explicitly trusted.
    Loadable,
    /// Plugins are disabled globally.
    Disabled,
    /// Plugins are enabled but the plugin's id is not in the trusted list.
    Untrusted,
    /// The manifest itself is invalid.
    Invalid,
}

impl PluginTrust {
    pub fn as_str(self) -> &'static str {
        match self {
            PluginTrust::Loadable => "loadable",
            PluginTrust::Disabled => "disabled",
            PluginTrust::Untrusted => "untrusted",
            PluginTrust::Invalid => "invalid",
        }
    }
}

impl fmt::Display for PluginTrust {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Decide whether a manifest would be eligible for loading.
///
/// Precedence: an invalid manifest is always [`PluginTrust::Invalid`]; then
/// disabled plugins are [`PluginTrust::Disabled`]; then an id listed in
/// `config.trusted` is [`PluginTrust::Loadable`]; everything else is
/// [`PluginTrust::Untrusted`].
pub fn evaluate_trust(config: &PluginsConfig, manifest: &PluginManifest) -> PluginTrust {
    if validate_manifest(manifest).is_err() {
        return PluginTrust::Invalid;
    }
    if !config.enabled {
        return PluginTrust::Disabled;
    }
    if config
        .trusted
        .iter()
        .any(|trusted| trusted.trim() == manifest.id)
    {
        PluginTrust::Loadable
    } else {
        PluginTrust::Untrusted
    }
}

/// One immediate subdirectory of the plugins directory that was inspected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredPlugin {
    pub manifest_path: PathBuf,
    pub directory: PathBuf,
    pub id: Option<String>,
    pub manifest: Option<PluginManifest>,
    pub error: Option<String>,
}

/// Scan immediate subdirectories of `dir` for `kernel-plugin.toml`.
///
/// Each subdirectory yields exactly one entry: a parsed manifest on success or
/// an error description when the manifest is missing or invalid. Entries are
/// sorted by directory name for deterministic output. A missing or unreadable
/// `dir` yields an empty list.
pub fn discover_plugins(dir: &Path) -> Vec<DiscoveredPlugin> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut directories: Vec<(OsString, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            directories.push((entry.file_name(), path));
        }
    }
    directories.sort_by(|left, right| left.0.cmp(&right.0));

    directories
        .into_iter()
        .map(|(_, directory)| {
            let manifest_path = directory.join(MANIFEST_FILE_NAME);
            if !manifest_path.is_file() {
                let error = format!("missing {MANIFEST_FILE_NAME} in {}", directory.display());
                return DiscoveredPlugin {
                    manifest_path,
                    directory,
                    id: None,
                    manifest: None,
                    error: Some(error),
                };
            }
            match load_manifest(&manifest_path) {
                Ok(manifest) => DiscoveredPlugin {
                    manifest_path,
                    directory,
                    id: Some(manifest.id.clone()),
                    manifest: Some(manifest),
                    error: None,
                },
                Err(error) => DiscoveredPlugin {
                    manifest_path,
                    directory,
                    id: None,
                    manifest: None,
                    error: Some(error),
                },
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID_MANIFEST: &str = r#"
schema_version = "1"
id = "acme-lint"
name = "Acme Linter"
version = "1.2.3"
description = "Checks style conventions and reports findings."
permissions = ["read:knowledge", "write:tasks", "mcp:tools", "hook_events"]
hooks = ["post-index", "pre-export"]
authors = ["Acme"]
"#;

    fn valid_manifest() -> PluginManifest {
        parse_manifest(VALID_MANIFEST).unwrap()
    }

    fn manifest_with(prefix: &str) -> PluginManifest {
        let text = format!(
            r#"
schema_version = "1"
id = "{prefix}-plugin"
name = "Plugin {prefix}"
version = "1.0.0"
description = "Fixture plugin."
"#
        );
        parse_manifest(&text).unwrap()
    }

    #[test]
    fn parses_valid_manifest() {
        let manifest = valid_manifest();
        assert_eq!(manifest.schema_version, "1");
        assert_eq!(manifest.id, "acme-lint");
        assert_eq!(manifest.name, "Acme Linter");
        assert_eq!(manifest.version, "1.2.3");
        assert_eq!(
            manifest.description,
            "Checks style conventions and reports findings."
        );
        assert_eq!(
            manifest.permissions,
            vec![
                Permission::ReadKnowledge,
                Permission::WriteTasks,
                Permission::McpTools,
                Permission::HookEvents
            ]
        );
        assert_eq!(manifest.hooks, vec!["post-index", "pre-export"]);
        assert_eq!(manifest.authors, vec!["Acme"]);
    }

    #[test]
    fn optional_manifest_fields_default_to_empty() {
        let manifest = parse_manifest(
            r#"
schema_version = "1"
id = "minimal"
name = "Minimal"
version = "0.0.1"
description = "Bare minimum."
"#,
        )
        .unwrap();
        assert!(manifest.permissions.is_empty());
        assert!(manifest.hooks.is_empty());
        assert!(manifest.authors.is_empty());
    }

    #[test]
    fn manifest_round_trips_through_toml_and_json() {
        let manifest = valid_manifest();
        let toml_text = toml::to_string(&manifest).unwrap();
        assert_eq!(parse_manifest(&toml_text).unwrap(), manifest);
        let json = serde_json::to_string(&manifest).unwrap();
        assert!(json.contains("\"read_knowledge\""));
        assert!(json.contains("\"mcp_tools\""));
        let parsed: PluginManifest = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, manifest);
    }

    #[test]
    fn permissions_accept_alternative_spellings() {
        for permission in Permission::ALL {
            assert_eq!(
                permission.as_str().parse::<Permission>().unwrap(),
                permission
            );
            assert_eq!(
                permission.serde_name().parse::<Permission>().unwrap(),
                permission
            );
            assert_eq!(
                permission
                    .as_str()
                    .to_ascii_uppercase()
                    .parse::<Permission>()
                    .unwrap(),
                permission
            );
            let json = serde_json::to_string(&permission).unwrap();
            assert_eq!(json, format!("\"{}\"", permission.serde_name()));
            let from_json: Permission = serde_json::from_str(&json).unwrap();
            assert_eq!(from_json, permission);
            let from_colon: Permission =
                serde_json::from_str(&format!("\"{}\"", permission.as_str())).unwrap();
            assert_eq!(from_colon, permission);
            assert_eq!(permission.to_string(), permission.as_str());
        }
        assert_eq!(Permission::ALL.len(), 9);
        let unique: std::collections::BTreeSet<&str> =
            Permission::ALL.iter().map(|p| p.as_str()).collect();
        assert_eq!(unique.len(), Permission::ALL.len());
        assert!("read:secrets".parse::<Permission>().is_err());
        assert!("".parse::<Permission>().is_err());
    }

    #[test]
    fn unknown_permission_is_rejected_at_parse_time() {
        let text = VALID_MANIFEST.replace("mcp:tools", "root:everything");
        let err = parse_manifest(&text).unwrap_err();
        assert!(err.contains("unknown plugin permission"), "{err}");
    }

    #[test]
    fn missing_required_fields_are_rejected() {
        let err = parse_manifest("id = \"no-schema\"\n").unwrap_err();
        assert!(err.contains("invalid plugin manifest"), "{err}");
    }

    #[test]
    fn invalid_schema_version_is_rejected() {
        let mut manifest = valid_manifest();
        manifest.schema_version = "2".into();
        let err = validate_manifest(&manifest).unwrap_err();
        assert!(err.contains("unsupported plugin schema_version"), "{err}");

        let text = VALID_MANIFEST.replace("schema_version = \"1\"", "schema_version = \"1.0\"");
        assert!(parse_manifest(&text).is_err());
    }

    #[test]
    fn plugin_id_rules_are_enforced() {
        let valid = ["ab", "a1", "0a", "acme-lint", "acme_lint", "a-b_c-9"];
        for id in valid {
            let mut manifest = valid_manifest();
            manifest.id = id.into();
            assert!(
                validate_manifest(&manifest).is_ok(),
                "expected valid id {id}"
            );
        }
        let longest = format!("a{}", "b".repeat(63));
        assert_eq!(longest.len(), 64);

        let invalid = [
            String::new(),
            "a".to_string(),
            "A".to_string(),
            "Acme".to_string(),
            "-acme".to_string(),
            "_acme".to_string(),
            "acme lint".to_string(),
            "acme.lint".to_string(),
            "acme/lint".to_string(),
            "acme@lint".to_string(),
            "äcme".to_string(),
            format!("a{}", "b".repeat(64)),
        ];
        for id in invalid {
            let mut manifest = valid_manifest();
            manifest.id = id.clone();
            assert!(
                validate_manifest(&manifest).is_err(),
                "expected invalid id `{id}`"
            );
        }
        let mut manifest = valid_manifest();
        manifest.id = longest;
        assert!(validate_manifest(&manifest).is_ok());
    }

    #[test]
    fn version_rules_are_enforced() {
        for version in ["1.0.0", "0.1.0-alpha.1", "1.2.3+build.5", "v1", "2026"] {
            let mut manifest = valid_manifest();
            manifest.version = version.into();
            assert!(
                validate_manifest(&manifest).is_ok(),
                "expected valid version {version}"
            );
        }
        for version in ["", " 1.0.0", "1.0.0 ", "1.0 0", "1.0.0!", "1/2", "1.0.0\n"] {
            let mut manifest = valid_manifest();
            manifest.version = version.into();
            assert!(
                validate_manifest(&manifest).is_err(),
                "expected invalid version `{version:?}`"
            );
        }
    }

    #[test]
    fn name_description_and_hooks_must_not_be_empty() {
        let mut manifest = valid_manifest();
        manifest.name = "   ".into();
        assert!(validate_manifest(&manifest).is_err());

        let mut manifest = valid_manifest();
        manifest.description = String::new();
        assert!(validate_manifest(&manifest).is_err());

        let mut manifest = valid_manifest();
        manifest.hooks.push("  ".into());
        let err = validate_manifest(&manifest).unwrap_err();
        assert!(err.contains("hooks"), "{err}");
    }

    #[test]
    fn trust_matrix_is_enforced() {
        let manifest = valid_manifest();
        let id = manifest.id.clone();

        let disabled = PluginsConfig {
            enabled: false,
            trusted: vec![id.clone()],
        };
        assert_eq!(evaluate_trust(&disabled, &manifest), PluginTrust::Disabled);

        let default_config = PluginsConfig::default();
        assert_eq!(
            evaluate_trust(&default_config, &manifest),
            PluginTrust::Disabled
        );

        let enabled_untrusted = PluginsConfig {
            enabled: true,
            trusted: vec![],
        };
        assert_eq!(
            evaluate_trust(&enabled_untrusted, &manifest),
            PluginTrust::Untrusted
        );

        let other_trusted = PluginsConfig {
            enabled: true,
            trusted: vec!["someone-else".into()],
        };
        assert_eq!(
            evaluate_trust(&other_trusted, &manifest),
            PluginTrust::Untrusted
        );

        let trusted = PluginsConfig {
            enabled: true,
            trusted: vec!["someone-else".into(), id],
        };
        assert_eq!(evaluate_trust(&trusted, &manifest), PluginTrust::Loadable);

        let mut broken = manifest.clone();
        broken.schema_version = "999".into();
        assert_eq!(evaluate_trust(&trusted, &broken), PluginTrust::Invalid);
        assert_eq!(evaluate_trust(&disabled, &broken), PluginTrust::Invalid);
        assert_eq!(
            evaluate_trust(&enabled_untrusted, &broken),
            PluginTrust::Invalid
        );
    }

    #[test]
    fn trust_states_render_and_serialize() {
        let cases = [
            (PluginTrust::Loadable, "loadable"),
            (PluginTrust::Disabled, "disabled"),
            (PluginTrust::Untrusted, "untrusted"),
            (PluginTrust::Invalid, "invalid"),
        ];
        for (trust, expected) in cases {
            assert_eq!(trust.as_str(), expected);
            assert_eq!(trust.to_string(), expected);
            assert_eq!(
                serde_json::to_string(&trust).unwrap(),
                format!("\"{expected}\"")
            );
        }
    }

    #[test]
    fn load_manifest_reads_files_and_reports_errors() {
        let dir = tempfile::tempdir().unwrap();
        let good_path = dir.path().join("good.toml");
        fs::write(&good_path, VALID_MANIFEST).unwrap();
        assert_eq!(load_manifest(&good_path).unwrap(), valid_manifest());

        let bad_path = dir.path().join("bad.toml");
        fs::write(&bad_path, "not = [valid").unwrap();
        let err = load_manifest(&bad_path).unwrap_err();
        assert!(err.contains("bad.toml"), "{err}");
        assert!(err.contains("invalid plugin manifest"), "{err}");

        let missing = dir.path().join("missing.toml");
        let err = load_manifest(&missing).unwrap_err();
        assert!(err.contains("failed to read plugin manifest"), "{err}");
    }

    #[test]
    fn discovers_valid_invalid_and_missing_manifests_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        // A stray file is ignored.
        fs::write(root.join("notes.txt"), "ignore me").unwrap();

        let good_dir = root.join("zz-good");
        fs::create_dir_all(&good_dir).unwrap();
        fs::write(good_dir.join(MANIFEST_FILE_NAME), VALID_MANIFEST).unwrap();

        let invalid_dir = root.join("aa-invalid");
        fs::create_dir_all(&invalid_dir).unwrap();
        fs::write(
            invalid_dir.join(MANIFEST_FILE_NAME),
            VALID_MANIFEST.replace("id = \"acme-lint\"", "id = \"Bad Id\""),
        )
        .unwrap();

        let missing_dir = root.join("mm-missing");
        fs::create_dir_all(&missing_dir).unwrap();

        let discovered = discover_plugins(root);
        assert_eq!(discovered.len(), 3);

        let names: Vec<String> = discovered
            .iter()
            .map(|entry| {
                entry
                    .directory
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(names, vec!["aa-invalid", "mm-missing", "zz-good"]);

        let invalid = &discovered[0];
        assert_eq!(invalid.manifest_path, invalid_dir.join(MANIFEST_FILE_NAME));
        assert!(invalid.id.is_none());
        assert!(invalid.manifest.is_none());
        let err = invalid.error.as_deref().unwrap();
        assert!(err.contains("plugin id `Bad Id` is invalid"), "{err}");

        let missing = &discovered[1];
        assert_eq!(missing.manifest_path, missing_dir.join(MANIFEST_FILE_NAME));
        assert!(missing.id.is_none());
        assert!(missing.manifest.is_none());
        assert!(missing.error.as_deref().unwrap().contains("missing"));

        let good = &discovered[2];
        assert_eq!(good.manifest_path, good_dir.join(MANIFEST_FILE_NAME));
        assert_eq!(good.id.as_deref(), Some("acme-lint"));
        assert_eq!(good.manifest.as_ref(), Some(&valid_manifest()));
        assert!(good.error.is_none());
    }

    #[test]
    fn discovery_of_missing_or_empty_directory_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert!(discover_plugins(&dir.path().join("does-not-exist")).is_empty());
        assert!(discover_plugins(dir.path()).is_empty());
    }

    #[test]
    fn discovered_plugins_serialize_for_cli_output() {
        let entries = vec![
            DiscoveredPlugin {
                manifest_path: PathBuf::from("plugins/a/kernel-plugin.toml"),
                directory: PathBuf::from("plugins/a"),
                id: Some("a-plugin".into()),
                manifest: Some(manifest_with("a")),
                error: None,
            },
            DiscoveredPlugin {
                manifest_path: PathBuf::from("plugins/b/kernel-plugin.toml"),
                directory: PathBuf::from("plugins/b"),
                id: None,
                manifest: None,
                error: Some("missing manifest".into()),
            },
        ];
        let json = serde_json::to_string(&entries).unwrap();
        let parsed: Vec<DiscoveredPlugin> = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, entries);
    }
}
