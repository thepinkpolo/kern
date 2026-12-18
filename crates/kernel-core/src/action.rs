//! Action kinds understood by the deterministic policy engine.

use serde::{Deserialize, Serialize};
use std::fmt;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_kind_round_trips() {
        for action in ActionKind::ALL {
            assert_eq!(
                action.as_str().parse::<ActionKind>().unwrap(),
                action
            );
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
