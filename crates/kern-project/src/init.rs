//! Project initialization, incremental refresh and knowledge rebuild.
//!
//! `initialize_project` creates only files under `.kern/` (plus the machine
//! registry entry) and never modifies application source files.
//!
//! Refresh semantics:
//! - new files are indexed and their derived facts inserted;
//! - changed files have all previously derived knowledge for their path
//!   (including unreadable-manifest gaps) removed and re-derived;
//! - removed files keep their derived knowledge, marked `stale`, so gaps stay
//!   visible;
//! - unchanged files are not rewritten unless a full rebuild is requested;
//! - global derived entries (identity, Git baseline, language summary, layout,
//!   gaps, and other evidence from the whole file set) are rebuilt
//!   idempotently on every refresh: previously derived global entries are
//!   deleted and regenerated so they never accumulate duplicates.

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::json;

use kern_core::config::{write_kern_gitignore, GlobalConfig, ProjectConfig, CONFIG_HEADER};
use kern_core::ids::{new_id, now_rfc3339, timestamp_after_seconds};
use kern_core::models::{FileToIndex, KnowledgeEntry, NewAudit, NewKnowledge};
use kern_core::paths::{KernPaths, ProjectPaths};
use kern_core::provenance::{KnowledgeKind, Provenance};
use kern_core::registry::Registry;
use kern_core::{KernError, Result, VERSION};
use kern_storage::{KnowledgeFilter, Store, Symbol};

use crate::export;
use crate::gitinfo::{read_git_summary, GitSummary};
use crate::reconstruction::{derive_file_knowledge_with, derive_global_knowledge_with, GLOBAL_TAG};
use crate::scan::{diff_files, scan_project_incremental, ScanOutput};
use crate::symbols::extract_symbols;
use kern_security::Redactor;

/// Options for [`initialize_project`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct InitOptions {
    /// Display name. Defaults to the project root directory name.
    pub name: Option<String>,
    /// Optional project description stored in `.kern/config.toml`.
    pub description: Option<String>,
    /// Create project structure, config and exports without scanning files.
    pub no_index: bool,
}

/// Result of [`initialize_project`] and [`adopt_project`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InitReport {
    pub project_id: String,
    pub name: String,
    pub root: PathBuf,
    pub config_path: PathBuf,
    pub db_path: PathBuf,
    pub files_indexed: usize,
    pub files_skipped: usize,
    pub knowledge_created: usize,
    pub unknown_gaps: usize,
    pub git: Option<GitSummary>,
    pub exports: Vec<String>,
    /// True when an existing committed `.kern/config.toml` was adopted
    /// instead of creating a fresh project configuration.
    pub adopted: bool,
}

/// Result of [`refresh_project`] and [`rebuild_knowledge`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RefreshReport {
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
    pub unchanged: usize,
    pub files_skipped: usize,
    pub files_indexed_total: usize,
    pub knowledge_created: usize,
    pub stale_entries_marked: usize,
    pub exports: Vec<String>,
    /// True when every change found by the scan was committed. A budgeted
    /// refresh that ran out of time before finishing returns `false` so the
    /// next call can continue from the committed batches.
    pub complete: bool,
}

struct RefreshOutcome {
    report: RefreshReport,
    unknown_gaps: usize,
}

/// Initialize Kern in an existing project directory.
///
/// Creates `.kern/` layout, `.kern/.gitignore`, `.kern/config.toml`, the
/// SQLite store, initial indexed knowledge and exports, then registers the
/// project in `kerns.registry()`. Existing application files are never
/// modified. When `.kern` already exists with a valid `config.toml` but the
/// database is missing (for example a fresh clone of a repository that
/// commits `.kern/config.toml`), the existing project is adopted via
/// [`adopt_project`] instead of failing. An existing database still fails
/// with [`KernError::AlreadyInitialized`], so an installed project is never
/// overwritten.
///
/// If registering in the machine registry fails after the project itself was
/// initialized, the error is returned while the initialized project remains
/// intact on disk (the registry is only a convenience index).
pub fn initialize_project(
    project: &ProjectPaths,
    kerns: &KernPaths,
    global: &GlobalConfig,
    options: &InitOptions,
) -> Result<InitReport> {
    if project.kern_dir.exists() {
        if project.db.exists() {
            return Err(KernError::AlreadyInitialized(project.root.clone()));
        }
        if project.config.is_file() {
            return adopt_project(project, kerns, global, options);
        }
        return Err(KernError::AlreadyInitialized(project.root.clone()));
    }
    if !project.root.is_dir() {
        return Err(KernError::ProjectNotFound(project.root.clone()));
    }
    global.validate()?;
    let redactor =
        Redactor::from_settings(global.redaction.enabled, &global.redaction.extra_patterns)?;

    let name = options
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .or_else(|| {
            project
                .root
                .file_name()
                .map(|name| name.to_string_lossy().trim().to_string())
                .filter(|name| !name.is_empty())
        })
        .unwrap_or_else(|| "project".to_string());
    let description = options
        .description
        .as_deref()
        .map(str::trim)
        .unwrap_or_default()
        .to_string();

    let mut config = ProjectConfig::default();
    config.project.name = name.clone();
    config.project.description = description;
    config.validate()?;
    let config_text = format!("{CONFIG_HEADER}{}", toml::to_string_pretty(&config)?);

    for dir in [
        &project.kern_dir,
        &project.state_dir,
        &project.exports_dir,
        &project.checkpoints_dir,
        &project.plugins_dir,
    ] {
        fs::create_dir_all(dir)?;
    }
    write_kern_gitignore(project)?;
    fs::write(&project.config, config_text)?;

    let mut store = Store::open(&project.db)?;
    let project_id = new_id("prj");
    let created_at = now_rfc3339();
    store.set_meta("project_id", &project_id)?;
    store.set_meta("project_name", &name)?;
    store.set_meta("created_at", &created_at)?;
    store.set_meta("kern_version", VERSION)?;
    store.set_meta("schema_version", &kern_storage::SCHEMA_VERSION.to_string())?;

    let (files_indexed, files_skipped, knowledge_created, unknown_gaps, exports) = if options
        .no_index
    {
        let exports = export::export_markdown_with_redactor(project, &store, &config, &redactor)?;
        (0, 0, 0, 0, exports)
    } else {
        let outcome = refresh_inner(project, &config, &mut store, false, None, &redactor)?;
        (
            outcome.report.files_indexed_total,
            outcome.report.files_skipped,
            outcome.report.knowledge_created,
            outcome.unknown_gaps,
            outcome.report.exports,
        )
    };

    store.append_audit(&NewAudit::info(
        "project.init",
        json!({
            "project_id": project_id,
            "name": name,
            "files_indexed": files_indexed,
            "knowledge_created": knowledge_created,
            "unknown_gaps": unknown_gaps,
            "no_index": options.no_index,
        }),
    ))?;

    Registry::register_project_in_home(
        kerns,
        &project_id,
        &name,
        &project.root,
        Some(&created_at),
    )?;

    let git = read_git_summary(&project.root).ok().flatten();
    store.close()?;

    Ok(InitReport {
        project_id,
        name,
        root: project.root.clone(),
        config_path: project.config.clone(),
        db_path: project.db.clone(),
        files_indexed,
        files_skipped,
        knowledge_created,
        unknown_gaps,
        git,
        exports,
        adopted: false,
    })
}

/// Adopt an existing `.kern/config.toml` when operational state is missing.
///
/// This is the recovery path for a fresh clone of a repository that commits
/// `.kern/config.toml`: the configuration bytes are preserved exactly, while
/// missing directories, `.kern/.gitignore`, the SQLite database, indexed
/// knowledge, exports and the machine registry entry are created. Fails
/// without writing anything when the database already exists or when
/// `config.toml` is missing or invalid.
pub fn adopt_project(
    project: &ProjectPaths,
    kerns: &KernPaths,
    global: &GlobalConfig,
    options: &InitOptions,
) -> Result<InitReport> {
    if project.db.exists() {
        return Err(KernError::AlreadyInitialized(project.root.clone()));
    }
    if !project.root.is_dir() {
        return Err(KernError::ProjectNotFound(project.root.clone()));
    }
    if !project.kern_dir.is_dir() {
        return Err(KernError::NotInitialized(project.root.clone()));
    }
    if !project.config.is_file() {
        return Err(KernError::Config(format!(
            "cannot adopt project at {}: {} is missing",
            project.root.display(),
            project.config.display()
        )));
    }
    let config = ProjectConfig::load(&project.config).map_err(|err| {
        KernError::Config(format!(
            "cannot adopt project: invalid or unreadable {}: {err}",
            project.config.display()
        ))
    })?;
    global.validate()?;
    let redactor =
        Redactor::from_settings(global.redaction.enabled, &global.redaction.extra_patterns)?;
    let name = config.effective_name(&project.root);

    for dir in [
        &project.state_dir,
        &project.exports_dir,
        &project.checkpoints_dir,
        &project.plugins_dir,
    ] {
        fs::create_dir_all(dir)?;
    }
    if !project.kern_dir.join(".gitignore").exists() {
        write_kern_gitignore(project)?;
    }

    let mut store = Store::open(&project.db)?;
    let project_id = new_id("prj");
    let created_at = now_rfc3339();
    store.set_meta("project_id", &project_id)?;
    store.set_meta("project_name", &name)?;
    store.set_meta("created_at", &created_at)?;
    store.set_meta("kern_version", VERSION)?;
    store.set_meta("schema_version", &kern_storage::SCHEMA_VERSION.to_string())?;

    let (files_indexed, files_skipped, knowledge_created, unknown_gaps, exports) = if options
        .no_index
    {
        let exports = export::export_markdown_with_redactor(project, &store, &config, &redactor)?;
        (0, 0, 0, 0, exports)
    } else {
        let outcome = refresh_inner(project, &config, &mut store, false, None, &redactor)?;
        (
            outcome.report.files_indexed_total,
            outcome.report.files_skipped,
            outcome.report.knowledge_created,
            outcome.unknown_gaps,
            outcome.report.exports,
        )
    };

    store.append_audit(&NewAudit::info(
        "project.adopt",
        json!({
            "project_id": project_id,
            "name": name,
            "files_indexed": files_indexed,
            "knowledge_created": knowledge_created,
            "unknown_gaps": unknown_gaps,
            "no_index": options.no_index,
        }),
    ))?;

    Registry::register_project_in_home(
        kerns,
        &project_id,
        &name,
        &project.root,
        Some(&created_at),
    )?;

    let git = read_git_summary(&project.root).ok().flatten();
    store.close()?;

    Ok(InitReport {
        project_id,
        name,
        root: project.root.clone(),
        config_path: project.config.clone(),
        db_path: project.db.clone(),
        files_indexed,
        files_skipped,
        knowledge_created,
        unknown_gaps,
        git,
        exports,
        adopted: true,
    })
}

/// Incrementally refresh the project index, derived knowledge and exports.
///
/// File-derived knowledge is updated only for new/changed files (removed files
/// are marked stale); global derived knowledge is rebuilt idempotently. An
/// audit record with the counts is appended as `project.refresh`.
pub fn refresh_project(
    project: &ProjectPaths,
    config: &ProjectConfig,
    store: &mut Store,
) -> Result<RefreshReport> {
    refresh_project_with_redactor(project, config, store, &Redactor::new())
}

/// Incrementally refresh using a caller-supplied redactor (for example one
/// configured with machine-level extra secret patterns).
pub fn refresh_project_with_redactor(
    project: &ProjectPaths,
    config: &ProjectConfig,
    store: &mut Store,
    redactor: &Redactor,
) -> Result<RefreshReport> {
    Ok(refresh_inner(
        project,
        config,
        store,
        false,
        Some("project.refresh"),
        redactor,
    )?
    .report)
}

/// Re-derive all file-level and global knowledge from the current project
/// state, then refresh exports.
///
/// Equivalent to a content-unchanged refresh with full knowledge regeneration.
pub fn rebuild_knowledge(
    project: &ProjectPaths,
    config: &ProjectConfig,
    store: &mut Store,
) -> Result<RefreshReport> {
    rebuild_knowledge_with_redactor(project, config, store, &Redactor::new())
}

/// Re-derive all knowledge using a caller-supplied redactor.
pub fn rebuild_knowledge_with_redactor(
    project: &ProjectPaths,
    config: &ProjectConfig,
    store: &mut Store,
    redactor: &Redactor,
) -> Result<RefreshReport> {
    Ok(refresh_inner(
        project,
        config,
        store,
        true,
        Some("project.rebuild_knowledge"),
        redactor,
    )?
    .report)
}

/// Meta key recording the last successful automatic refresh timestamp.
pub const AUTO_REFRESH_META_KEY: &str = "auto_refresh_at";
/// Meta key recording the symbol-extractor version used for the index.
pub const SYMBOLS_META_KEY: &str = "symbols_version";
/// Current symbol-extractor version. Bump to force a one-time backfill.
pub const SYMBOLS_VERSION: &str = "1";

const AUTO_REFRESH_BUSY_TIMEOUT: Duration = Duration::from_millis(250);
const AUTO_REFRESH_BATCH_FILES: usize = 200;
const SYMBOLS_BACKFILL_META_KEY: &str = "symbols_backfill_cursor";
const AUTO_REFRESH_PROGRESS_META_KEY: &str = "auto_refresh_progress";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct RefreshProgress {
    added: usize,
    updated: usize,
    knowledge_created: usize,
    unknown_gaps: usize,
}

/// Refresh automatically when automation is enabled and either `force` is true
/// (session lifecycle boundaries) or the configured interval has elapsed.
///
/// Returns `Ok(None)` when automation is disabled or the refresh is throttled.
/// A successful refresh records [`AUTO_REFRESH_META_KEY`] and runs through the
/// same transactional incremental refresh and redacted export path as manual
/// `kern index`, so automatic and manual behavior cannot diverge.
pub fn auto_refresh_project(
    project: &ProjectPaths,
    config: &ProjectConfig,
    store: &mut Store,
    redactor: &Redactor,
    force: bool,
) -> Result<Option<RefreshReport>> {
    if auto_refresh_throttled(store, config, force)? {
        return Ok(None);
    }
    let result = store.with_busy_timeout(AUTO_REFRESH_BUSY_TIMEOUT, |store| {
        // Probe the write lock first so a busy database fails fast instead of
        // spending seconds scanning before the first insert.
        store.with_immediate_transaction(|_| Ok(()))?;
        refresh_project_with_redactor(project, config, store, redactor)
    });
    match result {
        Ok(report) => {
            store.set_meta(AUTO_REFRESH_META_KEY, &now_rfc3339())?;
            Ok(Some(report))
        }
        Err(err) if is_busy_error(&err) => Ok(None),
        Err(err) => Err(err),
    }
}

/// Budgeted automatic refresh for hooks.
///
/// Works in committed batches (so a killed hook never rolls back finished
/// work), stops when `budget` is used up, and returns a report with
/// `complete = false` while files remain. The throttle timestamp is only
/// updated by a complete refresh, so the next call continues with the
/// remaining files. A busy write lock gives up after roughly 250 ms with
/// `Ok(None)`.
pub fn auto_refresh_within(
    project: &ProjectPaths,
    config: &ProjectConfig,
    store: &mut Store,
    redactor: &Redactor,
    force: bool,
    budget: Duration,
) -> Result<Option<RefreshReport>> {
    if auto_refresh_throttled(store, config, force)? {
        return Ok(None);
    }
    let result = store.with_busy_timeout(AUTO_REFRESH_BUSY_TIMEOUT, |store| {
        // Probe the write lock before scanning/extracting so a busy lock gives
        // up quickly with Ok(None) instead of waiting the full scan time.
        store.with_immediate_transaction(|_| Ok(()))?;
        refresh_inner_with_budget(
            project,
            config,
            store,
            false,
            Some("project.refresh"),
            redactor,
            Some(budget),
        )
    });
    match result {
        Ok(outcome) => {
            let report = outcome.report;
            if report.complete {
                store.set_meta(AUTO_REFRESH_META_KEY, &now_rfc3339())?;
            }
            Ok(Some(report))
        }
        Err(err) if is_busy_error(&err) => Ok(None),
        Err(err) => Err(err),
    }
}

fn auto_refresh_throttled(store: &Store, config: &ProjectConfig, force: bool) -> Result<bool> {
    if !config.automation.auto_refresh {
        return Ok(true);
    }
    if !force {
        if let Some(last) = store.get_meta(AUTO_REFRESH_META_KEY)? {
            let interval =
                i64::try_from(config.automation.refresh_interval_seconds).unwrap_or(i64::MAX);
            let cutoff = timestamp_after_seconds(-interval);
            if last.as_str() >= cutoff.as_str() {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn is_busy_error(err: &KernError) -> bool {
    match err {
        KernError::Storage(message) => {
            let lower = message.to_ascii_lowercase();
            lower.contains("database is locked")
                || lower.contains("database table is locked")
                || lower.contains("busy")
        }
        _ => false,
    }
}

fn refresh_inner(
    project: &ProjectPaths,
    config: &ProjectConfig,
    store: &mut Store,
    force_knowledge: bool,
    audit_action: Option<&str>,
    redactor: &Redactor,
) -> Result<RefreshOutcome> {
    refresh_inner_with_budget(
        project,
        config,
        store,
        force_knowledge,
        audit_action,
        redactor,
        None,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileActionKind {
    New,
    Changed,
    Rebuild,
}

struct PendingFile<'a> {
    file: &'a crate::scan::ScannedFile,
    kind: FileActionKind,
}

struct PreparedFile {
    index: FileToIndex,
    kind: FileActionKind,
    derived: Vec<NewKnowledge>,
    symbols: Option<Vec<Symbol>>,
}

struct BatchCounts {
    added: usize,
    updated: usize,
    knowledge_created: usize,
    unknown_gaps: usize,
}

#[derive(Debug, Default)]
struct RefreshCounters {
    added: usize,
    updated: usize,
    removed: usize,
    stale_entries_marked: usize,
    knowledge_created: usize,
    unknown_gaps: usize,
}

struct FinalizeCounts {
    removed: usize,
    stale_entries_marked: usize,
    knowledge_created: usize,
    unknown_gaps: usize,
}

fn prepare_file(
    file: &crate::scan::ScannedFile,
    kind: FileActionKind,
    redactor: &Redactor,
    symbols_outdated: bool,
) -> PreparedFile {
    let derived = derive_file_knowledge_with(&file.path, &file.content, redactor);
    let symbols = if symbols_outdated {
        None
    } else {
        Some(extract_symbols(
            &file.path,
            file.language.as_deref(),
            &file.content,
        ))
    };
    PreparedFile {
        index: file.to_file_to_index(),
        kind,
        derived,
        symbols,
    }
}

fn apply_prepared_batch(store: &Store, prepared: &[PreparedFile]) -> Result<BatchCounts> {
    let mut counts = BatchCounts {
        added: 0,
        updated: 0,
        knowledge_created: 0,
        unknown_gaps: 0,
    };
    for item in prepared {
        store.upsert_indexed_file(&item.index)?;
        match item.kind {
            FileActionKind::New => counts.added += 1,
            FileActionKind::Changed => {
                counts.updated += 1;
                store.delete_derived_for_path(&item.index.path)?;
            }
            FileActionKind::Rebuild => {
                store.delete_derived_for_path(&item.index.path)?;
            }
        }
        let (inserted, gaps) = insert_entries(store, &item.derived)?;
        counts.knowledge_created += inserted;
        counts.unknown_gaps += gaps;
        if let Some(symbols) = &item.symbols {
            store.replace_symbols(&item.index.path, symbols)?;
        }
    }
    Ok(counts)
}

#[allow(clippy::too_many_arguments)]
fn finalize_refresh(
    store: &Store,
    project: &ProjectPaths,
    config: &ProjectConfig,
    scan: &ScanOutput,
    removed_paths: &[String],
    now: &str,
    redactor: &Redactor,
    symbols_outdated: bool,
    audit_action: Option<&str>,
    added: usize,
    updated: usize,
    unchanged: usize,
    knowledge_created_before: usize,
) -> Result<FinalizeCounts> {
    // Removed files: keep their derived knowledge as stale so gaps stay visible.
    let mut stale_entries_marked = 0usize;
    for path in removed_paths {
        stale_entries_marked += store.mark_stale_by_source_path(path, now)?;
        store.replace_symbols(path, &[])?;
    }

    if symbols_outdated {
        store.set_meta(SYMBOLS_META_KEY, SYMBOLS_VERSION)?;
        store.delete_meta(SYMBOLS_BACKFILL_META_KEY)?;
    }
    store.delete_meta(AUTO_REFRESH_PROGRESS_META_KEY)?;

    let keep: HashSet<String> = scan.files.iter().map(|file| file.path.clone()).collect();
    let pruned = store.prune_indexed_files(&keep)?;
    let removed = pruned.len();

    // Rebuild global derived entries idempotently.
    clear_global_derived(store)?;
    let global_entries = derive_global_knowledge_with(project, config, &scan.files, redactor);
    let (global_inserted, global_gaps) = insert_entries(store, &global_entries)?;
    let knowledge_created = knowledge_created_before + global_inserted;

    if let Some(action) = audit_action {
        store.append_audit(&NewAudit::info(
            action,
            json!({
                "added": added,
                "updated": updated,
                "removed": removed,
                "unchanged": unchanged,
                "files_indexed": scan.files.len(),
                "files_skipped": scan.skipped,
                "knowledge_created": knowledge_created,
                "stale_entries_marked": stale_entries_marked,
            }),
        ))?;
    }

    Ok(FinalizeCounts {
        removed,
        stale_entries_marked,
        knowledge_created: global_inserted,
        unknown_gaps: global_gaps,
    })
}

fn make_outcome(
    store: &Store,
    scan: &ScanOutput,
    unchanged: usize,
    counters: &RefreshCounters,
    complete: bool,
    exports: Vec<String>,
) -> Result<RefreshOutcome> {
    let report = RefreshReport {
        added: counters.added,
        updated: counters.updated,
        removed: counters.removed,
        unchanged,
        files_skipped: scan.skipped,
        files_indexed_total: store.count_indexed_files()? as usize,
        knowledge_created: counters.knowledge_created,
        stale_entries_marked: counters.stale_entries_marked,
        exports,
        complete,
    };
    Ok(RefreshOutcome {
        report,
        unknown_gaps: counters.unknown_gaps,
    })
}

fn refresh_inner_with_budget(
    project: &ProjectPaths,
    config: &ProjectConfig,
    store: &mut Store,
    force_knowledge: bool,
    audit_action: Option<&str>,
    redactor: &Redactor,
    budget: Option<Duration>,
) -> Result<RefreshOutcome> {
    if !project.is_initialized() {
        return Err(KernError::NotInitialized(project.root.clone()));
    }
    config.validate()?;
    let started = Instant::now();

    let existing = store.list_indexed_files()?;
    let symbols_outdated = store.get_meta(SYMBOLS_META_KEY)?.as_deref() != Some(SYMBOLS_VERSION);
    // Rebuilds and symbol backfills must always read and hash every file; a
    // normal incremental refresh may reuse hashes for unchanged size+mtime.
    let full_scan = force_knowledge || symbols_outdated;
    let scan = scan_project_incremental(
        project,
        config,
        &existing,
        full_scan,
        budget.map(|budget| started + budget / 2),
    )?;
    let diff = diff_files(&scan.files, &existing);
    let unchanged = diff.unchanged_files.len();
    let now = now_rfc3339();

    let mut pending: Vec<PendingFile<'_>> = Vec::new();
    for file in &diff.new_files {
        pending.push(PendingFile {
            file,
            kind: FileActionKind::New,
        });
    }
    for (file, _previous) in &diff.changed_files {
        pending.push(PendingFile {
            file,
            kind: FileActionKind::Changed,
        });
    }
    if force_knowledge {
        for (file, _previous) in &diff.unchanged_files {
            pending.push(PendingFile {
                file,
                kind: FileActionKind::Rebuild,
            });
        }
    }

    let mut counters = RefreshCounters::default();

    match budget {
        None => {
            // Prepare all extraction work outside the write transaction so
            // the lock is held only for the inserts.
            let prepared: Vec<PreparedFile> = pending
                .iter()
                .map(|item| prepare_file(item.file, item.kind, redactor, symbols_outdated))
                .collect();
            let all_symbols: Option<Vec<(String, Vec<Symbol>)>> = if symbols_outdated {
                Some(
                    scan.files
                        .iter()
                        .map(|file| {
                            (
                                file.path.clone(),
                                extract_symbols(
                                    &file.path,
                                    file.language.as_deref(),
                                    &file.content,
                                ),
                            )
                        })
                        .collect(),
                )
            } else {
                None
            };

            let final_counts = store.with_immediate_transaction(|store| {
                let batch = apply_prepared_batch(store, &prepared)?;
                let mut knowledge_created = batch.knowledge_created;
                let mut unknown_gaps = batch.unknown_gaps;

                if let Some(symbols) = &all_symbols {
                    for (path, file_symbols) in symbols {
                        store.replace_symbols(path, file_symbols)?;
                    }
                }
                let final_counts = finalize_refresh(
                    store,
                    project,
                    config,
                    &scan,
                    &diff.removed_paths,
                    &now,
                    redactor,
                    symbols_outdated,
                    audit_action,
                    batch.added,
                    batch.updated,
                    unchanged,
                    knowledge_created,
                )?;
                knowledge_created += final_counts.knowledge_created;
                unknown_gaps += final_counts.unknown_gaps;
                counters.added = batch.added;
                counters.updated = batch.updated;
                counters.knowledge_created = knowledge_created;
                counters.unknown_gaps = unknown_gaps;
                Ok(final_counts)
            })?;
            counters.removed = final_counts.removed;
            counters.stale_entries_marked = final_counts.stale_entries_marked;
        }
        Some(budget) => {
            let can_start = |work_done: bool| {
                budget > Duration::ZERO && (started.elapsed() < budget || !work_done)
            };
            let mut work_done = false;
            let mut progress: RefreshProgress = store
                .get_meta(AUTO_REFRESH_PROGRESS_META_KEY)?
                .map(|raw| serde_json::from_str(&raw))
                .transpose()?
                .unwrap_or_default();

            let mut index = 0usize;
            while index < pending.len() {
                if !can_start(work_done) {
                    return make_outcome(store, &scan, unchanged, &counters, false, Vec::new());
                }
                let end = (index + AUTO_REFRESH_BATCH_FILES).min(pending.len());
                let prepared: Vec<PreparedFile> = pending[index..end]
                    .iter()
                    .map(|item| prepare_file(item.file, item.kind, redactor, symbols_outdated))
                    .collect();
                let (batch, next_progress) = store.with_immediate_transaction(|store| {
                    let batch = apply_prepared_batch(store, &prepared)?;
                    let next = RefreshProgress {
                        added: progress.added + batch.added,
                        updated: progress.updated + batch.updated,
                        knowledge_created: progress.knowledge_created + batch.knowledge_created,
                        unknown_gaps: progress.unknown_gaps + batch.unknown_gaps,
                    };
                    store.set_meta(
                        AUTO_REFRESH_PROGRESS_META_KEY,
                        &serde_json::to_string(&next)?,
                    )?;
                    Ok((batch, next))
                })?;
                progress = next_progress;
                counters.added += batch.added;
                counters.updated += batch.updated;
                counters.knowledge_created += batch.knowledge_created;
                counters.unknown_gaps += batch.unknown_gaps;
                work_done = true;
                index = end;
            }

            // Unread files are neither removed nor covered by the backfill, so
            // nothing below may run on a partial scan.
            if scan.unread > 0 {
                return make_outcome(store, &scan, unchanged, &counters, false, Vec::new());
            }

            if symbols_outdated {
                let cursor = store.get_meta(SYMBOLS_BACKFILL_META_KEY)?;
                let backfill: Vec<&crate::scan::ScannedFile> = scan
                    .files
                    .iter()
                    .filter(|file| {
                        cursor
                            .as_deref()
                            .is_none_or(|last| file.path.as_str() > last)
                    })
                    .collect();
                let mut index = 0usize;
                while index < backfill.len() {
                    if !can_start(work_done) {
                        return make_outcome(store, &scan, unchanged, &counters, false, Vec::new());
                    }
                    let end = (index + AUTO_REFRESH_BATCH_FILES).min(backfill.len());
                    let prepared: Vec<(String, Vec<Symbol>)> = backfill[index..end]
                        .iter()
                        .map(|file| {
                            (
                                file.path.clone(),
                                extract_symbols(
                                    &file.path,
                                    file.language.as_deref(),
                                    &file.content,
                                ),
                            )
                        })
                        .collect();
                    let last_path = prepared
                        .last()
                        .map(|(path, _)| path.clone())
                        .unwrap_or_default();
                    store.with_immediate_transaction(|store| {
                        for (path, symbols) in &prepared {
                            store.replace_symbols(path, symbols)?;
                        }
                        store.set_meta(SYMBOLS_BACKFILL_META_KEY, &last_path)?;
                        Ok(())
                    })?;
                    work_done = true;
                    index = end;
                }
            }

            if !can_start(work_done) {
                return make_outcome(store, &scan, unchanged, &counters, false, Vec::new());
            }
            let previous_added = progress.added.saturating_sub(counters.added);
            let previous_updated = progress.updated.saturating_sub(counters.updated);
            let original_unchanged = unchanged.saturating_sub(previous_added + previous_updated);
            let audit_added = progress.added.max(counters.added);
            let audit_updated = progress.updated.max(counters.updated);
            let audit_knowledge_created =
                progress.knowledge_created.max(counters.knowledge_created);
            let final_counts = store.with_immediate_transaction(|store| {
                finalize_refresh(
                    store,
                    project,
                    config,
                    &scan,
                    &diff.removed_paths,
                    &now,
                    redactor,
                    symbols_outdated,
                    audit_action,
                    audit_added,
                    audit_updated,
                    original_unchanged,
                    audit_knowledge_created,
                )
            })?;
            counters.removed = final_counts.removed;
            counters.stale_entries_marked = final_counts.stale_entries_marked;
            counters.knowledge_created += final_counts.knowledge_created;
            counters.unknown_gaps += final_counts.unknown_gaps;
        }
    }

    // Exports are derived files written atomically after the database commit.
    let exports = export::export_markdown_with_redactor(project, store, config, redactor)?;
    make_outcome(store, &scan, unchanged, &counters, true, exports)
}

fn is_derived_provenance(provenance: Provenance) -> bool {
    matches!(
        provenance,
        Provenance::VerifiedFact | Provenance::Inferred | Provenance::Unknown
    )
}

/// Whether an entry is a rebuildable global derived entry. Derived entries are
/// explicitly marked with [`kern_core::DERIVED_OWNER`]; provenance alone never
/// makes a human- or agent-created entry eligible for deletion.
fn is_global_derived(entry: &KnowledgeEntry) -> bool {
    entry.owner.as_deref() == Some(kern_core::DERIVED_OWNER)
        && !entry.critical
        && is_derived_provenance(entry.provenance)
        && (entry.source_path.is_none() || entry.tags.iter().any(|tag| tag == GLOBAL_TAG))
}

/// Remove all previously derived global entries (explicitly owned by
/// reconstruction, non-critical, provenance in verified_fact/inferred/unknown,
/// plus global-tagged entries such as inferred crate components) so
/// regeneration is idempotent. User- and agent-owned entries always survive.
fn clear_global_derived(store: &Store) -> Result<usize> {
    let entries = store.list_knowledge(&KnowledgeFilter {
        include_stale: true,
        ..KnowledgeFilter::default()
    })?;
    let mut removed = 0usize;
    for entry in entries {
        if is_global_derived(&entry) && store.delete_knowledge(&entry.id)? {
            removed += 1;
        }
    }
    Ok(removed)
}

/// Insert derived entries, marking them with the explicit derived owner so
/// later index runs can replace them without touching user knowledge.
fn insert_entries(store: &Store, entries: &[NewKnowledge]) -> Result<(usize, usize)> {
    let mut inserted = 0usize;
    let mut gaps = 0usize;
    for entry in entries {
        let mut derived = entry.clone();
        derived.owner = Some(kern_core::DERIVED_OWNER.to_string());
        store.insert_knowledge(&derived)?;
        inserted += 1;
        if entry.kind == KnowledgeKind::Unknown {
            gaps += 1;
        }
    }
    Ok((inserted, gaps))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kern_core::config::{GlobalConfig, ProjectConfig};
    use kern_core::ids::sha256_hex;
    use kern_core::models::NewKnowledge;
    use kern_core::provenance::{KnowledgeKind, Provenance};
    use kern_storage::{KnowledgeCounts, KnowledgeFilter};
    use std::path::Path;
    use tempfile::tempdir;

    fn write(root: &Path, rel: &str, contents: &str) {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, contents).unwrap();
    }

    fn fixture_project(root: &Path) {
        write(
            root,
            "README.md",
            "# Demo Project\n\nA sample project used by tests.\n",
        );
        write(
            root,
            "Cargo.toml",
            "[package]\nname = \"demo-app\"\nversion = \"0.3.0\"\nedition = \"2021\"\n\n[dependencies]\nserde = \"1\"\n",
        );
        write(root, "src/main.rs", "fn main() { println!(\"hi\"); }\n");
        write(
            root,
            "src/lib.rs",
            "pub fn add(a: i32, b: i32) -> i32 { a + b }\n",
        );
        write(
            root,
            "tests/basic.rs",
            "#[test]\nfn it_works() { assert_eq!(2 + 2, 4); }\n",
        );
        write(root, ".env", "API_KEY=test-secret-value-123\n");
        write(root, "node_modules/x.js", "console.log('ignored');\n");
    }

    fn snapshot_hashes(root: &Path) -> std::collections::BTreeMap<String, String> {
        [
            "README.md",
            "Cargo.toml",
            "src/main.rs",
            "src/lib.rs",
            "tests/basic.rs",
            ".env",
        ]
        .iter()
        .map(|rel| {
            let bytes = fs::read(root.join(rel)).unwrap();
            ((*rel).to_string(), sha256_hex(&bytes))
        })
        .collect()
    }

    fn all_knowledge(store: &Store) -> Vec<KnowledgeEntry> {
        store
            .list_knowledge(&KnowledgeFilter {
                include_stale: true,
                ..KnowledgeFilter::default()
            })
            .unwrap()
    }

    #[test]
    fn init_without_git_creates_layout_indexes_and_leaves_sources_untouched() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("demo");
        fs::create_dir_all(&root).unwrap();
        fixture_project(&root);
        let before = snapshot_hashes(&root);

        let project = ProjectPaths::new(&root);
        let kerns = KernPaths::with_home(tmp.path().join("kern-home"));
        let global = GlobalConfig::default();
        let options = InitOptions {
            name: Some("Demo".into()),
            description: Some("A demo project".into()),
            no_index: false,
        };

        let report = initialize_project(&project, &kerns, &global, &options).unwrap();
        assert!(report.project_id.starts_with("prj_"));
        assert_eq!(report.name, "Demo");
        assert_eq!(report.root, root);
        assert_eq!(report.config_path, project.config);
        assert_eq!(report.db_path, project.db);
        assert!(report.git.is_none());
        assert_eq!(report.files_indexed, 5);
        assert!(
            report.files_skipped >= 1,
            "sensitive/binary file should be skipped"
        );
        assert!(report.knowledge_created > 0);
        assert!(report.unknown_gaps >= 1, "missing git gap expected");
        assert_eq!(report.exports.len(), 7);
        assert!(report.exports.contains(&"knowledge.json".to_string()));

        // Layout and metadata.
        assert!(project.config.is_file());
        assert!(project.db.is_file());
        assert!(project.kern_dir.join(".gitignore").is_file());
        assert!(project.exports_dir.join("OVERVIEW.md").is_file());
        assert!(project.exports_dir.join("knowledge.json").is_file());
        let config = ProjectConfig::load(&project.config).unwrap();
        assert_eq!(config.project.name, "Demo");
        assert_eq!(config.project.description, "A demo project");
        let config_text = fs::read_to_string(&project.config).unwrap();
        assert!(config_text.starts_with(CONFIG_HEADER));

        // Registry.
        let registry = Registry::load(&kerns.registry()).unwrap();
        assert_eq!(registry.projects.len(), 1);
        assert_eq!(registry.projects[0].id, report.project_id);
        assert_eq!(registry.projects[0].name, "Demo");
        assert!(std::path::Path::new(&registry.projects[0].path).is_dir());

        // Source files are untouched (the .env file only appears in the snapshot,
        // it is never opened by the indexer).
        assert_eq!(before, snapshot_hashes(&root));

        // Store contents.
        let mut store = Store::open(&project.db).unwrap();
        assert_eq!(
            store.get_meta("project_id").unwrap().as_deref(),
            Some(report.project_id.as_str())
        );
        assert_eq!(
            store.get_meta("project_name").unwrap().as_deref(),
            Some("Demo")
        );
        assert!(store.get_meta("created_at").unwrap().is_some());
        assert_eq!(
            store.get_meta("kern_version").unwrap().as_deref(),
            Some(VERSION)
        );

        let files = store.list_indexed_files().unwrap();
        let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "Cargo.toml",
                "README.md",
                "src/lib.rs",
                "src/main.rs",
                "tests/basic.rs"
            ]
        );
        assert!(store.get_indexed_file(".env").unwrap().is_none());
        assert!(store
            .get_indexed_file("node_modules/x.js")
            .unwrap()
            .is_none());

        let entries = all_knowledge(&store);
        assert!(entries
            .iter()
            .any(|e| e.title == "Rust package: demo-app 0.3.0"
                && e.kind == KnowledgeKind::Identity
                && e.provenance == Provenance::VerifiedFact));
        let git_gap = entries
            .iter()
            .find(|e| e.title == "Git history unavailable")
            .expect("git gap");
        assert_eq!(git_gap.provenance, Provenance::Unknown);
        assert_eq!(git_gap.kind, KnowledgeKind::Unknown);
        assert_eq!(git_gap.confidence, 0.0);
        assert!(git_gap.content.contains("does not reconstruct"));
        assert!(entries
            .iter()
            .any(|e| e.title == "Test signals: 1 test files; indicators: rust (1)"));
        assert!(entries
            .iter()
            .any(|e| e.title == "Documentation files present"));
        assert!(entries
            .iter()
            .any(|e| e.title == "Declared Rust dependencies (Cargo.toml)"));
        assert!(!entries
            .iter()
            .any(|e| e.content.contains("test-secret-value-123")));

        // Audit trail.
        let audit = store
            .list_audit(&kern_storage::AuditFilter::default())
            .unwrap();
        assert!(audit
            .iter()
            .any(|a| a.action == "project.init"
                && a.details["project_id"] == report.project_id.as_str()));

        // Second init must fail without touching anything.
        let err = initialize_project(&project, &kerns, &global, &options).unwrap_err();
        assert!(matches!(err, KernError::AlreadyInitialized(_)));

        // Refresh with no changes keeps knowledge totals stable and adds no duplicates.
        let counts_before = store.knowledge_counts().unwrap();
        let report2 = refresh_project(&project, &config, &mut store).unwrap();
        assert_eq!(report2.added, 0);
        assert_eq!(report2.updated, 0);
        assert_eq!(report2.removed, 0);
        assert_eq!(report2.unchanged, 5);
        assert!(report2.knowledge_created > 0, "globals are regenerated");
        let counts_after = store.knowledge_counts().unwrap();
        assert_eq!(counts_after.total, counts_before.total);
        assert_eq!(counts_after.by_kind, counts_before.by_kind);
        let report3 = refresh_project(&project, &config, &mut store).unwrap();
        assert!(
            report3.knowledge_created > 0,
            "globals are regenerated every refresh"
        );
        assert_eq!(store.knowledge_counts().unwrap().total, counts_before.total);
        assert_eq!(report3.unchanged, 5);
        store.close().unwrap();
    }

    #[test]
    fn init_no_index_writes_exports_but_no_files_or_knowledge() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("empty");
        fs::create_dir_all(&root).unwrap();
        write(&root, "README.md", "# Empty\n");
        let project = ProjectPaths::new(&root);
        let kerns = KernPaths::with_home(tmp.path().join("home"));
        let options = InitOptions {
            no_index: true,
            ..InitOptions::default()
        };
        let report =
            initialize_project(&project, &kerns, &GlobalConfig::default(), &options).unwrap();
        assert_eq!(report.name, "empty");
        assert_eq!(report.files_indexed, 0);
        assert_eq!(report.knowledge_created, 0);
        assert_eq!(report.unknown_gaps, 0);
        assert_eq!(report.exports.len(), 7);
        let store = Store::open(&project.db).unwrap();
        assert_eq!(store.count_indexed_files().unwrap(), 0);
        assert_eq!(store.knowledge_counts().unwrap().total, 0);
        let overview = fs::read_to_string(project.exports_dir.join("OVERVIEW.md")).unwrap();
        assert!(overview.contains("Indexed files: 0"));
    }

    #[test]
    fn init_with_manual_git_metadata_reads_summary() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("gitproj");
        fs::create_dir_all(&root).unwrap();
        write(&root, "README.md", "# Git Project\n");
        let hash = "0123456789abcdef0123456789abcdef01234567";
        write(&root, ".git/HEAD", "ref: refs/heads/main\n");
        write(&root, ".git/refs/heads/main", &format!("{hash}\n"));

        let project = ProjectPaths::new(&root);
        let kerns = KernPaths::with_home(tmp.path().join("home"));
        let report = initialize_project(
            &project,
            &kerns,
            &GlobalConfig::default(),
            &InitOptions::default(),
        )
        .unwrap();
        let git = report.git.expect("git summary");
        assert_eq!(git.branch.as_deref(), Some("main"));
        assert_eq!(git.head.as_deref(), Some(hash));
        assert!(!git.is_worktree);

        let store = Store::open(&project.db).unwrap();
        let entries = all_knowledge(&store);
        let git_entry = entries
            .iter()
            .find(|e| e.title == "Git repository detected")
            .unwrap();
        assert_eq!(git_entry.source.as_deref(), Some("git:HEAD"));
        assert!(git_entry.content.contains("Branch: main"));
        assert!(git_entry.content.contains(hash));
        assert!(!entries.iter().any(|e| e.title == "Git history unavailable"));
        // No fake history entries.
        assert!(!entries
            .iter()
            .any(|e| e.content.to_lowercase().contains("commit message")));
    }

    #[test]
    fn refresh_handles_add_update_delete_and_staleness() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("refresh");
        fs::create_dir_all(&root).unwrap();
        fixture_project(&root);
        write(
            &root,
            "package.json",
            "{\"name\": \"frontend\", \"version\": \"1.0.0\", \"dependencies\": {\"react\": \"^18\"}}",
        );

        let project = ProjectPaths::new(&root);
        let kerns = KernPaths::with_home(tmp.path().join("home"));
        let report = initialize_project(
            &project,
            &kerns,
            &GlobalConfig::default(),
            &InitOptions::default(),
        )
        .unwrap();
        assert_eq!(report.files_indexed, 6);
        let config = ProjectConfig::load(&project.config).unwrap();
        let mut store = Store::open(&project.db).unwrap();
        let _ = seed_user_entry(&store);

        // 1. Update Cargo.toml, add a new source file, delete package.json and
        // tests/basic.rs.
        write(
            &root,
            "Cargo.toml",
            "[package]\nname = \"demo-app\"\nversion = \"0.4.0\"\n\n[dependencies]\nserde = \"1\"\ntokio = \"1\"\n",
        );
        write(&root, "src/new.rs", "pub fn added() {}\n");
        fs::remove_file(root.join("tests/basic.rs")).unwrap();
        fs::remove_file(root.join("package.json")).unwrap();

        let report2 = refresh_project(&project, &config, &mut store).unwrap();
        assert_eq!(report2.added, 1);
        assert_eq!(report2.updated, 1);
        assert_eq!(report2.removed, 2);
        assert_eq!(report2.unchanged, 3);
        assert_eq!(report2.files_indexed_total, 5);
        assert!(report2.stale_entries_marked >= 2);
        assert!(report2.exports.contains(&"KNOWLEDGE.md".to_string()));

        let files = store.list_indexed_files().unwrap();
        let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "Cargo.toml",
                "README.md",
                "src/lib.rs",
                "src/main.rs",
                "src/new.rs"
            ]
        );
        assert!(store.get_indexed_file("tests/basic.rs").unwrap().is_none());
        assert!(store.get_indexed_file("package.json").unwrap().is_none());

        // Changed file's derived knowledge is replaced, not duplicated.
        let entries = all_knowledge(&store);
        assert!(!entries
            .iter()
            .any(|e| e.title == "Rust package: demo-app 0.3.0"));
        let pkg = entries
            .iter()
            .filter(|e| e.title == "Rust package: demo-app 0.4.0")
            .collect::<Vec<_>>();
        assert_eq!(pkg.len(), 1);
        let deps = entries
            .iter()
            .find(|e| e.title == "Declared Rust dependencies (Cargo.toml)")
            .unwrap();
        assert!(deps.content.contains("tokio"));
        assert_eq!(
            entries
                .iter()
                .filter(|e| e.title == "Declared Rust dependencies (Cargo.toml)")
                .count(),
            1
        );

        // Deleted file's derived knowledge is kept but stale.
        let removed_facts: Vec<&KnowledgeEntry> = entries
            .iter()
            .filter(|e| e.source_path.as_deref() == Some("package.json"))
            .collect();
        assert!(!removed_facts.is_empty());
        assert!(removed_facts.iter().all(|e| e.stale));
        assert!(removed_facts
            .iter()
            .any(|e| e.title == "Node package: frontend 1.0.0"));
        // Global facts reflect the new state: no tests remain, so the gap appears.
        assert!(entries
            .iter()
            .any(|e| e.title == "No automated tests detected"));

        // User-owned entry for a changed/removed path survives.
        let user_entries: Vec<&KnowledgeEntry> = entries
            .iter()
            .filter(|e| e.provenance == Provenance::UserConfirmed)
            .collect();
        assert_eq!(user_entries.len(), 1);
        assert_eq!(user_entries[0].title, "User convention");

        // Global entries are not duplicated by repeated refreshes.
        let total_after_first = entries.len();
        let report3 = refresh_project(&project, &config, &mut store).unwrap();
        assert_eq!(report3.added, 0);
        assert_eq!(report3.updated, 0);
        assert_eq!(report3.removed, 0);
        assert_eq!(report3.unchanged, 5);
        assert!(
            report3.knowledge_created > 0,
            "global derived entries are always regenerated"
        );
        let entries_after = all_knowledge(&store);
        assert_eq!(entries_after.len(), total_after_first);
        assert_eq!(
            store.knowledge_counts().unwrap().total as usize,
            total_after_first
        );
        let identity_count = entries_after
            .iter()
            .filter(|e| e.title == "Project identity")
            .count();
        assert_eq!(identity_count, 1);
        let gap_count = entries_after
            .iter()
            .filter(|e| e.title == "Git history unavailable")
            .count();
        assert_eq!(gap_count, 1);

        // 2. Full rebuild re-derives all file knowledge deterministically.
        let before_rebuild = all_knowledge(&store).len();
        let rebuild = rebuild_knowledge(&project, &config, &mut store).unwrap();
        assert_eq!(rebuild.added, 0);
        assert_eq!(rebuild.updated, 0);
        assert_eq!(rebuild.unchanged, 5);
        assert!(rebuild.knowledge_created > 0);
        assert_eq!(all_knowledge(&store).len(), before_rebuild);
        assert_eq!(
            store.knowledge_counts().unwrap().total as usize,
            before_rebuild
        );

        // Audit entries recorded for refresh/rebuild.
        let audit = store
            .list_audit(&kern_storage::AuditFilter::default())
            .unwrap();
        assert!(audit.iter().any(|a| a.action == "project.refresh"));
        assert!(audit
            .iter()
            .any(|a| a.action == "project.rebuild_knowledge"));
        store.close().unwrap();
    }

    fn seed_user_entry(store: &Store) -> String {
        let entry = store
            .insert_knowledge(
                &NewKnowledge::user_confirmed(
                    KnowledgeKind::Convention,
                    "User convention",
                    "Always run formatter before commit.",
                    None,
                )
                .with_source_path("Cargo.toml"),
            )
            .unwrap();
        entry.id
    }

    #[test]
    fn refresh_detects_unreadable_manifest_transitions() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("manifests");
        fs::create_dir_all(&root).unwrap();
        write(&root, "Cargo.toml", "[package\nbroken = true\n");
        write(&root, "src/main.rs", "fn main() {}\n");

        let project = ProjectPaths::new(&root);
        let kerns = KernPaths::with_home(tmp.path().join("home"));
        let init = initialize_project(
            &project,
            &kerns,
            &GlobalConfig::default(),
            &InitOptions::default(),
        )
        .unwrap();
        assert!(init.unknown_gaps >= 3);
        let config = ProjectConfig::load(&project.config).unwrap();
        let mut store = Store::open(&project.db).unwrap();
        let entries = all_knowledge(&store);
        let gap = entries
            .iter()
            .find(|e| e.title == "Unreadable manifest Cargo.toml")
            .expect("unreadable manifest gap");
        assert_eq!(gap.provenance, Provenance::Unknown);
        assert_eq!(gap.source_path.as_deref(), Some("Cargo.toml"));

        // Fixing the manifest replaces the gap with verified facts.
        write(
            &root,
            "Cargo.toml",
            "[package]\nname = \"fixed\"\nversion = \"1.0.0\"\n",
        );
        let report = refresh_project(&project, &config, &mut store).unwrap();
        assert_eq!(report.updated, 1);
        let entries = all_knowledge(&store);
        assert!(!entries
            .iter()
            .any(|e| e.title == "Unreadable manifest Cargo.toml"));
        assert!(entries
            .iter()
            .any(|e| e.title == "Rust package: fixed 1.0.0"));
        let counts: KnowledgeCounts = store.knowledge_counts().unwrap();
        assert_eq!(counts.total, entries.len() as i64);
    }

    #[test]
    fn automatic_refresh_throttles_force_refreshes_and_can_be_disabled() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("auto");
        fs::create_dir_all(&root).unwrap();
        fixture_project(&root);
        let project = ProjectPaths::new(&root);
        let kerns = KernPaths::with_home(tmp.path().join("home"));
        initialize_project(
            &project,
            &kerns,
            &GlobalConfig::default(),
            &InitOptions::default(),
        )
        .unwrap();
        let config = ProjectConfig::load(&project.config).unwrap();
        let mut store = Store::open(&project.db).unwrap();
        let redactor = Redactor::new();

        let first = auto_refresh_project(&project, &config, &mut store, &redactor, false)
            .unwrap()
            .expect("first automatic refresh should run");
        assert_eq!(first.added, 0);

        write(&root, "src/auto.rs", "pub fn automatic() {}\n");
        let skipped =
            auto_refresh_project(&project, &config, &mut store, &redactor, false).unwrap();
        assert!(skipped.is_none(), "recent refresh must throttle");
        assert!(store.get_indexed_file("src/auto.rs").unwrap().is_none());

        let forced = auto_refresh_project(&project, &config, &mut store, &redactor, true)
            .unwrap()
            .expect("forced lifecycle refresh should run");
        assert_eq!(forced.added, 1);
        assert!(store.get_indexed_file("src/auto.rs").unwrap().is_some());

        let mut disabled = config.clone();
        disabled.automation.auto_refresh = false;
        let none = auto_refresh_project(&project, &disabled, &mut store, &redactor, true).unwrap();
        assert!(none.is_none());
    }

    #[test]
    fn symbols_are_indexed_with_files_and_refreshed_incrementally() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("symbols");
        fs::create_dir_all(&root).unwrap();
        write(
            &root,
            "src/lib.rs",
            "pub fn add(a: i32, b: i32) -> i32 { a + b }\n",
        );
        write(&root, "src/main.rs", "fn main() {}\n");
        write(&root, "README.md", "# Guide\n\n## Setup\n");
        write(&root, ".env", "SECRET_TOKEN=symbol-extractor-secret\n");

        let project = ProjectPaths::new(&root);
        let kerns = KernPaths::with_home(tmp.path().join("home"));
        initialize_project(
            &project,
            &kerns,
            &GlobalConfig::default(),
            &InitOptions::default(),
        )
        .unwrap();
        let config = ProjectConfig::load(&project.config).unwrap();
        let mut store = Store::open(&project.db).unwrap();

        assert_eq!(
            store.get_meta(SYMBOLS_META_KEY).unwrap().as_deref(),
            Some(SYMBOLS_VERSION)
        );
        let symbols = store.list_symbols().unwrap();
        let pairs: Vec<(&str, &str)> = symbols
            .iter()
            .map(|symbol| (symbol.path.as_str(), symbol.name.as_str()))
            .collect();
        assert!(pairs.contains(&("src/lib.rs", "add")));
        assert!(pairs.contains(&("src/main.rs", "main")));
        assert!(pairs.contains(&("README.md", "Guide")));
        assert!(pairs.contains(&("README.md", "Setup")));
        assert!(!symbols.iter().any(|symbol| symbol.path == ".env"));
        assert!(!symbols
            .iter()
            .any(|symbol| symbol.name.contains("SECRET_TOKEN")));

        // Added file.
        write(&root, "src/new.rs", "pub fn added_symbol() {}\n");
        let report = refresh_project(&project, &config, &mut store).unwrap();
        assert_eq!(report.added, 1);
        assert!(store
            .list_symbols()
            .unwrap()
            .iter()
            .any(|symbol| symbol.path == "src/new.rs" && symbol.name == "added_symbol"));

        // Changed file replaces its old symbols.
        write(
            &root,
            "src/lib.rs",
            "pub fn multiply(a: i32, b: i32) -> i32 { a * b }\n",
        );
        let report = refresh_project(&project, &config, &mut store).unwrap();
        assert_eq!(report.updated, 1);
        let symbols = store.list_symbols().unwrap();
        assert!(!symbols
            .iter()
            .any(|symbol| symbol.path == "src/lib.rs" && symbol.name == "add"));
        assert!(symbols
            .iter()
            .any(|symbol| symbol.path == "src/lib.rs" && symbol.name == "multiply"));

        // Removed file drops its symbols.
        fs::remove_file(root.join("src/new.rs")).unwrap();
        let report = refresh_project(&project, &config, &mut store).unwrap();
        assert_eq!(report.removed, 1);
        assert!(!store
            .list_symbols()
            .unwrap()
            .iter()
            .any(|symbol| symbol.path == "src/new.rs"));
        store.close().unwrap();
    }

    #[test]
    fn symbols_backfill_once_on_missing_version_and_do_not_rescan_without_symbols() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("upgrade");
        fs::create_dir_all(&root).unwrap();
        write(&root, "src/lib.rs", "pub fn restored_symbol() {}\n");
        write(&root, "README.md", "# Restored Heading\n");
        let project = ProjectPaths::new(&root);
        let kerns = KernPaths::with_home(tmp.path().join("home"));
        initialize_project(
            &project,
            &kerns,
            &GlobalConfig::default(),
            &InitOptions::default(),
        )
        .unwrap();
        let config = ProjectConfig::load(&project.config).unwrap();
        let mut store = Store::open(&project.db).unwrap();

        // Simulate an upgraded project: no symbol rows and an outdated version.
        for symbol in store.list_symbols().unwrap() {
            store.replace_symbols(&symbol.path, &[]).unwrap();
        }
        store.set_meta(SYMBOLS_META_KEY, "0").unwrap();
        assert_eq!(store.count_symbols().unwrap(), 0);
        let report = refresh_project(&project, &config, &mut store).unwrap();
        assert_eq!(report.added, 0);
        assert_eq!(
            store.get_meta(SYMBOLS_META_KEY).unwrap().as_deref(),
            Some(SYMBOLS_VERSION)
        );
        let names: Vec<String> = store
            .list_symbols()
            .unwrap()
            .into_iter()
            .map(|symbol| symbol.name)
            .collect();
        assert!(names.contains(&"restored_symbol".to_string()));
        assert!(names.contains(&"Restored Heading".to_string()));
        store.close().unwrap();

        // A project with files but no extractable symbols records the version
        // once, so later refreshes do not rescan unchanged files.
        let empty_root = tmp.path().join("no-symbols");
        fs::create_dir_all(&empty_root).unwrap();
        write(&empty_root, "notes.txt", "plain prose only\n");
        let empty_project = ProjectPaths::new(&empty_root);
        initialize_project(
            &empty_project,
            &kerns,
            &GlobalConfig::default(),
            &InitOptions::default(),
        )
        .unwrap();
        let empty_config = ProjectConfig::load(&empty_project.config).unwrap();
        let mut empty_store = Store::open(&empty_project.db).unwrap();
        assert_eq!(
            empty_store.get_meta(SYMBOLS_META_KEY).unwrap().as_deref(),
            Some(SYMBOLS_VERSION)
        );
        assert_eq!(empty_store.count_symbols().unwrap(), 0);
        let sentinel = kern_storage::Symbol {
            path: "notes.txt".into(),
            name: "sentinel".into(),
            kind: "function".into(),
            line: 1,
            terms: "sentinel notes txt".into(),
        };
        empty_store
            .replace_symbols("notes.txt", &[sentinel])
            .unwrap();
        refresh_project(&empty_project, &empty_config, &mut empty_store).unwrap();
        let symbols = empty_store.list_symbols().unwrap();
        assert_eq!(symbols.len(), 1);
        assert_eq!(symbols[0].name, "sentinel");
        empty_store.close().unwrap();
    }

    #[allow(clippy::type_complexity)]
    fn indexed_snapshot(
        store: &Store,
    ) -> Vec<(
        String,
        String,
        i64,
        Option<String>,
        String,
        i64,
        Option<String>,
    )> {
        store
            .list_indexed_files()
            .unwrap()
            .into_iter()
            .map(|file| {
                (
                    file.path,
                    file.sha256,
                    file.size,
                    file.language,
                    file.category,
                    file.line_count,
                    file.summary,
                )
            })
            .collect()
    }

    fn symbol_snapshot(store: &Store) -> Vec<(String, String, String, i64, String)> {
        let mut symbols: Vec<_> = store
            .list_symbols()
            .unwrap()
            .into_iter()
            .map(|symbol| {
                (
                    symbol.path,
                    symbol.name,
                    symbol.kind,
                    symbol.line,
                    symbol.terms,
                )
            })
            .collect();
        symbols.sort();
        symbols
    }

    #[allow(clippy::type_complexity)]
    fn knowledge_snapshot(
        store: &Store,
        root: &Path,
    ) -> Vec<(
        String,
        String,
        String,
        String,
        Option<String>,
        Option<String>,
        u64,
        bool,
        Vec<String>,
        Option<String>,
        bool,
    )> {
        let root_text = root.to_string_lossy().to_string();
        let mut entries: Vec<_> = store
            .list_knowledge(&KnowledgeFilter {
                include_stale: true,
                ..KnowledgeFilter::default()
            })
            .unwrap()
            .into_iter()
            .map(|entry| {
                (
                    entry.kind.as_str().to_string(),
                    entry.title,
                    entry.content.replace(&root_text, "<root>"),
                    entry.provenance.as_str().to_string(),
                    entry.source,
                    entry.source_path,
                    entry.confidence.to_bits(),
                    entry.critical,
                    entry.tags,
                    entry.owner,
                    entry.stale,
                )
            })
            .collect();
        entries.sort();
        entries
    }

    #[test]
    fn budgeted_refresh_continues_across_calls_with_same_content_as_full_refresh() {
        let tmp = tempdir().unwrap();
        let full_root = tmp.path().join("full");
        let batch_root = tmp.path().join("batch");
        let kerns = KernPaths::with_home(tmp.path().join("home"));
        for root in [&full_root, &batch_root] {
            fs::create_dir_all(root).unwrap();
            fixture_project(root);
            let project = ProjectPaths::new(root);
            initialize_project(
                &project,
                &kerns,
                &GlobalConfig::default(),
                &InitOptions {
                    name: Some("demo".into()),
                    ..InitOptions::default()
                },
            )
            .unwrap();
        }
        // More than one 200-file batch so the budgeted refresh must commit
        // partial progress across several calls.
        for index in 0..450 {
            let rel = format!("src/batch/file{index:03}.ts");
            let contents = format!(
                "// module {index}\nexport interface Item{index} {{ value: number; }}\n\
                 export function compute{index}(item: Item{index}): number {{ return item.value + {index}; }}\n"
            );
            write(&full_root, &rel, &contents);
            write(&batch_root, &rel, &contents);
        }

        let full_project = ProjectPaths::new(&full_root);
        let full_config = ProjectConfig::load(&full_project.config).unwrap();
        let mut full_store = Store::open(&full_project.db).unwrap();
        let full_report = refresh_project(&full_project, &full_config, &mut full_store).unwrap();
        assert!(full_report.complete);
        assert_eq!(full_report.added, 450);

        let batch_project = ProjectPaths::new(&batch_root);
        let batch_config = ProjectConfig::load(&batch_project.config).unwrap();
        let mut batch_store = Store::open(&batch_project.db).unwrap();
        let redactor = Redactor::new();
        let mut saw_incomplete = false;
        let mut completed = false;
        for _ in 0..500 {
            let report = auto_refresh_within(
                &batch_project,
                &batch_config,
                &mut batch_store,
                &redactor,
                false,
                Duration::from_nanos(1),
            )
            .unwrap()
            .expect("throttle timestamp must not be updated while incomplete");
            if report.complete {
                completed = true;
                break;
            }
            saw_incomplete = true;
            assert!(
                batch_store
                    .get_meta(AUTO_REFRESH_META_KEY)
                    .unwrap()
                    .is_none(),
                "incomplete refresh must not record the throttle timestamp"
            );
        }
        assert!(saw_incomplete, "expected at least one partial batch");
        assert!(completed, "budgeted refresh should complete across calls");
        assert!(batch_store
            .get_meta(AUTO_REFRESH_META_KEY)
            .unwrap()
            .is_some());
        // A completed refresh restores normal throttling.
        assert!(auto_refresh_within(
            &batch_project,
            &batch_config,
            &mut batch_store,
            &redactor,
            false,
            Duration::from_secs(5),
        )
        .unwrap()
        .is_none());

        assert_eq!(
            indexed_snapshot(&full_store),
            indexed_snapshot(&batch_store)
        );
        assert_eq!(symbol_snapshot(&full_store), symbol_snapshot(&batch_store));
        assert_eq!(
            knowledge_snapshot(&full_store, &full_root),
            knowledge_snapshot(&batch_store, &batch_root)
        );
        let refresh_audit = |store: &Store| {
            store
                .list_audit(&kern_storage::AuditFilter::default())
                .unwrap()
                .into_iter()
                .find(|entry| entry.action == "project.refresh")
                .expect("refresh audit entry")
                .details
        };
        assert_eq!(refresh_audit(&full_store), refresh_audit(&batch_store));
        full_store.close().unwrap();
        batch_store.close().unwrap();
    }

    #[test]
    fn zero_budget_refresh_leaves_database_consistent_and_untouched() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("zero-budget");
        fs::create_dir_all(&root).unwrap();
        fixture_project(&root);
        let project = ProjectPaths::new(&root);
        let kerns = KernPaths::with_home(tmp.path().join("home"));
        initialize_project(
            &project,
            &kerns,
            &GlobalConfig::default(),
            &InitOptions::default(),
        )
        .unwrap();
        let config = ProjectConfig::load(&project.config).unwrap();
        let mut store = Store::open(&project.db).unwrap();
        let redactor = Redactor::new();

        let files_before = indexed_snapshot(&store);
        let symbols_before = symbol_snapshot(&store);
        let knowledge_before = knowledge_snapshot(&store, &root);

        write(
            &root,
            "src/added.ts",
            "export function added() { return 1; }\n",
        );
        write(
            &root,
            "src/lib.rs",
            "pub fn subtract(a: i32, b: i32) -> i32 { a - b }\n",
        );
        fs::remove_file(root.join("tests/basic.rs")).unwrap();

        let report = auto_refresh_within(
            &project,
            &config,
            &mut store,
            &redactor,
            true,
            Duration::ZERO,
        )
        .unwrap()
        .expect("enabled refresh with zero budget returns a partial report");
        assert!(!report.complete);
        assert_eq!(report.added, 0);
        assert_eq!(report.updated, 0);
        assert_eq!(report.removed, 0);
        assert_eq!(indexed_snapshot(&store), files_before);
        assert_eq!(symbol_snapshot(&store), symbols_before);
        assert_eq!(knowledge_snapshot(&store, &root), knowledge_before);
        assert!(store.get_meta(AUTO_REFRESH_META_KEY).unwrap().is_none());
        assert_eq!(store.integrity_check().unwrap(), vec!["ok".to_string()]);

        // A later call with budget finishes the same work.
        let done = auto_refresh_within(
            &project,
            &config,
            &mut store,
            &redactor,
            true,
            Duration::from_secs(30),
        )
        .unwrap()
        .unwrap();
        assert!(done.complete);
        assert_eq!(done.added, 1);
        assert_eq!(done.updated, 1);
        assert_eq!(done.removed, 1);
        assert!(store.get_indexed_file("src/added.ts").unwrap().is_some());
        assert!(store.get_indexed_file("tests/basic.rs").unwrap().is_none());
        store.close().unwrap();
    }

    #[test]
    fn automatic_refresh_gives_up_quickly_when_write_lock_is_busy() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("busy");
        fs::create_dir_all(&root).unwrap();
        fixture_project(&root);
        let project = ProjectPaths::new(&root);
        let kerns = KernPaths::with_home(tmp.path().join("home"));
        initialize_project(
            &project,
            &kerns,
            &GlobalConfig::default(),
            &InitOptions::default(),
        )
        .unwrap();
        let config = ProjectConfig::load(&project.config).unwrap();
        write(
            &root,
            "src/new.ts",
            "export function fresh() { return 1; }\n",
        );
        let mut holder = Store::open(&project.db).unwrap();
        let mut contender = Store::open(&project.db).unwrap();
        let redactor = Redactor::new();

        holder
            .with_immediate_transaction(|_| {
                let started = std::time::Instant::now();
                let result = auto_refresh_within(
                    &project,
                    &config,
                    &mut contender,
                    &redactor,
                    true,
                    Duration::from_secs(5),
                )
                .unwrap();
                let elapsed = started.elapsed();
                assert!(result.is_none(), "busy automatic refresh returns Ok(None)");
                // The default wait is five seconds; leave room for a slow machine.
                assert!(
                    elapsed < Duration::from_secs(4),
                    "busy automatic refresh waited too long: {elapsed:?}"
                );
                assert!(contender.get_indexed_file("src/new.ts").unwrap().is_none());
                assert!(contender.get_meta(AUTO_REFRESH_META_KEY).unwrap().is_none());
                Ok(())
            })
            .unwrap();
        contender.close().unwrap();
        holder.close().unwrap();
    }

    #[test]
    fn refresh_detects_same_size_content_edit() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("same-size");
        fs::create_dir_all(&root).unwrap();
        fixture_project(&root);
        let project = ProjectPaths::new(&root);
        let kerns = KernPaths::with_home(tmp.path().join("home"));
        initialize_project(
            &project,
            &kerns,
            &GlobalConfig::default(),
            &InitOptions::default(),
        )
        .unwrap();
        let config = ProjectConfig::load(&project.config).unwrap();
        let mut store = Store::open(&project.db).unwrap();

        let before = "pub fn add(a: i32, b: i32) -> i32 { a + b }\n";
        let after = "pub fn sub(a: i32, b: i32) -> i32 { a - b }\n";
        assert_eq!(
            before.len(),
            after.len(),
            "test edit must keep the file size identical"
        );
        let previous = store.get_indexed_file("src/lib.rs").unwrap().unwrap();
        // Ensure the filesystem timestamp advances even on coarse clocks.
        std::thread::sleep(Duration::from_millis(10));
        write(&root, "src/lib.rs", after);

        let report = refresh_project(&project, &config, &mut store).unwrap();
        assert_eq!(report.added, 0);
        assert_eq!(report.updated, 1);
        let current = store.get_indexed_file("src/lib.rs").unwrap().unwrap();
        assert_eq!(current.size, previous.size);
        assert_eq!(current.sha256, sha256_hex(after.as_bytes()));
        assert_ne!(current.sha256, previous.sha256);
        let symbols = store.list_symbols().unwrap();
        assert!(symbols
            .iter()
            .any(|symbol| symbol.path == "src/lib.rs" && symbol.name == "sub"));
        assert!(!symbols
            .iter()
            .any(|symbol| symbol.path == "src/lib.rs" && symbol.name == "add"));
        store.close().unwrap();
    }

    #[test]
    fn a_scan_that_runs_out_of_time_loses_nothing() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("app");
        fs::create_dir_all(&root).unwrap();
        for index in 0..5 {
            fs::write(
                root.join(format!("f{index}.rs")),
                format!("fn f{index}() {{}}\n"),
            )
            .unwrap();
        }
        let project = ProjectPaths::new(&root);
        let kerns = KernPaths::with_home(tmp.path().join("home"));
        initialize_project(
            &project,
            &kerns,
            &GlobalConfig::default(),
            &InitOptions::default(),
        )
        .unwrap();
        let config = ProjectConfig::load(&project.config).unwrap();
        let mut store = Store::open(&project.db).unwrap();
        for index in 0..5 {
            fs::write(
                root.join(format!("f{index}.rs")),
                format!("fn new_{index}() {{}}\n"),
            )
            .unwrap();
        }
        // One nanosecond is always over, so each call reads a single file.
        let redactor = Redactor::default();
        for round in 1..=5 {
            let report = auto_refresh_within(
                &project,
                &config,
                &mut store,
                &redactor,
                true,
                Duration::from_nanos(1),
            )
            .unwrap()
            .unwrap();
            assert_eq!((report.updated, report.removed), (1, 0), "round {round}");
            assert_eq!(report.files_indexed_total, 5);
        }
        let names: Vec<String> = store
            .list_symbols()
            .unwrap()
            .into_iter()
            .map(|symbol| symbol.name)
            .collect();
        assert!(
            names.iter().all(|name| name.starts_with("new_")),
            "{names:?}"
        );
        store.close().unwrap();
    }

    #[test]
    #[ignore = "timing benchmark; run with cargo test --release -p kern-project -- --ignored --nocapture"]
    fn timing_two_thousand_typescript_files() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("bench");
        fs::create_dir_all(&root).unwrap();
        for index in 0..2000 {
            let rel = format!("src/mod{:02}/file{index:04}.ts", index % 50);
            let mut lines = Vec::with_capacity(100);
            lines.push(format!("// Module {index}"));
            lines.push(format!(
                "export interface Item{index} {{ id: number; name: string; value: number; }}"
            ));
            lines.push(String::new());
            for func in 0..4 {
                lines.push(format!(
                    "export function compute{index}_{func}(input: Item{index}): number {{"
                ));
                lines.push(format!("  const base = input.value + {func} + {index};"));
                lines.push("  let total = 0;".to_string());
                for step in 0..15 {
                    lines.push(format!("  total += base + {step} * {func};"));
                }
                lines.push("  return total;".to_string());
                lines.push("}".to_string());
                lines.push(String::new());
            }
            lines.push(format!("export class Service{index} {{"));
            lines.push("  constructor(private readonly seed: number) {}".to_string());
            lines.push(format!(
                "  run(item: Item{index}): number {{ return compute{index}_0(item) + this.seed; }}"
            ));
            lines.push("}".to_string());
            lines.push(String::new());
            while lines.len() < 100 {
                lines.push(format!(
                    "// padding line {} for module {index}",
                    lines.len()
                ));
            }
            lines.truncate(100);
            let path = root.join(&rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, lines.join("\n") + "\n").unwrap();
        }
        let project = ProjectPaths::new(&root);
        let kerns = KernPaths::with_home(tmp.path().join("home"));
        let started = std::time::Instant::now();
        initialize_project(
            &project,
            &kerns,
            &GlobalConfig::default(),
            &InitOptions::default(),
        )
        .unwrap();
        let init_elapsed = started.elapsed();
        let config = ProjectConfig::load(&project.config).unwrap();
        let mut store = Store::open(&project.db).unwrap();
        let started = std::time::Instant::now();
        let refresh = refresh_project(&project, &config, &mut store).unwrap();
        let unchanged_elapsed = started.elapsed();
        assert_eq!(refresh.unchanged, 2000);
        let started = std::time::Instant::now();
        let rebuild = rebuild_knowledge(&project, &config, &mut store).unwrap();
        let rebuild_elapsed = started.elapsed();
        assert_eq!(rebuild.unchanged, 2000);
        eprintln!(
            "timing: init={init_elapsed:?} unchanged_refresh={unchanged_elapsed:?} rebuild={rebuild_elapsed:?}"
        );
        store.close().unwrap();
    }
}
