//! The `kern` command line interface.

mod args;
mod check;
mod hook;
mod locate;
mod util;

use std::fs;
use std::path::Path;

use clap::Parser;
use serde_json::{json, Value};

use args::*;
use kern_core::action::ActionKind;
use kern_core::config::{load_project_config, GlobalConfig};
use kern_core::ids::{now_rfc3339, timestamp_after_seconds};
use kern_core::models::{
    AuditOutcome, KnowledgeEntry, LockMode, MessageKind, NewKnowledge, NewSession, NewTask,
    TaskPriority, TaskStatus,
};
use kern_core::paths::ProjectPaths;
use kern_core::provenance::{KnowledgeKind, Provenance};
use kern_core::registry::Registry;
use kern_core::{KernError, Result, VERSION};
use kern_doctor::{run_doctor, DoctorReport, Severity};

fn main() {
    let cli = Cli::parse();
    let json = cli.json;
    match run(cli) {
        Ok(code) => std::process::exit(code),
        Err(err) => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({ "ok": false, "error": err.to_string() }))
                        .unwrap_or_else(|_| format!("{{\"ok\":false,\"error\":\"{err}\"}}"))
                );
            } else {
                eprintln!("error: {err}");
            }
            std::process::exit(1);
        }
    }
}

fn run(cli: Cli) -> Result<i32> {
    let json = cli.json;
    let dir = cli.dir.clone();
    match cli.command {
        Command::Init(args) => cmd_init(json, dir.as_deref(), args),
        Command::Doctor => cmd_doctor(json, dir.as_deref()),
        Command::Status => cmd_status(json, dir.as_deref()),
        Command::Index(args) => cmd_index(json, dir.as_deref(), args),
        Command::Export => cmd_export(json, dir.as_deref()),
        Command::Sessions { command } => cmd_sessions(json, dir.as_deref(), command),
        Command::Tasks { command } => cmd_tasks(json, dir.as_deref(), command),
        Command::Context(args) => cmd_context(json, dir.as_deref(), args),
        Command::Locate(args) => locate::cmd_locate(json, dir.as_deref(), args),
        Command::Knowledge { command } => cmd_knowledge(json, dir.as_deref(), command),
        Command::Policies { command } => cmd_policies(json, dir.as_deref(), command),
        Command::Locks { command } => cmd_locks(json, dir.as_deref(), command),
        Command::Audit { command } => cmd_audit(json, dir.as_deref(), command),
        Command::Usage { command } => cmd_usage(json, dir.as_deref(), command),
        Command::Check { command } => check::cmd_check(json, dir.as_deref(), command),
        Command::Failures { command } => cmd_failures(json, dir.as_deref(), command),
        Command::Messages { command } => cmd_messages(json, dir.as_deref(), command),
        Command::Checkpoint { command } => cmd_checkpoint(json, dir.as_deref(), command),
        Command::Restore(args) => cmd_restore(json, dir.as_deref(), args),
        Command::Plugins { command } => cmd_plugins(json, dir.as_deref(), command),
        Command::Integrate(args) => cmd_integrate(json, dir.as_deref(), args),
        Command::Mcp(args) => {
            let project = util::discover_project(dir.as_deref())?;
            let config = load_project_config(&project)?;
            kern_mcp::serve_stdio(&project, &config, args.session.as_deref())?;
            Ok(0)
        }
        Command::Hook(args) => hook::run_hook(&args.adapter, dir.as_deref()),
        Command::Uninstall(args) => cmd_uninstall(json, dir.as_deref(), args),
    }
}

// ---------------------------------------------------------------------------
// Project lifecycle
// ---------------------------------------------------------------------------

fn cmd_init(json: bool, dir: Option<&Path>, args: InitArgs) -> Result<i32> {
    let base = util::start_dir(dir)?;
    let target = match args.path {
        Some(path) if path.is_absolute() => path,
        Some(path) => base.join(path),
        None => base,
    };
    let project = ProjectPaths::new(target);
    let kerns = util::kerns()?;
    kerns.ensure_home()?;
    // Do not create machine-level config as a side effect of init; defaults
    // apply when no file exists and init only creates `.kern/` + registry.
    let global = util::load_global(&kerns)?;
    let options = kern_project::InitOptions {
        name: args.name,
        description: args.description,
        no_index: args.no_index,
    };
    let report = kern_project::initialize_project(&project, &kerns, &global, &options)?;
    if json {
        util::print_json(&report)?;
    } else {
        println!(
            "Initialized Kern project \"{}\" ({})",
            report.name, report.project_id
        );
        println!("  Root:      {}", report.root.display());
        println!("  Config:    {}", report.config_path.display());
        println!("  Database:  {}", report.db_path.display());
        println!(
            "  Files:     {} indexed, {} skipped",
            report.files_indexed, report.files_skipped
        );
        println!(
            "  Knowledge: {} entries ({} unknown gaps)",
            report.knowledge_created, report.unknown_gaps
        );
        match &report.git {
            Some(git) => {
                let branch = git.branch.as_deref().unwrap_or("(detached)");
                let head = git
                    .head
                    .as_deref()
                    .map(|h| &h[..h.len().min(12)])
                    .unwrap_or("unknown");
                println!(
                    "  Git:       branch {} @ {}{}",
                    branch,
                    head,
                    if git.is_worktree { " (worktree)" } else { "" }
                );
            }
            None => println!("  Git:       no repository detected (history is not reconstructed)"),
        }
        if !report.exports.is_empty() {
            println!(
                "  Exports:   {}",
                report
                    .exports
                    .iter()
                    .map(|name| format!(".kern/exports/{name}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        println!("Next: `kern doctor` for diagnostics or `kern context --query \"...\"`.");
    }
    Ok(0)
}

fn cmd_doctor(json: bool, dir: Option<&Path>) -> Result<i32> {
    let start = util::start_dir(dir)?;
    let project = ProjectPaths::discover(&start)?;
    let kerns = util::kerns()?;
    let report = run_doctor(project.as_ref(), &kerns)?;
    if json {
        util::print_json(&report)?;
    } else {
        print_doctor_human(&report);
    }
    Ok(if report.has_errors() { 1 } else { 0 })
}

fn print_doctor_human(report: &DoctorReport) {
    println!(
        "Kern doctor — v{} ({})",
        report.kern_version, report.generated_at
    );
    if let Some(project) = &report.project {
        println!(
            "Project: {} ({}) — policy enforcement: {}",
            project.name,
            project.root,
            match project.policy_enforcement {
                kern_doctor::PolicyEnforcement::HookConfigured => "hook configured",
                kern_doctor::PolicyEnforcement::AdvisoryOnly => "advisory only",
                kern_doctor::PolicyEnforcement::NoPolicies => "no policy rules",
            }
        );
    } else {
        println!("Project: none discovered");
    }
    println!(
        "Summary: {} ok, {} info, {} warning, {} error",
        report.summary.ok, report.summary.info, report.summary.warnings, report.summary.errors
    );
    println!();
    for diagnostic in &report.diagnostics {
        let tag = match diagnostic.severity {
            Severity::Ok => "ok   ",
            Severity::Info => "info ",
            Severity::Warning => "warn ",
            Severity::Error => "error",
        };
        println!("[{}] {} — {}", tag, diagnostic.title, diagnostic.message);
        if let Some(remediation) = &diagnostic.remediation {
            println!("        → {remediation}");
        }
    }
    let installed: Vec<_> = report.harnesses.iter().filter(|h| h.installed).collect();
    if !installed.is_empty() {
        println!();
        println!("Installed harnesses:");
        for harness in installed {
            let exe = harness.executable.as_deref().unwrap_or("?");
            let block = harness.capabilities.block_tool_calls.as_str();
            let mcp = harness.mcp_client.as_str();
            let configured = if harness.kern_mcp_configured {
                "yes"
            } else {
                "no"
            };
            println!(
                "  - {} ({}) at {} — block: {}, MCP client: {}, Kern MCP configured: {}",
                harness.display_name, harness.id, exe, block, mcp, configured
            );
        }
    }
}

fn cmd_status(json: bool, dir: Option<&Path>) -> Result<i32> {
    let project = util::discover_project(dir)?;
    let config = load_project_config(&project)?;
    let store = util::open_store(&project)?;
    let counts = store.knowledge_counts()?;
    let indexed_files = store.count_indexed_files()?;
    let active_sessions = store.list_sessions(true, 1000)?;
    let stale_cutoff = timestamp_after_seconds(-(config.coordination.session_stale_seconds as i64));
    let stale_sessions = store.stale_sessions(&stale_cutoff)?.len();
    let open_tasks = store.list_tasks(
        &kern_storage::TaskFilter {
            include_terminal: false,
            ..Default::default()
        },
        1000,
    )?;
    let active_locks = store.list_locks(false)?.len();
    let failures_open = store.list_failures(false, 1000)?.len();
    let usage = store.usage_summary(None)?;
    let project_id = store.get_meta("project_id")?;
    let db_bytes = fs::metadata(&project.db).map(|m| m.len()).unwrap_or(0);

    let payload = json!({
        "kern_version": VERSION,
        "project": {
            "id": project_id,
            "name": config.effective_name(&project.root),
            "root": project.root.to_string_lossy(),
            "db": project.db.to_string_lossy(),
            "db_bytes": db_bytes,
            "schema_version": store.schema_version()?,
            "policy_enforcement": if config.policy == kern_core::config::PolicySection::default() { "default" } else { "custom" },
        },
        "knowledge": counts,
        "indexed_files": indexed_files,
        "sessions": { "active": active_sessions.len(), "stale": stale_sessions },
        "tasks": { "open": open_tasks.len() },
        "locks": { "active": active_locks },
        "failures": { "unresolved": failures_open },
        "usage": usage,
    });
    if json {
        util::print_json(&payload)?;
    } else {
        println!(
            "Project: {} ({})",
            config.effective_name(&project.root),
            project_id.as_deref().unwrap_or("unregistered")
        );
        println!("  Root:       {}", project.root.display());
        println!(
            "  Database:   {} ({:.1} KiB)",
            project.db.display(),
            db_bytes as f64 / 1024.0
        );
        println!(
            "  Knowledge:  {} total, {} critical, {} stale",
            counts.total, counts.critical, counts.stale
        );
        if !counts.by_kind.is_empty() {
            let parts: Vec<String> = counts
                .by_kind
                .iter()
                .map(|(kind, count)| format!("{kind}={count}"))
                .collect();
            println!("  By kind:    {}", parts.join(", "));
        }
        println!("  Files:      {indexed_files} indexed");
        println!(
            "  Sessions:   {} active ({} stale)",
            active_sessions.len(),
            stale_sessions
        );
        println!("  Tasks:      {} open", open_tasks.len());
        println!("  Locks:      {active_locks} active");
        println!("  Failures:   {failures_open} unresolved signatures");
        println!(
            "  Usage:      {} events; measured {} tokens; net estimated saved {} tokens (overhead {} bytes)",
            usage.events, usage.measured_tokens, usage.net_estimated_tokens_saved, usage.overhead_bytes
        );
        if counts.total == 0 {
            println!("Hint: run `kern index` to build the project knowledge baseline.");
        } else if counts.stale > 0 {
            println!("Hint: run `kern index` to refresh stale entries.");
        }
    }
    Ok(0)
}

fn cmd_index(json: bool, dir: Option<&Path>, args: IndexArgs) -> Result<i32> {
    let project = util::discover_project(dir)?;
    let config = load_project_config(&project)?;
    let mut store = util::open_store(&project)?;
    let redactor = util::cli_redactor()?;
    let report = if args.rebuild {
        kern_project::rebuild_knowledge_with_redactor(&project, &config, &mut store, &redactor)?
    } else {
        kern_project::refresh_project_with_redactor(&project, &config, &mut store, &redactor)?
    };
    if json {
        util::print_json(&report)?;
    } else {
        println!(
            "Index refreshed: {} added, {} updated, {} removed, {} unchanged, {} skipped",
            report.added, report.updated, report.removed, report.unchanged, report.files_skipped
        );
        println!(
            "  Total indexed: {} files; knowledge entries created: {}; stale marked: {}",
            report.files_indexed_total, report.knowledge_created, report.stale_entries_marked
        );
        if !report.exports.is_empty() {
            println!("  Exports updated: {}", report.exports.join(", "));
        }
    }
    Ok(0)
}

fn cmd_export(json: bool, dir: Option<&Path>) -> Result<i32> {
    let project = util::discover_project(dir)?;
    let config = load_project_config(&project)?;
    let store = util::open_store(&project)?;
    let redactor = util::cli_redactor()?;
    let exports =
        kern_project::export_markdown_with_redactor(&project, &store, &config, &redactor)?;
    if json {
        util::print_json(&json!({
            "directory": project.exports_dir.to_string_lossy(),
            "files": exports
        }))?;
    } else {
        println!(
            "Exported {} file(s) to {}",
            exports.len(),
            project.exports_dir.display()
        );
        for file in &exports {
            println!("  - {file}");
        }
    }
    Ok(0)
}

fn cmd_uninstall(json: bool, dir: Option<&Path>, args: UninstallArgs) -> Result<i32> {
    let project = util::discover_project(dir)?;
    let kerns = util::kerns()?;
    let registry_path = kerns.registry();
    let registry = match Registry::load(&registry_path) {
        Ok(registry) => Some(registry),
        Err(err) => {
            if args.purge_home {
                None
            } else {
                return Err(KernError::Config(format!(
                    "machine registry is unreadable ({}): {err}; pass --purge-home with --yes to remove it",
                    registry_path.display()
                )));
            }
        }
    };
    let in_registry = registry
        .as_ref()
        .map(|r| {
            r.projects
                .iter()
                .any(|record| kern_core::paths::paths_equal(Path::new(&record.path), &project.root))
        })
        .unwrap_or(false);

    let kern_dir_exists = project.kern_dir.exists();
    let home_exists = kerns.home.exists();

    if !args.yes {
        if json {
            util::print_json(&json!({
                "applied": false,
                "project_root": project.root.to_string_lossy(),
                "kern_dir": project.kern_dir.to_string_lossy(),
                "kern_dir_exists": kern_dir_exists,
                "registry": registry_path.to_string_lossy(),
                "registry_entry_present": in_registry,
                "purge_home": args.purge_home,
                "home_dir": kerns.home.to_string_lossy(),
                "home_exists": home_exists,
                "note": "Nothing was removed. Re-run with --yes to apply."
            }))?;
        } else {
            println!("Uninstall preview (nothing has been removed):");
            println!(
                "  {} {}{}",
                if kern_dir_exists { "remove" } else { "absent" },
                project.kern_dir.display(),
                if kern_dir_exists {
                    ""
                } else {
                    " (nothing to do)"
                }
            );
            println!(
                "  {} machine registry entry for this project in {}",
                if in_registry { "remove" } else { "absent" },
                registry_path.display()
            );
            if args.purge_home {
                let (removable, preserved) = machine_home_inventory(&kerns.home)?;
                println!(
                    "  machine-level Kern home {}: remove {} known file(s), preserve {} other entry/entries",
                    kerns.home.display(),
                    removable.len(),
                    preserved.len()
                );
                for path in &removable {
                    println!("    remove  {}", path.display());
                }
                for name in &preserved {
                    println!("    keep    {name}");
                }
                println!(
                    "  Note: only Kern config/registry files are removed. Other files and other projects' .kern directories are untouched."
                );
            }
            println!("Application source files are never touched.");
            println!("Re-run with --yes to apply.");
        }
        return Ok(0);
    }

    // Apply.
    let mut kern_dir_removed = false;
    if kern_dir_exists {
        // Safety: only remove the `.kern` directory inside the disposed project root.
        if project.kern_dir.file_name().map(|n| n == ".kern") != Some(true)
            || !project.kern_dir.starts_with(&project.root)
        {
            return Err(KernError::InvalidInput(format!(
                "refusing to remove unexpected path {}",
                project.kern_dir.display()
            )));
        }
        fs::remove_dir_all(&project.kern_dir)?;
        kern_dir_removed = true;
    }

    let mut registry_entry_removed = false;
    if registry.is_some() {
        registry_entry_removed =
            Registry::unregister_project_in_home(&kerns, &project.root)?.is_some();
    }

    let mut home_purged = false;
    let mut home_removed_files: Vec<String> = Vec::new();
    let mut home_preserved: Vec<String> = Vec::new();
    if args.purge_home && kerns.home.exists() {
        let (removable, preserved) = machine_home_inventory(&kerns.home)?;
        for path in &removable {
            if path.is_dir() {
                // Lock directories are removed only if empty.
                if fs::remove_dir(path).is_ok() {
                    home_removed_files.push(path.to_string_lossy().to_string());
                } else {
                    home_preserved.push(path.to_string_lossy().to_string());
                }
            } else {
                fs::remove_file(path)?;
                home_removed_files.push(path.to_string_lossy().to_string());
            }
        }
        home_preserved.extend(preserved);
        // Remove the directory only when it is now empty; never recursive.
        home_purged = fs::remove_dir(&kerns.home).is_ok();
    }

    if json {
        util::print_json(&json!({
            "applied": true,
            "removed_kern_dir": kern_dir_removed,
            "kern_dir": project.kern_dir.to_string_lossy(),
            "registry_entry_removed": registry_entry_removed,
            "home_purged": home_purged,
            "home_dir": kerns.home.to_string_lossy(),
            "home_removed_files": home_removed_files,
            "home_preserved": home_preserved,
        }))?;
    } else {
        println!(
            "{} {}",
            if kern_dir_removed {
                "Removed"
            } else {
                "Not present:"
            },
            project.kern_dir.display()
        );
        println!(
            "{} registry entry in {}",
            if registry_entry_removed {
                "Removed"
            } else {
                "No"
            },
            registry_path.display()
        );
        if args.purge_home {
            println!(
                "Machine-level files: removed {} known file(s); {} home directory {}",
                home_removed_files.len(),
                if home_purged {
                    "removed empty"
                } else if home_preserved.is_empty() {
                    "was not present:"
                } else {
                    "kept non-empty (other files preserved):"
                },
                kerns.home.display()
            );
            for name in &home_preserved {
                println!("  kept {name}");
            }
        }
        println!("Application source files were not modified.");
    }
    Ok(0)
}

/// Inventory machine-level Kern home entries without deleting anything.
/// Only recognized Kern files are removable; arbitrary files are preserved.
fn machine_home_inventory(home: &Path) -> Result<(Vec<std::path::PathBuf>, Vec<String>)> {
    let mut removable = Vec::new();
    let mut preserved = Vec::new();
    if !home.is_dir() {
        return Ok((removable, preserved));
    }
    let mut entries: Vec<_> = fs::read_dir(home)?.filter_map(|entry| entry.ok()).collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_file() {
            let is_registry = name == "registry.json" && Registry::load(&path).is_ok();
            let is_config = name == "config.toml" && GlobalConfig::load(&path).is_ok();
            let is_tmp = name.starts_with("registry.json.") && name.ends_with(".tmp");
            if is_registry || is_config || is_tmp {
                removable.push(path);
            } else {
                preserved.push(name);
            }
        } else if name == "registry.lock" && path.is_dir() {
            removable.push(path);
        } else {
            preserved.push(name);
        }
    }
    Ok((removable, preserved))
}

// ---------------------------------------------------------------------------
// Sessions
// ---------------------------------------------------------------------------

fn cmd_sessions(json: bool, dir: Option<&Path>, command: SessionsCommand) -> Result<i32> {
    let project = util::discover_project(dir)?;
    let store = util::open_store(&project)?;
    match command {
        SessionsCommand::List { all, limit } => {
            let sessions = store.list_sessions(!all, limit)?;
            if json {
                util::print_json(&sessions)?;
            } else if sessions.is_empty() {
                println!("No sessions registered.");
            } else {
                let rows: Vec<Vec<String>> = sessions
                    .iter()
                    .map(|session| {
                        vec![
                            session.id.clone(),
                            session.harness.clone(),
                            session.status.to_string(),
                            session.last_seen_at.clone(),
                            session.name.clone().unwrap_or_default(),
                            session.external_id.clone().unwrap_or_default(),
                            session.worktree.clone().unwrap_or_default(),
                        ]
                    })
                    .collect();
                util::print_table(
                    &[
                        "ID",
                        "HARNESS",
                        "STATUS",
                        "LAST SEEN",
                        "NAME",
                        "EXTERNAL",
                        "WORKTREE",
                    ],
                    &rows,
                );
            }
        }
        SessionsCommand::Register {
            harness,
            external_id,
            name,
            worktree,
            metadata,
        } => {
            let metadata_value = match metadata {
                Some(text) => {
                    let value: Value = serde_json::from_str(&text).map_err(|err| {
                        KernError::InvalidInput(format!("--metadata must be valid JSON: {err}"))
                    })?;
                    if !value.is_object() {
                        return Err(KernError::InvalidInput(
                            "--metadata must be a JSON object".into(),
                        ));
                    }
                    value
                }
                None => json!({}),
            };
            let input = NewSession {
                harness,
                external_id,
                name,
                working_dir: Some(project.root.to_string_lossy().to_string()),
                worktree,
                metadata: metadata_value,
            };
            let session = kern_coordination::register_session(&store, &input)?;
            if json {
                util::print_json(&session)?;
            } else {
                println!(
                    "Registered session {} (harness={}, status={})",
                    session.id, session.harness, session.status
                );
            }
        }
        SessionsCommand::Heartbeat { session } => {
            let updated = kern_coordination::heartbeat_session(&store, &session)?;
            if json {
                util::print_json(&updated)?;
            } else {
                println!(
                    "Heartbeat recorded for {} at {}",
                    updated.id, updated.last_seen_at
                );
            }
        }
        SessionsCommand::End { session } => {
            let ended = kern_coordination::end_session(&store, &session)?;
            if json {
                util::print_json(&ended)?;
            } else {
                println!("Ended session {}", ended.id);
            }
        }
    }
    Ok(0)
}

// ---------------------------------------------------------------------------
// Tasks
// ---------------------------------------------------------------------------

fn parse_priority(value: Option<&str>) -> Result<Option<TaskPriority>> {
    match value {
        Some(text) => Ok(Some(text.parse::<TaskPriority>()?)),
        None => Ok(None),
    }
}

fn cmd_tasks(json: bool, dir: Option<&Path>, command: TasksCommand) -> Result<i32> {
    let project = util::discover_project(dir)?;
    let mut store = util::open_store(&project)?;
    let redactor = util::cli_redactor()?;
    match command {
        TasksCommand::List {
            status,
            owner,
            all,
            limit,
        } => {
            let status = match status.as_deref() {
                Some(value) => Some(value.parse::<TaskStatus>()?),
                None => None,
            };
            let tasks = store.list_tasks(
                &kern_storage::TaskFilter {
                    status,
                    owner: owner.clone(),
                    include_terminal: all || status.is_some(),
                },
                limit,
            )?;
            if json {
                util::print_json(&tasks)?;
            } else if tasks.is_empty() {
                println!("No tasks found.");
            } else {
                let rows: Vec<Vec<String>> = tasks
                    .iter()
                    .map(|task| {
                        vec![
                            task.id.clone(),
                            task.status.to_string(),
                            task.priority.to_string(),
                            task.owner_session.clone().unwrap_or_else(|| "-".into()),
                            task.title.clone(),
                            if task.files.is_empty() {
                                "-".into()
                            } else {
                                task.files.join(",")
                            },
                            if task.dependencies.is_empty() {
                                "-".into()
                            } else {
                                task.dependencies.join(",")
                            },
                        ]
                    })
                    .collect();
                util::print_table(
                    &[
                        "ID",
                        "STATUS",
                        "PRIORITY",
                        "OWNER",
                        "TITLE",
                        "FILES",
                        "DEPENDS ON",
                    ],
                    &rows,
                );
            }
        }
        TasksCommand::Add {
            title,
            description,
            priority,
            files,
            depends_on,
            session,
            allow_duplicate,
        } => {
            let mut input = NewTask::new(redactor.redact(&title).text);
            input.description = redactor.redact(&description).text;
            input.priority = priority.parse::<TaskPriority>()?;
            input.files = files;
            input.dependencies = depends_on;
            input.created_by = session.clone();
            let creation = kern_coordination::create_task(
                &mut store,
                &input,
                session.as_deref(),
                allow_duplicate,
            )?;
            if json {
                util::print_json(&creation)?;
            } else {
                println!(
                    "Created task {} \"{}\" ({}, priority {})",
                    creation.task.id,
                    creation.task.title,
                    creation.task.status,
                    creation.task.priority
                );
                if !creation.overlaps.is_empty() {
                    let others: Vec<String> = creation
                        .overlaps
                        .iter()
                        .map(|t| {
                            format!(
                                "{} ({})",
                                t.id,
                                t.owner_session.as_deref().unwrap_or("unowned")
                            )
                        })
                        .collect();
                    println!(
                        "Warning: overlapping declared files with: {}",
                        others.join(", ")
                    );
                }
            }
        }
        TasksCommand::Show { task_id } => {
            let task = store
                .get_task(&task_id)?
                .ok_or_else(|| KernError::NotFound(format!("task `{task_id}`")))?;
            if json {
                util::print_json(&task)?;
            } else {
                println!("Task {} — {}", task.id, task.title);
                println!("  Status:   {}", task.status);
                println!("  Priority: {}", task.priority);
                println!(
                    "  Owner:    {}",
                    task.owner_session.as_deref().unwrap_or("(unowned)")
                );
                println!(
                    "  Created:  {} by {}",
                    task.created_at,
                    task.created_by.as_deref().unwrap_or("unknown")
                );
                if !task.description.is_empty() {
                    println!("  Description: {}", task.description);
                }
                if !task.files.is_empty() {
                    println!("  Files:    {}", task.files.join(", "));
                }
                if !task.dependencies.is_empty() {
                    println!("  Depends:  {}", task.dependencies.join(", "));
                }
                if let Some(evidence) = &task.evidence {
                    println!("  Evidence: {evidence}");
                }
            }
        }
        TasksCommand::Claim { task_id, session } => {
            let task = kern_coordination::claim_task(&store, &task_id, &session)?;
            if json {
                util::print_json(&task)?;
            } else {
                println!("Claimed task {} for session {}", task.id, session);
            }
        }
        TasksCommand::Release { task_id, session } => {
            let task = kern_coordination::release_task(&store, &task_id, &session)?;
            if json {
                util::print_json(&task)?;
            } else {
                println!("Released task {} back to the pool", task.id);
            }
        }
        TasksCommand::Complete {
            task_id,
            evidence,
            session,
        } => {
            let config = load_project_config(&project)?;
            kern_coordination::verify_task_completion_gate(&store, &config, &task_id)?;
            let evidence = redactor.redact(&evidence).text;
            let task =
                kern_coordination::complete_task(&store, &task_id, session.as_deref(), &evidence)?;
            if json {
                util::print_json(&task)?;
            } else {
                println!("Completed task {} with evidence recorded", task.id);
            }
        }
        TasksCommand::Status {
            task_id,
            status,
            session,
            note,
        } => {
            let status = status.parse::<TaskStatus>()?;
            let note = note.map(|value| redactor.redact(&value).text);
            let task = kern_coordination::set_task_status(
                &store,
                &task_id,
                status,
                session.as_deref(),
                note.as_deref(),
            )?;
            if json {
                util::print_json(&task)?;
            } else {
                println!("Task {} is now {}", task.id, task.status);
            }
        }
        TasksCommand::Update {
            task_id,
            description,
            priority,
            files,
            session,
        } => {
            let priority = parse_priority(priority.as_deref())?;
            let files: Option<Vec<String>> = if files.is_empty() {
                None
            } else {
                Some(
                    files
                        .iter()
                        .flat_map(|item| item.split(','))
                        .map(|item| item.trim().to_string())
                        .filter(|item| !item.is_empty())
                        .collect(),
                )
            };
            let description = description.map(|value| redactor.redact(&value).text);
            let task = kern_coordination::update_task(
                &store,
                &task_id,
                description.as_deref(),
                priority,
                files.as_deref(),
                session.as_deref(),
            )?;
            if json {
                util::print_json(&task)?;
            } else {
                println!("Updated task {}", task.id);
            }
        }
        TasksCommand::DepAdd {
            task_id,
            depends_on,
        } => {
            let task = kern_coordination::add_dependency(&store, &task_id, &depends_on)?;
            if json {
                util::print_json(&task)?;
            } else {
                println!("Task {} now depends on {}", task.id, depends_on);
            }
        }
        TasksCommand::DepRemove {
            task_id,
            depends_on,
        } => {
            let task = kern_coordination::remove_dependency(&store, &task_id, &depends_on)?;
            if json {
                util::print_json(&task)?;
            } else {
                println!("Removed dependency {} -> {}", task.id, depends_on);
            }
        }
        TasksCommand::Handoff {
            task_id,
            from,
            to,
            note,
        } => {
            let note = redactor.redact(&note).text;
            let result = kern_coordination::handoff_task(&mut store, &task_id, &from, &to, &note)?;
            if json {
                util::print_json(&result)?;
            } else {
                println!(
                    "Handed off task {} from {} to {}; message {} sent",
                    result.task.id, from, to, result.message.id
                );
            }
        }
    }
    Ok(0)
}

// ---------------------------------------------------------------------------
// Context and knowledge
// ---------------------------------------------------------------------------

fn cmd_context(json: bool, dir: Option<&Path>, args: ContextArgs) -> Result<i32> {
    let project = util::discover_project(dir)?;
    let config = load_project_config(&project)?;
    let store = util::open_store(&project)?;
    if let Some(session) = &args.session {
        if store.get_session(session)?.is_none() {
            return Err(KernError::NotFound(format!("session `{session}`")));
        }
    }
    if args.recover {
        let session_id = args.session.clone().ok_or_else(|| {
            KernError::InvalidInput("--recover requires --session <SESSION_ID>".into())
        })?;
        let redactor = util::cli_redactor()?;
        let request = kern_context::RecoveryRequest {
            session_id,
            query: args.query,
            max_tokens: args.max_tokens,
            record_usage: true,
        };
        let pack = kern_context::build_recovery_pack(&store, &config, &request, &redactor)?;
        if json || args.show_meta {
            util::print_json(&pack)?;
        } else {
            println!("{}", pack.text);
        }
        return Ok(0);
    }
    let request = kern_context::ContextRequest {
        query: args.query.unwrap_or_default(),
        max_tokens: args.max_tokens,
        session_id: args.session,
        record_usage: true,
    };
    let pack = kern_context::build_context(&store, &config, &request)?;
    if json || args.show_meta {
        util::print_json(&pack)?;
    } else {
        println!("{}", pack.text);
    }
    Ok(0)
}

fn knowledge_row(entry: &KnowledgeEntry) -> Vec<String> {
    vec![
        entry.id.clone(),
        entry.kind.to_string(),
        entry.provenance.to_string(),
        if entry.critical {
            "yes".into()
        } else {
            "no".into()
        },
        if entry.stale {
            "stale".into()
        } else {
            "fresh".into()
        },
        entry.source.clone().unwrap_or_else(|| "-".into()),
        entry.title.clone(),
    ]
}

fn cmd_knowledge(json: bool, dir: Option<&Path>, command: KnowledgeCommand) -> Result<i32> {
    let project = util::discover_project(dir)?;
    let store = util::open_store(&project)?;
    match command {
        KnowledgeCommand::List {
            kind,
            provenance,
            critical,
            tag,
            fresh,
            limit,
        } => {
            let kind = match kind.as_deref() {
                Some(value) => Some(value.parse::<KnowledgeKind>()?),
                None => None,
            };
            let provenance = match provenance.as_deref() {
                Some(value) => Some(value.parse::<Provenance>()?),
                None => None,
            };
            let entries = store.list_knowledge(&kern_storage::KnowledgeFilter {
                kind,
                provenance,
                include_stale: !fresh,
                critical_only: critical,
                tag,
                limit: Some(limit),
                ..Default::default()
            })?;
            if json {
                util::print_json(&entries)?;
            } else if entries.is_empty() {
                println!("No knowledge entries matched.");
            } else {
                let rows: Vec<Vec<String>> = entries.iter().map(knowledge_row).collect();
                util::print_table(
                    &[
                        "ID",
                        "KIND",
                        "PROVENANCE",
                        "CRITICAL",
                        "STATE",
                        "SOURCE",
                        "TITLE",
                    ],
                    &rows,
                );
            }
        }
        KnowledgeCommand::Search {
            query,
            limit,
            include_stale,
        } => {
            let entries = store.search_knowledge(&query, limit, include_stale)?;
            if json {
                util::print_json(&entries)?;
            } else if entries.is_empty() {
                println!("No matching knowledge entries.");
            } else {
                for entry in &entries {
                    println!(
                        "{} [{}][{}]{} {}",
                        entry.id,
                        entry.kind,
                        entry.provenance,
                        if entry.stale { " (stale)" } else { "" },
                        entry.title
                    );
                    println!("    {}", util::truncate(&entry.content, 140));
                    if let Some(source) = &entry.source {
                        println!("    source: {source}  observed: {}", entry.observed_at);
                    }
                }
            }
        }
        KnowledgeCommand::Add {
            kind,
            title,
            content,
            source,
            tags,
            critical,
            provenance,
            confidence,
        } => {
            let kind = kind.parse::<KnowledgeKind>()?;
            let provenance = provenance.parse::<Provenance>()?;
            let kerns = util::kerns()?;
            let global = util::load_global(&kerns)?;
            let redactor = util::make_redactor(&global)?;
            let title = redactor.redact(title.trim()).text;
            let content = redactor.redact(content.trim()).text;
            let source = source
                .map(|value| redactor.redact(&value).text)
                .or_else(|| (provenance == Provenance::UserConfirmed).then(|| "user".to_string()));
            let tags = tags
                .into_iter()
                .map(|tag| redactor.redact(&tag).text)
                .collect();
            let input = NewKnowledge {
                kind,
                title,
                content,
                provenance,
                source,
                source_path: None,
                confidence,
                critical,
                tags,
                observed_at: None,
                valid_until: None,
                owner: Some("user".to_string()),
            };
            let entry = store.insert_knowledge(&input)?;
            util::audit(
                &store,
                Some("user"),
                "knowledge.add",
                Some(&entry.id),
                AuditOutcome::Info,
                json!({ "kind": entry.kind.as_str(), "provenance": entry.provenance.as_str(), "critical": entry.critical }),
                None,
            )?;
            if json {
                util::print_json(&entry)?;
            } else {
                println!(
                    "Added knowledge {} [{}][{}]{} {}",
                    entry.id,
                    entry.kind,
                    entry.provenance,
                    if entry.critical { " [critical]" } else { "" },
                    entry.title
                );
            }
        }
        KnowledgeCommand::Show { id } => {
            let entry = store
                .get_knowledge(&id)?
                .ok_or_else(|| KernError::NotFound(format!("knowledge entry `{id}`")))?;
            if json {
                util::print_json(&entry)?;
            } else {
                println!("{} — {}", entry.id, entry.title);
                println!("  Kind:       {}", entry.kind);
                println!(
                    "  Provenance: {} (confidence {:.2})",
                    entry.provenance, entry.confidence
                );
                println!(
                    "  State:      {}",
                    if entry.stale { "stale" } else { "fresh" }
                );
                if entry.critical {
                    println!("  Critical:   yes");
                }
                if let Some(source) = &entry.source {
                    println!("  Source:     {source}");
                }
                if let Some(path) = &entry.source_path {
                    println!("  Source path: {path}");
                }
                println!("  Observed:   {}", entry.observed_at);
                if let Some(valid_until) = &entry.valid_until {
                    println!("  Valid until: {valid_until}");
                }
                if !entry.tags.is_empty() {
                    println!("  Tags:       {}", entry.tags.join(", "));
                }
                println!();
                println!("{}", entry.content);
            }
        }
        KnowledgeCommand::Remove { id } => {
            let exists = store.get_knowledge(&id)?.is_some();
            if !exists {
                return Err(KernError::NotFound(format!("knowledge entry `{id}`")));
            }
            let removed = store.delete_knowledge(&id)?;
            util::audit(
                &store,
                Some("user"),
                "knowledge.remove",
                Some(&id),
                AuditOutcome::Info,
                json!({ "removed": removed }),
                None,
            )?;
            if json {
                util::print_json(&json!({ "id": id, "removed": removed }))?;
            } else {
                println!("Removed knowledge {id}");
            }
        }
        KnowledgeCommand::Confirm { id } => {
            let mut entry = store
                .get_knowledge(&id)?
                .ok_or_else(|| KernError::NotFound(format!("knowledge entry `{id}`")))?;
            if entry.provenance == Provenance::UserConfirmed && !entry.stale {
                if json {
                    util::print_json(&entry)?;
                } else {
                    println!("Knowledge {id} is already user-confirmed.");
                }
            } else {
                entry.provenance = Provenance::UserConfirmed;
                entry.confidence = 1.0;
                entry.owner = Some("user".to_string());
                entry.stale = false;
                entry.observed_at = now_rfc3339();
                let updated = store.replace_knowledge(&entry)?;
                util::audit(
                    &store,
                    Some("user"),
                    "knowledge.confirm",
                    Some(&updated.id),
                    AuditOutcome::Info,
                    json!({ "kind": updated.kind.as_str() }),
                    None,
                )?;
                if json {
                    util::print_json(&updated)?;
                } else {
                    println!("Confirmed knowledge {} as user_confirmed", updated.id);
                }
            }
        }
        KnowledgeCommand::RebuildIndex => {
            store.rebuild_knowledge_fts()?;
            if json {
                util::print_json(&json!({ "rebuilt": true }))?;
            } else {
                println!("Rebuilt FTS5 knowledge index from the knowledge table.");
            }
        }
    }
    Ok(0)
}

// ---------------------------------------------------------------------------
// Policies
// ---------------------------------------------------------------------------

fn cmd_policies(json: bool, dir: Option<&Path>, command: PoliciesCommand) -> Result<i32> {
    let project = util::discover_project(dir)?;
    let config = load_project_config(&project)?;
    let engine = kern_policy::PolicyEngine::new(&config.policy)?;
    let redactor = util::cli_redactor()?;
    match command {
        PoliciesCommand::List => {
            let summary = engine.summary();
            if json {
                util::print_json(&json!({
                    "rule_count": engine.rule_count(),
                    "rules": summary,
                    "policy": config.policy,
                }))?;
            } else {
                println!("Policy rules ({} compiled):", engine.rule_count());
                let rows: Vec<Vec<String>> = summary
                    .iter()
                    .map(|rule| {
                        vec![
                            rule.rule_id.clone(),
                            rule.effect.to_string(),
                            rule.description.clone(),
                            rule.source.clone(),
                        ]
                    })
                    .collect();
                util::print_table(&["RULE", "EFFECT", "DESCRIPTION", "SOURCE"], &rows);
                println!();
                println!(
                    "Precedence: deny > require_approval > allow. Unmatched actions are allowed."
                );
                println!("Enforcement only happens where a blocking harness hook is configured; otherwise policies are advisory.");
            }
            Ok(0)
        }
        PoliciesCommand::Check {
            action,
            target,
            session,
        } => {
            let kind = action.parse::<ActionKind>()?;
            let target = match kind {
                ActionKind::FileWrite | ActionKind::FileDelete => {
                    kern_core::action::relativize_to_root(&project.root, &target)
                }
                _ => target,
            };
            let action_obj = kern_policy::Action::new(kind, target.clone())
                .with_session(session.clone().unwrap_or_else(|| "cli".into()));
            let decision = engine.evaluate(&action_obj);
            let outcome = match decision.effect {
                kern_policy::Effect::Allow => AuditOutcome::Allow,
                kern_policy::Effect::RequireApproval => AuditOutcome::RequireApproval,
                kern_policy::Effect::Deny => AuditOutcome::Deny,
            };
            let audit_subject = format!("{}:{}", kind.as_str(), redactor.redact(&target).text);
            let audit_details = redactor.redact_json(&serde_json::to_value(&decision)?);
            util::audit(
                &store_for_audit(&project)?,
                session.as_deref().or(Some("cli")),
                "policy.check",
                Some(&audit_subject),
                outcome,
                audit_details,
                decision.matched_rules.first().map(|r| r.rule_id.as_str()),
            )?;
            if json {
                util::print_json(&decision)?;
            } else {
                println!("Action: {} {}", kind, target);
                println!("Effect: {}", decision.effect);
                println!("Permits execution: {}", decision.permits_execution);
                println!("Reason: {}", decision.reason);
                if !decision.matched_rules.is_empty() {
                    for rule in &decision.matched_rules {
                        println!("  - [{}] {}: {}", rule.effect, rule.rule_id, rule.detail);
                    }
                }
                println!("Note: advisory unless a blocking harness hook enforces this policy.");
            }
            let code = match decision.effect {
                kern_policy::Effect::Allow => 0,
                kern_policy::Effect::RequireApproval => 10,
                kern_policy::Effect::Deny => 20,
            };
            Ok(code)
        }
    }
}

fn store_for_audit(project: &ProjectPaths) -> Result<kern_storage::Store> {
    util::open_store(project)
}

// ---------------------------------------------------------------------------
// Locks
// ---------------------------------------------------------------------------

fn cli_lock_resource(resource: &str) -> String {
    let trimmed = resource.trim();
    if trimmed.starts_with("file:") || trimmed.contains(':') {
        kern_coordination::lock_resource(trimmed)
    } else {
        kern_coordination::file_lock_resource(trimmed)
    }
}

fn cmd_locks(json: bool, dir: Option<&Path>, command: LocksCommand) -> Result<i32> {
    let project = util::discover_project(dir)?;
    let config = load_project_config(&project)?;
    let mut store = util::open_store(&project)?;
    match command {
        LocksCommand::List { all } => {
            let locks = store.list_locks(all)?;
            if json {
                util::print_json(&locks)?;
            } else if locks.is_empty() {
                println!("No {}locks.", if all { "" } else { "active " });
            } else {
                let rows: Vec<Vec<String>> = locks
                    .iter()
                    .map(|lock| {
                        vec![
                            lock.resource.clone(),
                            lock.mode.to_string(),
                            lock.session_id.clone(),
                            lock.expires_at.clone(),
                            lock.reason.clone().unwrap_or_default(),
                        ]
                    })
                    .collect();
                util::print_table(&["RESOURCE", "MODE", "SESSION", "EXPIRES", "REASON"], &rows);
            }
        }
        LocksCommand::Acquire {
            resource,
            session,
            mode,
            reason,
            ttl,
        } => {
            let resource = cli_lock_resource(&resource);
            let mode = mode.parse::<LockMode>()?;
            let lock = kern_coordination::acquire_lock(
                &mut store,
                &config.coordination,
                &session,
                &resource,
                mode,
                reason.as_deref(),
                ttl,
            )?;
            if json {
                util::print_json(&lock)?;
            } else {
                println!(
                    "Locked {} ({}) for session {} until {}",
                    lock.resource, lock.mode, lock.session_id, lock.expires_at
                );
            }
        }
        LocksCommand::Release {
            resource,
            session,
            force,
        } => {
            let resource = cli_lock_resource(&resource);
            let actor = match (&session, force) {
                (Some(session), _) => session.clone(),
                (None, true) => "cli".to_string(),
                (None, false) => {
                    return Err(KernError::InvalidInput(
                        "--session is required unless --force is used".into(),
                    ))
                }
            };
            let released = kern_coordination::release_lock(&store, &actor, &resource, force)?;
            if !released && !force {
                return Err(KernError::NotFound(format!(
                    "no lock on `{resource}` held by session `{actor}`"
                )));
            }
            if json {
                util::print_json(&json!({ "resource": resource, "released": released }))?;
            } else if released {
                println!("Released lock {}", resource);
            } else {
                println!("No lock held on {}", resource);
            }
        }
        LocksCommand::Renew {
            resource,
            session,
            ttl,
        } => {
            let resource = cli_lock_resource(&resource);
            let lock = kern_coordination::renew_lock(
                &store,
                &config.coordination,
                &session,
                &resource,
                ttl,
            )?;
            if json {
                util::print_json(&lock)?;
            } else {
                println!("Renewed lock {} until {}", lock.resource, lock.expires_at);
            }
        }
        LocksCommand::Expire => {
            let expired = kern_coordination::expire_locks(&store)?;
            if json {
                util::print_json(&json!({ "expired": expired }))?;
            } else {
                println!("Expired {expired} lock(s).");
            }
        }
    }
    Ok(0)
}

// ---------------------------------------------------------------------------
// Audit, usage, failures, messages
// ---------------------------------------------------------------------------

fn parse_audit_outcome(value: Option<&str>) -> Result<Option<AuditOutcome>> {
    match value {
        Some(text) => Ok(Some(text.parse::<AuditOutcome>()?)),
        None => Ok(None),
    }
}

fn cmd_audit(json: bool, dir: Option<&Path>, command: AuditCommand) -> Result<i32> {
    let project = util::discover_project(dir)?;
    let store = util::open_store(&project)?;
    match command {
        AuditCommand::List {
            limit,
            outcome,
            action,
            subject,
            since,
        } => {
            let filter = kern_storage::AuditFilter {
                outcome: parse_audit_outcome(outcome.as_deref())?,
                action,
                subject,
                since,
                limit,
            };
            let records = store.list_audit(&filter)?;
            if json {
                util::print_json(&records)?;
            } else if records.is_empty() {
                println!("No audit records matched.");
            } else {
                let rows: Vec<Vec<String>> = records
                    .iter()
                    .map(|record| {
                        vec![
                            record.id.to_string(),
                            record.ts.clone(),
                            record.outcome.to_string(),
                            record.action.clone(),
                            record.actor.clone().unwrap_or_else(|| "-".into()),
                            record.subject.clone().unwrap_or_else(|| "-".into()),
                            record.policy_rule.clone().unwrap_or_default(),
                        ]
                    })
                    .collect();
                util::print_table(
                    &[
                        "ID", "TIME", "OUTCOME", "ACTION", "ACTOR", "SUBJECT", "RULE",
                    ],
                    &rows,
                );
            }
        }
        AuditCommand::Prune => {
            let config = load_project_config(&project)?;
            let report = kern_audit::prune_by_retention(&store, &config.retention)?;
            if json {
                util::print_json(&report)?;
            } else {
                println!(
                    "Pruned {} audit record(s), {} usage event(s), {} ended session(s).",
                    report.audit_deleted, report.usage_deleted, report.sessions_deleted
                );
            }
        }
        AuditCommand::Export {
            limit,
            outcome,
            action,
            since,
            output,
            force,
        } => {
            let filter = kern_storage::AuditFilter {
                outcome: parse_audit_outcome(outcome.as_deref())?,
                action,
                subject: None,
                since,
                limit,
            };
            let jsonl = kern_audit::export_jsonl(&store, &filter)?;
            match output {
                Some(path) => {
                    if path.exists() && !force {
                        return Err(KernError::InvalidInput(format!(
                            "refusing to overwrite {}; pass --force to replace it",
                            path.display()
                        )));
                    }
                    fs::write(&path, &jsonl)?;
                    let records = jsonl.lines().count();
                    if json {
                        util::print_json(&json!({
                            "output": path.to_string_lossy(),
                            "records": records,
                            "bytes": jsonl.len()
                        }))?;
                    } else {
                        println!("Wrote {records} audit record(s) to {}", path.display());
                    }
                }
                None => {
                    print!("{jsonl}");
                }
            }
        }
    }
    Ok(0)
}

fn cmd_usage(json: bool, dir: Option<&Path>, command: UsageCommand) -> Result<i32> {
    let project = util::discover_project(dir)?;
    let store = util::open_store(&project)?;
    match command {
        UsageCommand::Summary { since } => {
            let summary = store.usage_summary(since.as_deref())?;
            if json {
                util::print_json(&summary)?;
            } else {
                println!(
                    "Usage summary{}:",
                    since
                        .as_deref()
                        .map(|s| format!(" since {s}"))
                        .unwrap_or_default()
                );
                println!("  Events:                     {}", summary.events);
                println!(
                    "  Measured tokens:            {} (reported through harness integrations or `kern usage record`; never estimated)",
                    summary.measured_tokens
                );
                println!(
                    "  Estimated tokens saved:     {} (estimate only, net of Kern framing overhead per event)",
                    summary.estimated_tokens_saved
                );
                println!("  Bytes returned:             {}", summary.bytes_returned);
                println!(
                    "  Kern overhead bytes:      {} (reported separately; not deducted twice)",
                    summary.overhead_bytes
                );
                println!(
                    "  Net estimated tokens saved: {} (sum of per-event net estimates)",
                    summary.net_estimated_tokens_saved
                );
                println!("Estimates are not measurements. Kern does not claim subscription quota improvements.");
            }
        }
        UsageCommand::Record {
            operation,
            session,
            input_tokens,
            output_tokens,
            measured_tokens,
            source,
            details,
        } => {
            let redactor = util::cli_redactor()?;
            let operation = redactor.redact(operation.trim()).text;
            let mut details_map = match details {
                Some(raw) => {
                    let value: Value = serde_json::from_str(&raw).map_err(|err| {
                        KernError::InvalidInput(format!("--details must be valid JSON: {err}"))
                    })?;
                    value
                        .as_object()
                        .ok_or_else(|| {
                            KernError::InvalidInput(
                                "--details must be a JSON object (for example '{}')".into(),
                            )
                        })?
                        .clone()
                }
                None => serde_json::Map::new(),
            };
            if let Some(source_text) = source.as_deref() {
                details_map.insert(
                    "source".into(),
                    json!(redactor.redact(source_text.trim()).text),
                );
            }
            details_map.insert("reported_by".into(), json!("cli"));
            if let Some(tokens) = input_tokens {
                details_map.insert("input_tokens".into(), json!(tokens));
            }
            if let Some(tokens) = output_tokens {
                details_map.insert("output_tokens".into(), json!(tokens));
            }
            let event = store.record_measured_usage(
                session.as_deref(),
                &operation,
                input_tokens,
                output_tokens,
                measured_tokens,
                Value::Object(details_map),
            )?;
            let audit_details = redactor.redact_json(&json!({
                "event_id": event.id,
                "operation": event.operation,
                "measured_tokens": event.measured_tokens,
                "input_tokens": input_tokens,
                "output_tokens": output_tokens,
                "source": source,
            }));
            util::audit(
                &store,
                session.as_deref().or(Some("user")),
                "usage.record",
                Some(&event.operation),
                AuditOutcome::Info,
                audit_details,
                None,
            )?;
            if json {
                util::print_json(&event)?;
            } else {
                println!(
                    "Recorded usage event #{}: {} measured token(s) for {} (session: {})",
                    event.id,
                    event.measured_tokens.unwrap_or(0),
                    event.operation,
                    event.session_id.as_deref().unwrap_or("-")
                );
            }
        }
        UsageCommand::List { limit, since } => {
            let events = store.list_usage(since.as_deref(), limit)?;
            if json {
                util::print_json(&events)?;
            } else if events.is_empty() {
                println!("No usage events recorded.");
            } else {
                let rows: Vec<Vec<String>> = events
                    .iter()
                    .map(|event| {
                        vec![
                            event.id.to_string(),
                            event.ts.clone(),
                            event.operation.clone(),
                            event.session_id.clone().unwrap_or_else(|| "-".into()),
                            event
                                .measured_tokens
                                .map(|v| v.to_string())
                                .unwrap_or_else(|| "-".into()),
                            event
                                .estimated_tokens_saved
                                .map(|v| v.to_string())
                                .unwrap_or_else(|| "-".into()),
                            event.bytes_returned.to_string(),
                            event.overhead_bytes.to_string(),
                        ]
                    })
                    .collect();
                util::print_table(
                    &[
                        "ID",
                        "TIME",
                        "OPERATION",
                        "SESSION",
                        "MEASURED",
                        "EST. SAVED",
                        "BYTES",
                        "OVERHEAD",
                    ],
                    &rows,
                );
            }
        }
    }
    Ok(0)
}

fn cmd_failures(json: bool, dir: Option<&Path>, command: FailuresCommand) -> Result<i32> {
    let project = util::discover_project(dir)?;
    let store = util::open_store(&project)?;
    match command {
        FailuresCommand::List { all, limit } => {
            let failures = store.list_failures(all, limit)?;
            if json {
                util::print_json(&failures)?;
            } else if failures.is_empty() {
                println!("No failures recorded.");
            } else {
                for failure in &failures {
                    println!(
                        "{} x{} {} — {}",
                        failure.signature,
                        failure.count,
                        if failure.resolved { "(resolved)" } else { "" },
                        util::truncate(&failure.command, 80)
                    );
                    if let Some(sample) = &failure.sample_output {
                        println!("    {}", util::truncate(sample, 160));
                    }
                    println!(
                        "    first: {}  last: {}  session: {}",
                        failure.first_seen,
                        failure.last_seen,
                        failure.last_session.as_deref().unwrap_or("-")
                    );
                }
            }
        }
        FailuresCommand::Resolve { signature } => {
            let resolved = store.resolve_failure(&signature)?;
            util::audit(
                &store,
                Some("user"),
                "failure.resolve",
                Some(&signature),
                AuditOutcome::Info,
                json!({ "resolved": resolved }),
                None,
            )?;
            if json {
                util::print_json(&json!({ "signature": signature, "resolved": resolved }))?;
            } else if resolved {
                println!("Marked failure {signature} resolved.");
            } else {
                println!("Failure {signature} was already resolved.");
            }
        }
    }
    Ok(0)
}

fn cmd_messages(json: bool, dir: Option<&Path>, command: MessagesCommand) -> Result<i32> {
    let project = util::discover_project(dir)?;
    let store = util::open_store(&project)?;
    let redactor = util::cli_redactor()?;
    match command {
        MessagesCommand::Send {
            from,
            to,
            task,
            kind,
            body,
        } => {
            let kind = kind.parse::<MessageKind>()?;
            let body = redactor.redact(&body).text;
            let message = kern_coordination::send_message(
                &store,
                &from,
                to.as_deref(),
                task.as_deref(),
                kind,
                &body,
            )?;
            if json {
                util::print_json(&message)?;
            } else {
                println!(
                    "Sent message {} ({}) from {} to {}",
                    message.id,
                    message.kind,
                    message.from_session,
                    message.to_session.as_deref().unwrap_or("all sessions")
                );
            }
        }
        MessagesCommand::Inbox {
            session,
            all,
            limit,
        } => {
            if store.get_session(&session)?.is_none() {
                return Err(KernError::NotFound(format!("session `{session}`")));
            }
            let messages = store.list_messages(Some(&session), !all, limit)?;
            if json {
                util::print_json(&json!({ "session": session, "messages": messages }))?;
            } else if messages.is_empty() {
                println!("No messages for session {session}.");
            } else {
                let rows: Vec<Vec<String>> = messages
                    .iter()
                    .map(|message| {
                        vec![
                            message.id.clone(),
                            message.created_at.clone(),
                            message.kind.to_string(),
                            message.from_session.clone(),
                            message.to_session.clone().unwrap_or_else(|| "*".into()),
                            if message.read_at.is_some() {
                                "read".into()
                            } else {
                                "unread".into()
                            },
                            message.body.clone(),
                        ]
                    })
                    .collect();
                util::print_table(
                    &["ID", "TIME", "KIND", "FROM", "TO", "STATE", "BODY"],
                    &rows,
                );
            }
        }
        MessagesCommand::Read {
            session,
            message_id,
        } => {
            let marked = kern_coordination::mark_read(&store, &message_id, &session)?;
            if json {
                util::print_json(&json!({ "message_id": message_id, "marked_read": marked }))?;
            } else if marked {
                println!("Marked message {message_id} read.");
            } else {
                println!("Message {message_id} was already read.");
            }
        }
    }
    Ok(0)
}

// ---------------------------------------------------------------------------
// Checkpoints and restore
// ---------------------------------------------------------------------------

fn cmd_checkpoint(json: bool, dir: Option<&Path>, command: CheckpointCommand) -> Result<i32> {
    let project = util::discover_project(dir)?;
    let store = util::open_store(&project)?;
    match command {
        CheckpointCommand::Create { label } => {
            let options = kern_project::CheckpointCreateOptions { label };
            let manifest = kern_project::create_checkpoint(&project, &store, &options)?;
            util::audit(
                &store,
                Some("user"),
                "checkpoint.create",
                Some(&manifest.id),
                AuditOutcome::Info,
                json!({ "file_count": manifest.files.len(), "total_bytes": manifest.total_bytes }),
                None,
            )?;
            if json {
                util::print_json(&manifest)?;
            } else {
                println!(
                    "Created checkpoint {} ({} files, {} bytes){}",
                    manifest.id,
                    manifest.files.len(),
                    manifest.total_bytes,
                    manifest
                        .label
                        .as_deref()
                        .map(|l| format!(" — {l}"))
                        .unwrap_or_default()
                );
            }
        }
        CheckpointCommand::List => {
            let checkpoints = kern_project::list_checkpoints(&project)?;
            if json {
                util::print_json(&checkpoints)?;
            } else if checkpoints.is_empty() {
                println!("No checkpoints created yet.");
            } else {
                let rows: Vec<Vec<String>> = checkpoints
                    .iter()
                    .map(|c| {
                        vec![
                            c.id.clone(),
                            c.created_at.clone(),
                            c.label.clone().unwrap_or_default(),
                            c.file_count.to_string(),
                            c.total_bytes.to_string(),
                        ]
                    })
                    .collect();
                util::print_table(&["ID", "CREATED", "LABEL", "FILES", "BYTES"], &rows);
            }
        }
        CheckpointCommand::Show { id } => {
            let manifest = kern_project::load_checkpoint(&project, &id)?;
            if json {
                util::print_json(&manifest)?;
            } else {
                println!(
                    "Checkpoint {} — {} ({} files, {} bytes){}",
                    manifest.id,
                    manifest.created_at,
                    manifest.files.len(),
                    manifest.total_bytes,
                    manifest
                        .label
                        .as_deref()
                        .map(|l| format!(" — {l}"))
                        .unwrap_or_default()
                );
                let rows: Vec<Vec<String>> = manifest
                    .files
                    .iter()
                    .map(|file| {
                        vec![
                            file.path.clone(),
                            file.size.to_string(),
                            file.sha256.clone(),
                        ]
                    })
                    .collect();
                util::print_table(&["PATH", "SIZE", "SHA256"], &rows);
            }
        }
    }
    Ok(0)
}

fn cmd_restore(json: bool, dir: Option<&Path>, args: RestoreArgs) -> Result<i32> {
    let project = util::discover_project(dir)?;
    let preview = kern_project::preview_restore(&project, &args.checkpoint_id)?;
    if !args.yes {
        if json {
            util::print_json(&preview)?;
        } else {
            println!(
                "Restore preview for checkpoint {} ({}): {} create, {} overwrite, {} unchanged",
                preview.checkpoint_id,
                preview.created_at,
                preview.create_count,
                preview.overwrite_count,
                preview.unchanged_count
            );
            for entry in &preview.entries {
                if entry.action != kern_project::RestoreAction::Unchanged {
                    let action = match entry.action {
                        kern_project::RestoreAction::Create => "create",
                        kern_project::RestoreAction::Overwrite => "overwrite",
                        kern_project::RestoreAction::Unchanged => "unchanged",
                    };
                    println!("  {action:<9} {}", entry.path);
                }
            }
            if !preview.missing_snapshot_files.is_empty() {
                println!("Missing snapshot blobs (restore will be refused):");
                for path in &preview.missing_snapshot_files {
                    println!("  - {path}");
                }
            }
            println!("Preview only. Re-run with --yes to apply. Files not in the snapshot are never deleted.");
        }
        return Ok(0);
    }
    if !preview.missing_snapshot_files.is_empty() {
        return Err(KernError::Conflict(format!(
            "checkpoint {} is missing {} snapshot blob(s); restore refused",
            preview.checkpoint_id,
            preview.missing_snapshot_files.len()
        )));
    }
    let result = kern_project::apply_restore(&project, &args.checkpoint_id, &preview)?;
    let store = util::open_store(&project)?;
    util::audit(
        &store,
        Some("user"),
        "checkpoint.restore",
        Some(&preview.checkpoint_id),
        AuditOutcome::Info,
        json!({
            "created": result.restored_created,
            "overwritten": result.restored_overwritten,
            "skipped_unchanged": result.skipped_unchanged,
            "bytes_written": result.bytes_written
        }),
        None,
    )?;
    if json {
        util::print_json(&json!({ "preview": preview, "result": result }))?;
    } else {
        println!(
            "Restored checkpoint {}: {} created, {} overwritten, {} unchanged ({} bytes written)",
            preview.checkpoint_id,
            result.restored_created,
            result.restored_overwritten,
            result.skipped_unchanged,
            result.bytes_written
        );
    }
    Ok(0)
}

// ---------------------------------------------------------------------------
// Plugins
// ---------------------------------------------------------------------------

#[derive(serde::Serialize)]
struct PluginView {
    directory: String,
    manifest_path: String,
    id: Option<String>,
    name: Option<String>,
    version: Option<String>,
    permissions: Vec<String>,
    hooks: Vec<String>,
    trust: Option<kern_sdk::PluginTrust>,
    valid: bool,
    error: Option<String>,
}

fn collect_plugins(project: &ProjectPaths, global: &GlobalConfig) -> Vec<PluginView> {
    let discovered = kern_sdk::discover_plugins(&project.plugins_dir);
    discovered
        .into_iter()
        .map(|plugin| {
            let (trust, permissions, hooks, name, version) = match &plugin.manifest {
                Some(manifest) => (
                    Some(kern_sdk::evaluate_trust(&global.plugins, manifest)),
                    manifest.permissions.iter().map(|p| p.to_string()).collect(),
                    manifest.hooks.clone(),
                    Some(manifest.name.clone()),
                    Some(manifest.version.clone()),
                ),
                None => (None, Vec::new(), Vec::new(), None, None),
            };
            PluginView {
                directory: plugin.directory.to_string_lossy().to_string(),
                manifest_path: plugin.manifest_path.to_string_lossy().to_string(),
                id: plugin.id.clone(),
                name,
                version,
                permissions,
                hooks,
                trust,
                valid: plugin.manifest.is_some(),
                error: plugin.error,
            }
        })
        .collect()
}

fn cmd_plugins(json: bool, dir: Option<&Path>, command: PluginsCommand) -> Result<i32> {
    let project = util::discover_project(dir)?;
    let kerns = util::kerns()?;
    let global = util::load_global(&kerns)?;
    let plugins = collect_plugins(&project, &global);
    let invalid = plugins.iter().filter(|p| !p.valid).count();
    match command {
        PluginsCommand::List => {
            if json {
                util::print_json(
                    &json!({ "directory": project.plugins_dir.to_string_lossy(), "plugins": plugins }),
                )?;
            } else if plugins.is_empty() {
                println!("No plugins found in {}.", project.plugins_dir.display());
            } else {
                let rows: Vec<Vec<String>> = plugins
                    .iter()
                    .map(|plugin| {
                        vec![
                            plugin.directory.clone(),
                            plugin.id.clone().unwrap_or_else(|| "-".into()),
                            plugin.version.clone().unwrap_or_else(|| "-".into()),
                            plugin
                                .trust
                                .map(|t| t.as_str().to_string())
                                .unwrap_or_else(|| "invalid".into()),
                            plugin.error.clone().unwrap_or_default(),
                        ]
                    })
                    .collect();
                util::print_table(&["DIRECTORY", "ID", "VERSION", "TRUST", "ERROR"], &rows);
                println!();
                println!("Phase 1 validates plugin manifests only; no plugin code is executed.");
            }
        }
        PluginsCommand::Validate => {
            if json {
                util::print_json(&json!({
                    "valid": plugins.len() - invalid,
                    "invalid": invalid,
                    "plugins": plugins
                }))?;
            } else {
                for plugin in &plugins {
                    if plugin.valid {
                        println!("[ok]    {}", plugin.manifest_path);
                    } else {
                        println!(
                            "[invalid] {}: {}",
                            plugin.manifest_path,
                            plugin.error.as_deref().unwrap_or("unknown error")
                        );
                    }
                }
                println!(
                    "{} valid, {} invalid plugin manifest(s).",
                    plugins.len() - invalid,
                    invalid
                );
            }
            if invalid > 0 {
                return Ok(1);
            }
        }
    }
    Ok(0)
}

// ---------------------------------------------------------------------------
// Integration (Claude Code)
// ---------------------------------------------------------------------------

fn cmd_integrate(json: bool, dir: Option<&Path>, args: IntegrateArgs) -> Result<i32> {
    if args.adapter != "claude-code" {
        return Err(KernError::Unsupported(format!(
            "integration for `{}` is not implemented; available integrations: claude-code",
            args.adapter
        )));
    }
    let project = util::discover_project(dir)?;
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
    let mcp_path = project.root.join(".mcp.json");
    let hooks_path = project.root.join(".claude/settings.json");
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
            let already = target.iter().any(|group| {
                group
                    .get("hooks")
                    .and_then(Value::as_array)
                    .map(|handlers| {
                        handlers.iter().any(|handler| {
                            handler
                                .get("command")
                                .and_then(Value::as_str)
                                .map(kern_adapter_claude_code::command_invokes_kern_hook)
                                .unwrap_or(false)
                        })
                    })
                    .unwrap_or(false)
            });
            if already {
                actions.push(format!(
                    ".claude/settings.json: kept existing {event} Kern hook"
                ));
                continue;
            }
            if let Some(groups) = groups.as_array() {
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
) -> Result<&'a mut serde_json::Map<String, Value>> {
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
    object: &'a mut serde_json::Map<String, Value>,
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
