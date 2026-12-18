//! Action kinds understood by the deterministic policy engine.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::Path;
use std::str::FromStr;

use crate::error::{KernelError, Result};

/// Category of an operation an agent is about to perform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    FileWrite,
    FileDelete,
    Command,
    DependencyAdd,
    Deploy,
    Network,
}

impl ActionKind {
    pub const ALL: [ActionKind; 6] = [
        ActionKind::FileWrite,
        ActionKind::FileDelete,
        ActionKind::Command,
        ActionKind::DependencyAdd,
        ActionKind::Deploy,
        ActionKind::Network,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ActionKind::FileWrite => "file_write",
            ActionKind::FileDelete => "file_delete",
            ActionKind::Command => "command",
            ActionKind::DependencyAdd => "dependency_add",
            ActionKind::Deploy => "deploy",
            ActionKind::Network => "network",
        }
    }
}

impl fmt::Display for ActionKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ActionKind {
    type Err = KernelError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "file_write" | "write" | "file_edit" | "edit" => Ok(ActionKind::FileWrite),
            "file_delete" | "delete" | "remove" => Ok(ActionKind::FileDelete),
            "command" | "exec" | "shell" => Ok(ActionKind::Command),
            "dependency_add" | "dependency" | "install" => Ok(ActionKind::DependencyAdd),
            "deploy" => Ok(ActionKind::Deploy),
            "network" | "fetch" => Ok(ActionKind::Network),
            other => Err(KernelError::InvalidInput(format!(
                "unknown action kind `{other}`"
            ))),
        }
    }
}

/// Parse an action kind or wildcard (`*` / `any`).
pub fn parse_action_kind(value: &str) -> Result<Option<ActionKind>> {
    let trimmed = value.trim().to_ascii_lowercase();
    if trimmed == "*" || trimmed == "any" {
        return Ok(None);
    }
    Ok(Some(trimmed.parse::<ActionKind>()?))
}

/// Normalize a project-relative path to forward slashes without a leading
/// `./` so glob matching is identical on Windows, macOS and Linux.
pub fn normalize_rel_path(path: &str) -> String {
    let replaced = path.replace('\\', "/");
    let mut trimmed = replaced.as_str();
    while let Some(rest) = trimmed.strip_prefix("./") {
        trimmed = rest;
    }
    trimmed.trim_start_matches('/').to_string()
}

/// Lexically collapse `.` and `..` components in a forward-slash path without
/// touching the filesystem.
fn lexical_clean(path: &str) -> String {
    let absolute = path.starts_with('/');
    let mut stack: Vec<&str> = Vec::new();
    for component in path.split('/') {
        match component {
            "" | "." => {}
            ".." => match stack.last() {
                Some(last) if *last != ".." => {
                    stack.pop();
                }
                _ => {
                    if !absolute {
                        stack.push("..");
                    }
                }
            },
            other => stack.push(other),
        }
    }
    if absolute {
        format!("/{}", stack.join("/"))
    } else {
        stack.join("/")
    }
}

fn strip_root_prefix(cleaned: &str, root: &str) -> Option<String> {
    if cleaned == root {
        return Some(String::new());
    }
    let prefix = format!("{root}/");
    let matches = if cfg!(windows) {
        cleaned.len() >= prefix.len() && cleaned[..prefix.len()].eq_ignore_ascii_case(&prefix)
    } else {
        cleaned.starts_with(&prefix)
    };
    if matches {
        Some(cleaned[prefix.len()..].trim_start_matches('/').to_string())
    } else {
        None
    }
}

/// Normalize an action target path relative to a project root when possible.
///
/// Agents frequently pass absolute paths (for example
/// `C:\repo\.git\config` or `/repo/.env`). Matching those against
/// project-relative protected-path globs would silently bypass protection, so
/// file actions are lexically cleaned and stripped of the project-root prefix
/// before policy evaluation. Symlinks are not resolved here; lexical cleaning
/// plus root-relative patterns (including `**/` fallbacks) keeps matching
/// deterministic and platform-independent.
pub fn relativize_to_root(root: &Path, target: &str) -> String {
    let replaced = target.replace('\\', "/");
    let stripped = replaced.strip_prefix("//?/").unwrap_or(&replaced);
    let cleaned = lexical_clean(stripped);
    let root_norm = root.to_string_lossy().replace('\\', "/");
    let root_clean = root_norm.trim_end_matches('/');
    if let Some(rel) = strip_root_prefix(&cleaned, root_clean) {
        return rel;
    }
    // On Windows an absolute target may use a different drive-letter case or
    // separators; try canonicalized roots when lexical stripping failed.
    if let Ok(canonical) = std::fs::canonicalize(root) {
        let canonical_str = canonical.to_string_lossy().replace('\\', "/");
        let canonical_stripped = canonical_str
            .strip_prefix("//?/")
            .unwrap_or(&canonical_str)
            .trim_end_matches('/');
        if let Some(rel) = strip_root_prefix(&cleaned, canonical_stripped) {
            return rel;
        }
    }
    normalize_rel_path(&cleaned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relativize_to_root_strips_project_prefix() {
        let root = if cfg!(windows) {
            Path::new("C:/work/shop")
        } else {
            Path::new("/work/shop")
        };
        assert_eq!(relativize_to_root(root, ".git/config"), ".git/config");
        assert_eq!(
            relativize_to_root(root, "./src/../.git/config"),
            ".git/config"
        );
        let abs = if cfg!(windows) {
            "C:\\work\\shop\\.git\\config"
        } else {
            "/work/shop/.git/config"
        };
        assert_eq!(relativize_to_root(root, abs), ".git/config");
        let env_abs = if cfg!(windows) {
            "c:/WORK/shop/sub/../.env"
        } else {
            "/work/shop/.env"
        };
        assert_eq!(relativize_to_root(root, env_abs), ".env");
        // Lexical escape attempts collapse before matching.
        assert_eq!(
            relativize_to_root(root, "src/../../outside.txt"),
            "../outside.txt"
        );
    }

    #[test]
    fn action_kind_round_trips() {
        for action in ActionKind::ALL {
            assert_eq!(action.as_str().parse::<ActionKind>().unwrap(), action);
        }
        assert_eq!(parse_action_kind("*").unwrap(), None);
        assert!(parse_action_kind("bogus").is_err());
    }

    #[test]
    fn paths_normalize_across_platforms() {
        assert_eq!(normalize_rel_path(".\\src\\main.rs"), "src/main.rs");
        assert_eq!(normalize_rel_path("./src/main.rs"), "src/main.rs");
        assert_eq!(normalize_rel_path("/src//main.rs"), "src//main.rs");
    }
}
