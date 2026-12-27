//! Harness integration: merging and removing Claude Code hook and MCP config.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use kern_core::models::AuditOutcome;
use kern_core::paths::ProjectPaths;
use kern_core::{KernError, Result};

use crate::args::IntegrateArgs;
use crate::util;

const HOOKS_REL: &str = ".claude/settings.json";
const MCP_REL: &str = ".mcp.json";

/// Summary of a previewed integration removal.
#[derive(Debug, Clone)]
pub struct RemovalPreview {
    pub changed: bool,
    pub actions: Vec<String>,
    pub deleted_files: Vec<String>,
}

/// Result of applying an integration removal.
#[derive(Debug, Clone)]
pub struct RemovalReport {
    pub changed: bool,
    pub actions: Vec<String>,
    pub backups: Vec<String>,
    pub backup_dir: Option<PathBuf>,
    pub deleted_files: Vec<String>,
}

struct FilePlan {
    path: PathBuf,
    original: Option<Vec<u8>>,
    json: Value,
    changed: bool,
    delete: bool,
}

struct RemovalPlan {
    hooks: FilePlan,
    mcp: FilePlan,
    actions: Vec<String>,
    deleted_files: Vec<String>,
}

impl RemovalPlan {
    fn changed(&self) -> bool {
        self.hooks.changed || self.mcp.changed
    }
}

/// Preview what removing Kern integration would change without touching disk.
pub fn preview_integration_removal(project: &ProjectPaths) -> Result<RemovalPreview> {
    let plan = plan_removal(project)?;
    Ok(RemovalPreview {
        changed: plan.changed(),
        actions: plan.actions.clone(),
        deleted_files: plan.deleted_files.clone(),
    })
}

/// Remove Kern-managed hooks and the Kern MCP entry, backing up changed files
/// under `.kern/backups/<prefix>-<stamp>-<suffix>/`.
pub fn remove_integration(project: &ProjectPaths, backup_prefix: &str) -> Result<RemovalReport> {
    let plan = plan_removal(project)?;
    apply_plan(project, plan, backup_prefix)
}

pub fn cmd_integrate(json: bool, dir: Option<&Path>, args: IntegrateArgs) -> Result<i32> {
    if args.adapter != "claude-code" {
        return Err(KernError::Unsupported(format!(
            "integration for `{}` is not implemented; available integrations: claude-code",
            args.adapter
        )));
    }
    let project = util::discover_project(dir)?;
    if args.remove {
        return cmd_remove_integration(json, &project, args.yes);
    }
    let kern_command = "kern";
    let hooks_fragment = kern_adapter_claude_code::hook_settings_snippet(kern_command);
    let mcp_fragment = kern_adapter_claude_code::mcp_config_snippet(kern_command);

    if args.print || !args.yes {
        if json {
            util::print_json(&json!({
                "adapter": "claude-code",
                "mode": "print",
                "files": {
                    ".claude/settings.json": hooks_fragment,
                    ".mcp.json": mcp_fragment
                },
                "note": "Merge these fragments manually, or re-run with --yes to merge them (existing files are backed up under .kern/backups/)."
            }))?;
        } else {
            println!("# Add to .claude/settings.json (merge into existing \"hooks\"):");
            println!("{}", serde_json::to_string_pretty(&hooks_fragment)?);
            println!();
            println!("# Add to .mcp.json (merge into existing \"mcpServers\"):");
            println!("{}", serde_json::to_string_pretty(&mcp_fragment)?);
            println!();
            println!("Re-run with --yes to write these files (existing files are backed up under .kern/backups/).");
        }
        return Ok(0);
    }

    let backup_dir = project.kern_dir.join("backups").join(format!(
        "integrate-{}-{}",
        util::backup_stamp(),
        util::unique_suffix()
    ));
    let mut actions: Vec<String> = Vec::new();
    let mut conflicts: Vec<String> = Vec::new();
    let mut backups: Vec<String> = Vec::new();

    // Validate both existing files before writing anything so a malformed
    // or wrong-shaped second file cannot leave a partially merged config.
    let mcp_path = project.root.join(MCP_REL);
    let hooks_path = project.root.join(HOOKS_REL);
    let (mut mcp_json, mcp_original) = read_json_object_with_original(&mcp_path)?;
    let (mut hooks_json, _hooks_original) = read_json_object_with_original(&hooks_path)?;
    if mcp_json
        .get("mcpServers")
        .is_some_and(|value| !value.is_object())
    {
        return Err(KernError::Config(
            "refusing to modify .mcp.json: `mcpServers` exists but is not a JSON object".into(),
        ));
    }
    if let Some(existing_hooks) = hooks_json.get("hooks") {
        let Some(hooks_map) = existing_hooks.as_object() else {
            return Err(KernError::Config(
                "refusing to modify .claude/settings.json: `hooks` exists but is not a JSON object"
                    .into(),
            ));
        };
        if let Some(fragment_hooks) = hooks_fragment.get("hooks").and_then(Value::as_object) {
            for event in fragment_hooks.keys() {
                if let Some(existing_event) = hooks_map.get(event) {
                    if !existing_event.is_array() {
                        return Err(KernError::Config(format!(
                            "refusing to modify .claude/settings.json: `hooks.{event}` exists but is not a JSON array"
                        )));
                    }
                }
            }
        }
    }

    // Prepare both merged documents in memory before touching disk.
    let mcp_servers = ensure_object(&mut mcp_json, "mcpServers", ".mcp.json")?;
    let desired_mcp = &mcp_fragment["mcpServers"]["kern"];
    let mut mcp_changed = false;
    if let Some(existing) = mcp_servers.get("kern") {
        if existing == desired_mcp {
            actions.push(".mcp.json: kept existing mcpServers.kern entry".into());
        } else if json_mcp_entry_invokes_kern(existing) {
            actions.push(
                ".mcp.json: kept existing mcpServers.kern entry (already invokes kern mcp)".into(),
            );
        } else {
            conflicts.push(
                ".mcp.json: existing mcpServers.kern does not invoke `kern mcp` and was left unchanged"
                    .into(),
            );
        }
    } else {
        mcp_servers.insert("kern".into(), desired_mcp.clone());
        mcp_changed = true;
        actions.push(".mcp.json: added mcpServers.kern".into());
    }

    let hooks_obj = ensure_object(&mut hooks_json, "hooks", ".claude/settings.json")?;
    let mut hooks_changed = false;
    if let Some(fragment_hooks) = hooks_fragment.get("hooks").and_then(Value::as_object) {
        for (event, groups) in fragment_hooks {
            let target = ensure_array(hooks_obj, event, ".claude/settings.json")?;
            let desired_group = groups
                .as_array()
                .and_then(|groups| groups.first())
                .and_then(Value::as_object);
            let desired_hook = desired_group
                .and_then(|group| group.get("hooks"))
                .and_then(Value::as_array)
                .and_then(|handlers| handlers.first())
                .and_then(Value::as_object);
            let mut found_kern = false;
            let mut updated_event = false;
            for group in target.iter_mut() {
                let Some(group_obj) = group.as_object_mut() else {
                    continue;
                };
                let Some(handlers) = group_obj.get_mut("hooks").and_then(Value::as_array_mut)
                else {
                    continue;
                };
                let handler_count = handlers.len();
                let mut kern_handlers = 0usize;
                for handler in handlers.iter_mut() {
                    let invokes_kern = handler
                        .get("command")
                        .and_then(Value::as_str)
                        .is_some_and(kern_adapter_claude_code::command_invokes_kern_hook);
                    if !invokes_kern {
                        continue;
                    }
                    kern_handlers += 1;
                    found_kern = true;
                    if let (Some(handler_obj), Some(desired_obj)) =
                        (handler.as_object_mut(), desired_hook)
                    {
                        for (key, value) in desired_obj {
                            if key == "command" {
                                continue;
                            }
                            if handler_obj.get(key) != Some(value) {
                                handler_obj.insert(key.clone(), value.clone());
                                updated_event = true;
                            }
                        }
                    }
                }
                if kern_handlers == 0 {
                    continue;
                }
                let all_kern = kern_handlers == handler_count;
                if let Some(desired_group) = desired_group {
                    if let Some(matcher) = desired_group.get("matcher") {
                        if all_kern && group_obj.get("matcher") != Some(matcher) {
                            group_obj.insert("matcher".into(), matcher.clone());
                            updated_event = true;
                        }
                    } else if all_kern && group_obj.contains_key("matcher") {
                        remove_key_preserving_order(group_obj, "matcher");
                        updated_event = true;
                    }
                }
            }
            if found_kern {
                if updated_event {
                    hooks_changed = true;
                    actions.push(format!(".claude/settings.json: updated {event} Kern hook"));
                } else {
                    actions.push(format!(
                        ".claude/settings.json: kept existing {event} Kern hook"
                    ));
                }
            } else if let Some(groups) = groups.as_array() {
                for group in groups {
                    target.push(group.clone());
                    hooks_changed = true;
                    actions.push(format!(".claude/settings.json: added {event} hook"));
                }
            }
        }
    }

    // Back up every file that will change, then write with cross-file rollback.
    if mcp_changed {
        backup_file(&mcp_path, &project.root, &backup_dir, &mut backups)?;
    }
    if hooks_changed {
        backup_file(&hooks_path, &project.root, &backup_dir, &mut backups)?;
    }
    let mut wrote_mcp = false;
    if mcp_changed {
        write_json_pretty(&mcp_path, &mcp_json)?;
        wrote_mcp = true;
    }
    if hooks_changed {
        if let Err(err) = write_json_pretty(&hooks_path, &hooks_json) {
            if wrote_mcp {
                let _ = restore_file_bytes(&mcp_path, mcp_original.as_deref());
            }
            return Err(err);
        }
    }
    let store = util::open_store(&project)?;
    util::audit(
        &store,
        Some("user"),
        "integrate.apply",
        Some("claude-code"),
        AuditOutcome::Info,
        json!({
            "actions": actions,
            "backups": backups,
            "conflicts": conflicts,
            "complete": conflicts.is_empty()
        }),
        None,
    )?;

    if json {
        util::print_json(&json!({
            "adapter": "claude-code",
            "mode": "apply",
            "complete": conflicts.is_empty(),
            "actions": actions,
            "conflicts": conflicts,
            "backups": backups,
            "files": {
                ".claude/settings.json": hooks_path.to_string_lossy(),
                ".mcp.json": mcp_path.to_string_lossy()
            }
        }))?;
    } else {
        for action in &actions {
            println!("{action}");
        }
        for conflict in &conflicts {
            println!("Warning: {conflict}");
        }
        if !backups.is_empty() {
            println!("Backups written under {}", backup_dir.display());
        }
        if conflicts.is_empty() {
            println!("Review the files and restart your harness; run `kern doctor` afterwards.");
        } else {
            println!("Resolve the conflict(s) above, then run `kern doctor` and re-run integration if needed.");
        }
    }
    Ok(0)
}

fn cmd_remove_integration(json: bool, project: &ProjectPaths, apply: bool) -> Result<i32> {
    let hooks_path = project.root.join(HOOKS_REL);
    let mcp_path = project.root.join(MCP_REL);
    if !apply {
        let preview = preview_integration_removal(project)?;
        if json {
            util::print_json(&json!({
                "adapter": "claude-code",
                "mode": "remove",
                "applied": false,
                "changed": preview.changed,
                "actions": preview.actions,
                "deleted_files": preview.deleted_files,
                "files": {
                    ".claude/settings.json": hooks_path.to_string_lossy(),
                    ".mcp.json": mcp_path.to_string_lossy()
                },
                "note": "Nothing was removed. Re-run with --yes to apply."
            }))?;
        } else {
            println!("Kern integration removal preview (nothing has been removed):");
            if preview.actions.is_empty() {
                println!("  No Kern-managed hooks or MCP entry found.");
            } else {
                for action in &preview.actions {
                    println!("  {action}");
                }
            }
            println!("Re-run with --yes to remove these Kern integration entries.");
        }
        return Ok(0);
    }

    let report = remove_integration(project, "remove")?;
    audit_removal(project, &report);
    if json {
        util::print_json(&json!({
            "adapter": "claude-code",
            "mode": "remove",
            "applied": true,
            "changed": report.changed,
            "actions": report.actions,
            "deleted_files": report.deleted_files,
            "backups": report.backups,
            "backup_dir": report.backup_dir.as_ref().map(|path| path.to_string_lossy().to_string()),
            "files": {
                ".claude/settings.json": hooks_path.to_string_lossy(),
                ".mcp.json": mcp_path.to_string_lossy()
            }
        }))?;
    } else {
        if report.actions.is_empty() {
            println!("No Kern-managed hooks or MCP entry found.");
        } else {
            for action in &report.actions {
                println!("{action}");
            }
        }
        if let Some(backup_dir) = &report.backup_dir {
            if !report.backups.is_empty() {
                println!("Backups written under {}", backup_dir.display());
            }
        }
        println!("Review the files and restart your harness; run `kern doctor` afterwards.");
    }
    Ok(0)
}

fn audit_removal(project: &ProjectPaths, report: &RemovalReport) {
    if let Ok(store) = util::open_store(project) {
        let _ = util::audit(
            &store,
            Some("user"),
            "integrate.remove",
            Some("claude-code"),
            AuditOutcome::Info,
            json!({
                "actions": report.actions,
                "backups": report.backups,
                "deleted_files": report.deleted_files,
            }),
            None,
        );
    }
}

fn plan_removal(project: &ProjectPaths) -> Result<RemovalPlan> {
    let hooks_path = project.root.join(HOOKS_REL);
    let mcp_path = project.root.join(MCP_REL);
    let (mut hooks_json, hooks_original) = read_json_object_with_original(&hooks_path)?;
    let (mut mcp_json, mcp_original) = read_json_object_with_original(&mcp_path)?;
    if hooks_json
        .get("hooks")
        .is_some_and(|value| !value.is_object())
    {
        return Err(KernError::Config(
            "refusing to modify .claude/settings.json: `hooks` exists but is not a JSON object"
                .into(),
        ));
    }
    if mcp_json
        .get("mcpServers")
        .is_some_and(|value| !value.is_object())
    {
        return Err(KernError::Config(
            "refusing to modify .mcp.json: `mcpServers` exists but is not a JSON object".into(),
        ));
    }

    let mut actions = Vec::new();
    let mut deleted_files = Vec::new();
    let hooks_changed =
        hooks_original.is_some() && remove_kern_hooks(&mut hooks_json, &mut actions)?;
    let hooks_delete = hooks_changed && is_empty_object(&hooks_json);
    if hooks_delete {
        actions.push(".claude/settings.json: delete empty file".into());
        deleted_files.push(HOOKS_REL.to_string());
    }
    let mcp_changed = mcp_original.is_some() && remove_kern_mcp(&mut mcp_json, &mut actions)?;
    let mcp_delete = mcp_changed && is_empty_object(&mcp_json);
    if mcp_delete {
        actions.push(".mcp.json: delete empty file".into());
        deleted_files.push(MCP_REL.to_string());
    }

    Ok(RemovalPlan {
        hooks: FilePlan {
            path: hooks_path,
            original: hooks_original,
            json: hooks_json,
            changed: hooks_changed,
            delete: hooks_delete,
        },
        mcp: FilePlan {
            path: mcp_path,
            original: mcp_original,
            json: mcp_json,
            changed: mcp_changed,
            delete: mcp_delete,
        },
        actions,
        deleted_files,
    })
}

fn apply_plan(
    project: &ProjectPaths,
    plan: RemovalPlan,
    backup_prefix: &str,
) -> Result<RemovalReport> {
    let backup_dir = project.kern_dir.join("backups").join(format!(
        "{backup_prefix}-{}-{}",
        util::backup_stamp(),
        util::unique_suffix()
    ));
    let mut backups = Vec::new();
    if plan.mcp.changed {
        backup_file(&plan.mcp.path, &project.root, &backup_dir, &mut backups)?;
    }
    if plan.hooks.changed {
        backup_file(&plan.hooks.path, &project.root, &backup_dir, &mut backups)?;
    }

    let mut wrote_mcp = false;
    if plan.mcp.changed {
        apply_file_plan(&plan.mcp)?;
        wrote_mcp = true;
    }
    if plan.hooks.changed {
        if let Err(err) = apply_file_plan(&plan.hooks) {
            if wrote_mcp {
                let _ = restore_file_bytes(&plan.mcp.path, plan.mcp.original.as_deref());
            }
            return Err(err);
        }
    }

    let backup_dir = (!backups.is_empty()).then_some(backup_dir);
    Ok(RemovalReport {
        changed: plan.hooks.changed || plan.mcp.changed,
        actions: plan.actions,
        backups,
        backup_dir,
        deleted_files: plan.deleted_files,
    })
}

fn apply_file_plan(plan: &FilePlan) -> Result<()> {
    if plan.delete {
        if plan.path.exists() {
            fs::remove_file(&plan.path)?;
        }
    } else {
        write_json_pretty(&plan.path, &plan.json)?;
    }
    Ok(())
}

fn remove_kern_hooks(root: &mut Value, actions: &mut Vec<String>) -> Result<bool> {
    let Some(root_obj) = root.as_object_mut() else {
        return Ok(false);
    };
    let Some(hooks_value) = root_obj.get_mut("hooks") else {
        return Ok(false);
    };
    let Some(hooks_obj) = hooks_value.as_object_mut() else {
        return Err(KernError::Config(
            "refusing to modify .claude/settings.json: `hooks` exists but is not a JSON object"
                .into(),
        ));
    };
    let events: Vec<String> = hooks_obj.keys().cloned().collect();
    let mut any_removed = false;
    let mut empty_events = Vec::new();
    for event in events {
        let Some(groups_value) = hooks_obj.get_mut(&event) else {
            continue;
        };
        let Some(groups) = groups_value.as_array_mut() else {
            continue;
        };
        let mut removed_in_event = false;
        let mut kept_groups = Vec::with_capacity(groups.len());
        for mut group in std::mem::take(groups) {
            let mut removed_in_group = false;
            if let Some(group_obj) = group.as_object_mut() {
                if let Some(handlers_value) = group_obj.get_mut("hooks") {
                    if let Some(handlers) = handlers_value.as_array_mut() {
                        let before = handlers.len();
                        handlers.retain(|handler| !handler_invokes_kern_hook(handler));
                        if handlers.len() != before {
                            removed_in_group = true;
                        }
                    }
                }
            }
            if removed_in_group {
                removed_in_event = true;
                any_removed = true;
                let group_has_handlers = group
                    .get("hooks")
                    .and_then(Value::as_array)
                    .is_some_and(|handlers| !handlers.is_empty());
                if group_has_handlers {
                    kept_groups.push(group);
                }
            } else {
                kept_groups.push(group);
            }
        }
        *groups = kept_groups;
        if removed_in_event {
            actions.push(format!(".claude/settings.json: removed Kern {event} hook"));
            if groups.is_empty() {
                empty_events.push(event);
            }
        }
    }
    for event in empty_events {
        remove_key_preserving_order(hooks_obj, &event);
    }
    let hooks_empty = any_removed && hooks_obj.is_empty();
    if hooks_empty {
        remove_key_preserving_order(root_obj, "hooks");
    }
    Ok(any_removed)
}

fn remove_kern_mcp(root: &mut Value, actions: &mut Vec<String>) -> Result<bool> {
    let Some(root_obj) = root.as_object_mut() else {
        return Ok(false);
    };
    let Some(servers_value) = root_obj.get_mut("mcpServers") else {
        return Ok(false);
    };
    let Some(servers) = servers_value.as_object_mut() else {
        return Err(KernError::Config(
            "refusing to modify .mcp.json: `mcpServers` exists but is not a JSON object".into(),
        ));
    };
    let invokes_kern = servers.get("kern").is_some_and(json_mcp_entry_invokes_kern);
    if !invokes_kern {
        return Ok(false);
    }
    remove_key_preserving_order(servers, "kern");
    actions.push(".mcp.json: removed mcpServers.kern".into());
    let servers_empty = servers.is_empty();
    if servers_empty {
        remove_key_preserving_order(root_obj, "mcpServers");
    }
    Ok(true)
}

fn handler_invokes_kern_hook(handler: &Value) -> bool {
    handler
        .get("command")
        .and_then(Value::as_str)
        .is_some_and(kern_adapter_claude_code::command_invokes_kern_hook)
}

fn is_empty_object(value: &Value) -> bool {
    value.as_object().is_some_and(Map::is_empty)
}

fn remove_key_preserving_order(map: &mut Map<String, Value>, key: &str) -> Option<Value> {
    if !map.contains_key(key) {
        return None;
    }
    let old = std::mem::take(map);
    let mut removed = None;
    for (entry_key, value) in old {
        if entry_key == key {
            removed = Some(value);
        } else {
            map.insert(entry_key, value);
        }
    }
    removed
}

fn json_mcp_entry_invokes_kern(entry: &Value) -> bool {
    let Some(object) = entry.as_object() else {
        return false;
    };
    let Some(command) = object.get("command").and_then(Value::as_str) else {
        return false;
    };
    let exe = command
        .trim()
        .trim_matches(|ch| ch == '"' || ch == '\'')
        .replace('\\', "/");
    let base = exe.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
    let base = base.strip_suffix(".exe").unwrap_or(&base);
    if base != "kern" {
        return false;
    }
    object
        .get("args")
        .and_then(Value::as_array)
        .is_some_and(|args| {
            args.iter()
                .filter_map(Value::as_str)
                .any(|arg| arg == "mcp")
        })
}

fn restore_file_bytes(path: &Path, original: Option<&[u8]>) -> Result<()> {
    match original {
        Some(bytes) => fs::write(path, bytes)?,
        None => {
            if path.exists() {
                fs::remove_file(path)?;
            }
        }
    }
    Ok(())
}

fn read_json_object_with_original(path: &Path) -> Result<(Value, Option<Vec<u8>>)> {
    if !path.exists() {
        return Ok((json!({}), None));
    }
    let bytes = fs::read(path)?;
    let text = String::from_utf8(bytes.clone()).map_err(|err| {
        KernError::Config(format!(
            "refusing to modify {}: file is not valid UTF-8 ({err})",
            path.display()
        ))
    })?;
    if text.trim().is_empty() {
        return Ok((json!({}), Some(bytes)));
    }
    let value: Value = serde_json::from_str(&text).map_err(|err| {
        KernError::Config(format!(
            "refusing to modify {}: invalid JSON ({err})",
            path.display()
        ))
    })?;
    if !value.is_object() {
        return Err(KernError::Config(format!(
            "refusing to modify {}: top-level JSON value is not an object",
            path.display()
        )));
    }
    Ok((value, Some(bytes)))
}

fn ensure_object<'a>(
    value: &'a mut Value,
    key: &str,
    file_label: &str,
) -> Result<&'a mut Map<String, Value>> {
    match value.get(key) {
        Some(Value::Object(_)) => {}
        Some(_) => {
            return Err(KernError::Config(format!(
                "refusing to modify {file_label}: `{key}` exists but is not a JSON object"
            )))
        }
        None => {
            value[key] = json!({});
        }
    }
    Ok(value[key].as_object_mut().expect("object checked above"))
}

fn ensure_array<'a>(
    object: &'a mut Map<String, Value>,
    key: &str,
    file_label: &str,
) -> Result<&'a mut Vec<Value>> {
    match object.get(key) {
        Some(Value::Array(_)) => {}
        Some(_) => {
            return Err(KernError::Config(format!(
                "refusing to modify {file_label}: `{key}` exists but is not a JSON array"
            )))
        }
        None => {
            object.insert(key.to_string(), json!([]));
        }
    }
    Ok(object
        .get_mut(key)
        .and_then(Value::as_array_mut)
        .expect("array checked above"))
}

fn backup_file(
    path: &Path,
    root: &Path,
    backup_dir: &Path,
    backups: &mut Vec<String>,
) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    fs::create_dir_all(backup_dir)?;
    let name = path
        .strip_prefix(root)
        .ok()
        .map(|p| p.to_string_lossy().replace(['/', '\\'], "__"))
        .unwrap_or_else(|| {
            path.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "config.json".into())
        });
    let target = backup_dir.join(format!("{name}.bak"));
    fs::copy(path, &target)?;
    backups.push(target.to_string_lossy().to_string());
    Ok(())
}

fn write_json_pretty(path: &Path, value: &Value) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut text = serde_json::to_string_pretty(value)?;
    text.push('\n');
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "config.json".to_string());
    let tmp = path.with_file_name(format!(".{file_name}.tmp-{}", util::unique_suffix()));
    fs::write(&tmp, text)?;
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(KernError::Io(err));
    }
    Ok(())
}
