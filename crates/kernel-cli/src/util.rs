//! Shared CLI helpers: project discovery, output formatting and auditing.

use std::path::{Path, PathBuf};

use serde::Serialize;

use kernel_core::config::GlobalConfig;
use kernel_core::ids::now_rfc3339;
use kernel_core::models::{AuditOutcome, NewAudit};
use kernel_core::paths::{KernelPaths, ProjectPaths};
use kernel_core::{KernelError, Result};
use kernel_security::Redactor;
use kernel_storage::Store;

/// Resolve the directory discovery/init starts from.
pub fn start_dir(dir: Option<&Path>) -> Result<PathBuf> {
    match dir {
        Some(path) => {
            let absolute = if path.is_absolute() {
                path.to_path_buf()
            } else {
                std::env::current_dir()?.join(path)
            };
            Ok(absolute)
        }
        None => Ok(std::env::current_dir()?),
    }
}

/// Discover the initialized project starting from `--dir` or the current dir.
pub fn discover_project(dir: Option<&Path>) -> Result<ProjectPaths> {
    let start = start_dir(dir)?;
    ProjectPaths::discover_or_err(&start)
}

pub fn kernels() -> Result<KernelPaths> {
    KernelPaths::resolve()
}

/// Load machine config without creating it. Missing file means defaults.
pub fn load_global(kernels: &KernelPaths) -> Result<GlobalConfig> {
    let path = kernels.global_config();
    if path.exists() {
        GlobalConfig::load(&path)
    } else {
        Ok(GlobalConfig::default())
    }
}

/// Load machine config, falling back to defaults on any error (hook safety).
pub fn load_global_lenient(kernels: &KernelPaths) -> GlobalConfig {
    load_global(kernels).unwrap_or_default()
}

/// Open the authoritative project store, requiring the database to exist.
pub fn open_store(project: &ProjectPaths) -> Result<Store> {
    if !project.db.is_file() {
        return Err(KernelError::Storage(format!(
            "project database is missing at {}; re-initialize a fresh .kernel directory",
            project.db.display()
        )));
    }
    Store::open(&project.db)
}

/// Build a redactor honouring machine configuration.
pub fn make_redactor(global: &GlobalConfig) -> Result<Redactor> {
    Redactor::from_settings(global.redaction.enabled, &global.redaction.extra_patterns)
}

/// Load machine configuration and build its redactor, propagating config errors.
pub fn cli_redactor() -> Result<Redactor> {
    let kernels = kernels()?;
    let global = load_global(&kernels)?;
    make_redactor(&global)
}

/// Print pretty JSON to stdout.
pub fn print_json<T: Serialize + ?Sized>(value: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

/// Print a simple aligned text table.
pub fn print_table(headers: &[&str], rows: &[Vec<String>]) {
    let columns = headers.len();
    let mut widths: Vec<usize> = headers.iter().map(|h| h.chars().count()).collect();
    for row in rows {
        for (index, cell) in row.iter().enumerate().take(columns) {
            widths[index] = widths[index].max(cell.chars().count());
        }
    }
    let header_line = headers
        .iter()
        .enumerate()
        .map(|(i, h)| pad(h, widths[i]))
        .collect::<Vec<_>>()
        .join("  ");
    println!("{}", header_line.trim_end());
    let sep: Vec<String> = widths.iter().map(|w| "-".repeat(*w)).collect();
    println!("{}", sep.join("  "));
    for row in rows {
        let line = (0..columns)
            .map(|i| pad(row.get(i).map(String::as_str).unwrap_or(""), widths[i]))
            .collect::<Vec<_>>()
            .join("  ");
        println!("{}", line.trim_end());
    }
}

fn pad(value: &str, width: usize) -> String {
    let len = value.chars().count();
    if len >= width {
        value.to_string()
    } else {
        format!("{value}{}", " ".repeat(width - len))
    }
}

/// Collapse whitespace and truncate for display.
pub fn truncate(value: &str, max_chars: usize) -> String {
    let collapsed = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max_chars {
        collapsed
    } else {
        let mut out: String = collapsed
            .chars()
            .take(max_chars.saturating_sub(1))
            .collect();
        out.push('…');
        out
    }
}

/// Append an audit record with a consistent shape.
pub fn audit(
    store: &Store,
    actor: Option<&str>,
    action: &str,
    subject: Option<&str>,
    outcome: AuditOutcome,
    details: serde_json::Value,
    policy_rule: Option<&str>,
) -> Result<()> {
    store.append_audit(&NewAudit {
        actor: actor.map(str::to_string),
        action: action.to_string(),
        subject: subject.map(str::to_string),
        outcome,
        details,
        policy_rule: policy_rule.map(str::to_string),
    })?;
    Ok(())
}

/// Process-unique suffix for temporary files and backup directories.
pub fn unique_suffix() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("{}-{nanos}", std::process::id())
}

/// Compact timestamp for backup directory names.
pub fn backup_stamp() -> String {
    now_rfc3339()
        .replace([':', '-'], "")
        .replace('T', "-")
        .replace('Z', "")
}
