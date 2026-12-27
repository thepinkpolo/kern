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

use serde::{Deserialize, Serialize};
use serde_json::json;

use kern_core::config::{write_kern_gitignore, GlobalConfig, ProjectConfig, CONFIG_HEADER};
use kern_core::ids::{new_id, now_rfc3339, timestamp_after_seconds};
use kern_core::models::{KnowledgeEntry, NewAudit, NewKnowledge};
use kern_core::paths::{KernPaths, ProjectPaths};
use kern_core::provenance::{KnowledgeKind, Provenance};
use kern_core::registry::Registry;
use kern_core::{KernError, Result, VERSION};
use kern_storage::{KnowledgeFilter, Store};

use crate::export;
use crate::gitinfo::{read_git_summary, GitSummary};
use crate::reconstruction::{derive_file_knowledge_with, derive_global_knowledge_with, GLOBAL_TAG};
use crate::scan::{diff_files, scan_project};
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
    if !config.automation.auto_refresh {
        return Ok(None);
    }
    if !force {
        if let Some(last) = store.get_meta(AUTO_REFRESH_META_KEY)? {
            let interval =
                i64::try_from(config.automation.refresh_interval_seconds).unwrap_or(i64::MAX);
            let cutoff = timestamp_after_seconds(-interval);
            if last.as_str() >= cutoff.as_str() {
                return Ok(None);
            }
        }
    }
    let report = refresh_project_with_redactor(project, config, store, redactor)?;
    store.set_meta(AUTO_REFRESH_META_KEY, &now_rfc3339())?;
    Ok(Some(report))
}

fn refresh_inner(
    project: &ProjectPaths,
    config: &ProjectConfig,
    store: &mut Store,
    force_knowledge: bool,
    audit_action: Option<&str>,
    redactor: &Redactor,
) -> Result<RefreshOutcome> {
    if !project.is_initialized() {
        return Err(KernError::NotInitialized(project.root.clone()));
    }
    config.validate()?;

    let scan = scan_project(project, config)?;
    let existing = store.list_indexed_files()?;
    let diff = diff_files(&scan.files, &existing);
    let unchanged = diff.unchanged_files.len();
    let now = now_rfc3339();

    // Apply every database mutation for this refresh inside one immediate
    // transaction: a crash or error cannot leave a half-updated index.
    let (added, updated, removed, stale_entries_marked, knowledge_created, unknown_gaps) = store
        .with_immediate_transaction(|store| {
            let mut added = 0usize;
            let mut updated = 0usize;
            let mut knowledge_created = 0usize;
            let mut unknown_gaps = 0usize;

            // Symbol extraction runs in the same transaction and only over the
            // files accepted by the scanner. A missing or outdated version
            // meta key triggers one full backfill (for example after upgrading
            // a v3 project whose symbols table is empty).
            let symbols_outdated =
                store.get_meta(SYMBOLS_META_KEY)?.as_deref() != Some(SYMBOLS_VERSION);

            // New files.
            for file in &diff.new_files {
                store.upsert_indexed_file(&file.to_file_to_index())?;
                added += 1;
                let derived = derive_file_knowledge_with(&file.path, &file.content, redactor);
                let (inserted, gaps) = insert_entries(store, &derived)?;
                knowledge_created += inserted;
                unknown_gaps += gaps;
                if !symbols_outdated {
                    let symbols =
                        extract_symbols(&file.path, file.language.as_deref(), &file.content);
                    store.replace_symbols(&file.path, &symbols)?;
                }
            }

            // Changed files: remove every previously derived entry for the path
            // (including previous unreadable-manifest gaps) and re-derive.
            for (file, _previous) in &diff.changed_files {
                store.upsert_indexed_file(&file.to_file_to_index())?;
                updated += 1;
                remove_derived_for_path(store, &file.path)?;
                let derived = derive_file_knowledge_with(&file.path, &file.content, redactor);
                let (inserted, gaps) = insert_entries(store, &derived)?;
                knowledge_created += inserted;
                unknown_gaps += gaps;
                if !symbols_outdated {
                    let symbols =
                        extract_symbols(&file.path, file.language.as_deref(), &file.content);
                    store.replace_symbols(&file.path, &symbols)?;
                }
            }

            // Unchanged files: only touched by a full knowledge rebuild.
            if force_knowledge {
                for (file, _previous) in &diff.unchanged_files {
                    store.upsert_indexed_file(&file.to_file_to_index())?;
                    remove_derived_for_path(store, &file.path)?;
                    let derived = derive_file_knowledge_with(&file.path, &file.content, redactor);
                    let (inserted, gaps) = insert_entries(store, &derived)?;
                    knowledge_created += inserted;
                    unknown_gaps += gaps;
                    if !symbols_outdated {
                        let symbols =
                            extract_symbols(&file.path, file.language.as_deref(), &file.content);
                        store.replace_symbols(&file.path, &symbols)?;
                    }
                }
            }

            // Removed files: keep their derived knowledge as stale so gaps stay visible.
            let mut stale_entries_marked = 0usize;
            for path in &diff.removed_paths {
                stale_entries_marked += store.mark_stale_by_source_path(path, &now)?;
                store.replace_symbols(path, &[])?;
            }

            if symbols_outdated {
                for file in &scan.files {
                    let symbols =
                        extract_symbols(&file.path, file.language.as_deref(), &file.content);
                    store.replace_symbols(&file.path, &symbols)?;
                }
                store.set_meta(SYMBOLS_META_KEY, SYMBOLS_VERSION)?;
            }
            let keep: HashSet<String> = scan.files.iter().map(|file| file.path.clone()).collect();
            let pruned = store.prune_indexed_files(&keep)?;
            let removed = pruned.len();

            // Rebuild global derived entries idempotently.
            clear_global_derived(store)?;
            let global_entries =
                derive_global_knowledge_with(project, config, &scan.files, redactor);
            let (global_inserted, global_gaps) = insert_entries(store, &global_entries)?;
            knowledge_created += global_inserted;
            unknown_gaps += global_gaps;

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

            Ok((
                added,
                updated,
                removed,
                stale_entries_marked,
                knowledge_created,
                unknown_gaps,
            ))
        })?;

    // Exports are derived files written atomically after the database commit.
    let exports = export::export_markdown_with_redactor(project, store, config, redactor)?;
    let report = RefreshReport {
        added,
        updated,
        removed,
        unchanged,
        files_skipped: scan.skipped,
        files_indexed_total: scan.files.len(),
        knowledge_created,
        stale_entries_marked,
        exports,
    };

    Ok(RefreshOutcome {
        report,
        unknown_gaps,
    })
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

/// Remove every derived entry tied to `path`, including prior `unknown` gaps
/// such as an unreadable manifest. User-owned and critical entries survive.
fn remove_derived_for_path(store: &Store, path: &str) -> Result<usize> {
    let entries = store.list_knowledge(&KnowledgeFilter {
        include_stale: true,
        source_path: Some(path.to_string()),
        ..KnowledgeFilter::default()
    })?;
    let mut removed = 0usize;
    for entry in entries {
        if entry.owner.as_deref() == Some(kern_core::DERIVED_OWNER)
            && !entry.critical
            && is_derived_provenance(entry.provenance)
            && store.delete_knowledge(&entry.id)?
        {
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
}
