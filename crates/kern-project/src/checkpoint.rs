//! Explicit, previewable checkpoints for indexed project files.
//!
//! A checkpoint copies the current bytes of tracked indexed files into
//! `.kern/checkpoints/<id>/files/<relative path>` and records them in
//! `manifest.json`. Project source files are never modified when creating a
//! checkpoint.
//!
//! Restoring is strictly two-phase: [`preview_restore`] computes what would be
//! created, overwritten or left unchanged, and [`apply_restore`] applies that
//! preview. Kern never deletes extra files and never overwrites silently:
//! callers (the CLI) must show the preview to the user and only call
//! `apply_restore` after explicit consent.

use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use kern_core::ids::{new_id, now_rfc3339, sha256_hex};
use kern_core::paths::ProjectPaths;
use kern_core::{KernError, Result};
use kern_storage::Store;

const CHECKPOINT_SCHEMA_VERSION: u32 = 1;
const MAX_ID_LEN: usize = 128;

/// Options for [`create_checkpoint`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointCreateOptions {
    /// Optional human-readable label. Whitespace-only labels are treated as absent.
    pub label: Option<String>,
}

/// A single captured file in a checkpoint manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointFile {
    pub path: String,
    pub sha256: String,
    pub size: i64,
}

/// On-disk checkpoint manifest (`manifest.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointManifest {
    pub schema_version: u32,
    pub id: String,
    pub created_at: String,
    pub label: Option<String>,
    pub files: Vec<CheckpointFile>,
    pub total_bytes: i64,
}

/// Listing summary for a checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointSummary {
    pub id: String,
    pub created_at: String,
    pub label: Option<String>,
    pub file_count: usize,
    pub total_bytes: i64,
}

/// What restoring a checkpoint entry would do to the current workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestoreAction {
    Create,
    Overwrite,
    Unchanged,
}

/// Preview of one restorable file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreEntry {
    pub path: String,
    pub action: RestoreAction,
    pub snapshot_sha256: String,
    pub current_sha256: Option<String>,
}

/// Preview of a whole checkpoint restore.
///
/// Snapshots whose stored blob is missing are listed in
/// `missing_snapshot_files` and are not included in `entries`; they cannot be
/// restored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestorePreview {
    pub checkpoint_id: String,
    pub created_at: String,
    pub entries: Vec<RestoreEntry>,
    pub create_count: usize,
    pub overwrite_count: usize,
    pub unchanged_count: usize,
    pub missing_snapshot_files: Vec<String>,
}

/// Outcome of [`apply_restore`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreResult {
    pub restored_created: usize,
    pub restored_overwritten: usize,
    pub skipped_unchanged: usize,
    pub bytes_written: u64,
}

/// Create a checkpoint of all indexed files that still exist on disk.
///
/// The snapshot captures the current bytes of each tracked file (not the
/// previously indexed hash), so restoring reproduces the exact captured state.
/// Files larger than nothing in particular are all included; files that
/// disappeared since indexing are skipped. Existing checkpoint directories
/// are never overwritten.
pub fn create_checkpoint(
    project: &ProjectPaths,
    store: &Store,
    options: &CheckpointCreateOptions,
) -> Result<CheckpointManifest> {
    fs::create_dir_all(&project.checkpoints_dir)?;

    let label = options
        .label
        .as_deref()
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .map(str::to_string);
    let created_at = now_rfc3339();

    // Reserve a fresh directory atomically; retry on the (very unlikely) id
    // collision. `create_dir` fails instead of overwriting an existing entry.
    fs::create_dir_all(&project.checkpoints_dir)?;
    let mut id = String::new();
    let mut checkpoint_dir: Option<PathBuf> = None;
    for _ in 0..8 {
        let candidate = new_id("ckpt");
        let dir = project.checkpoints_dir.join(&candidate);
        match fs::create_dir(&dir) {
            Ok(()) => {
                id = candidate;
                checkpoint_dir = Some(dir);
                break;
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(KernError::Io(err)),
        }
    }
    let Some(checkpoint_dir) = checkpoint_dir else {
        return Err(KernError::Storage(
            "could not allocate a unique checkpoint id".into(),
        ));
    };

    let build = (|| -> Result<CheckpointManifest> {
        let files_dir = checkpoint_dir.join("files");
        fs::create_dir_all(&files_dir)?;

        let indexed = store.list_indexed_files()?;
        let mut files: Vec<CheckpointFile> = Vec::new();
        let mut total_bytes: i64 = 0;

        for record in indexed {
            let source = safe_project_target(&project.root, &record.path)?;
            let source = match fs::metadata(&source) {
                Ok(meta) if meta.is_file() => source,
                Ok(_) => continue,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                Err(err) => return Err(KernError::Io(err)),
            };
            let bytes = fs::read(&source)?;
            let digest = sha256_hex(&bytes);
            let size = i64::try_from(bytes.len()).unwrap_or(i64::MAX);
            let blob = relative_to_fs(&files_dir, &record.path)?;
            if let Some(parent) = blob.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&blob, &bytes)?;
            total_bytes = total_bytes.saturating_add(size);
            files.push(CheckpointFile {
                path: record.path,
                sha256: digest,
                size,
            });
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));

        let manifest = CheckpointManifest {
            schema_version: CHECKPOINT_SCHEMA_VERSION,
            id,
            created_at,
            label,
            files,
            total_bytes,
        };
        let manifest_text = serde_json::to_string_pretty(&manifest)?;
        let manifest_tmp = checkpoint_dir.join("manifest.json.tmp");
        fs::write(&manifest_tmp, format!("{manifest_text}\n"))?;
        fs::rename(&manifest_tmp, checkpoint_dir.join("manifest.json"))?;
        Ok(manifest)
    })();
    match build {
        Ok(manifest) => Ok(manifest),
        Err(err) => {
            // Do not leave a partial checkpoint directory without a manifest.
            let _ = fs::remove_dir_all(&checkpoint_dir);
            Err(err)
        }
    }
}

/// List checkpoints, newest first (created_at descending, then id ascending).
///
/// Directories without a `manifest.json` are skipped. A present but corrupt or
/// unsupported manifest is reported as an error with its path instead of being
/// silently ignored.
pub fn list_checkpoints(project: &ProjectPaths) -> Result<Vec<CheckpointSummary>> {
    if !project.checkpoints_dir.exists() {
        return Ok(Vec::new());
    }
    let mut summaries = Vec::new();
    for entry in fs::read_dir(&project.checkpoints_dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let manifest_path = path.join("manifest.json");
        if !manifest_path.is_file() {
            continue;
        }
        let Some(dir_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let manifest = read_manifest_file(&manifest_path)?;
        if manifest.id != dir_name {
            return Err(KernError::Storage(format!(
                "checkpoint manifest {} declares id `{}` but lives in directory `{dir_name}`",
                manifest_path.display(),
                manifest.id
            )));
        }
        summaries.push(CheckpointSummary {
            id: manifest.id,
            created_at: manifest.created_at,
            label: manifest.label,
            file_count: manifest.files.len(),
            total_bytes: manifest.total_bytes,
        });
    }
    summaries.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(summaries)
}

/// Load and validate a checkpoint manifest by id.
///
/// Rejects ids that do not match `[a-z0-9_-]+` (so path traversal through the
/// id is impossible) and rejects manifests containing unsafe file paths.
pub fn load_checkpoint(project: &ProjectPaths, id: &str) -> Result<CheckpointManifest> {
    validate_checkpoint_id(id)?;
    let manifest_path = project.checkpoints_dir.join(id).join("manifest.json");
    if !manifest_path.is_file() {
        return Err(KernError::NotFound(format!("checkpoint `{id}`")));
    }
    let manifest = read_manifest_file(&manifest_path)?;
    if manifest.id != id {
        return Err(KernError::Storage(format!(
            "checkpoint manifest {} declares id `{}` but was loaded as `{id}`",
            manifest_path.display(),
            manifest.id
        )));
    }
    Ok(manifest)
}

/// Preview what restoring checkpoint `id` would do to the current project.
///
/// Missing snapshot blobs are recorded in `missing_snapshot_files` and cannot
/// be restored. Entries are sorted by path.
pub fn preview_restore(project: &ProjectPaths, id: &str) -> Result<RestorePreview> {
    let manifest = load_checkpoint(project, id)?;
    let files_dir = project.checkpoints_dir.join(id).join("files");

    let mut files = manifest.files.clone();
    files.sort_by(|a, b| a.path.cmp(&b.path));

    let mut entries = Vec::new();
    let mut missing_snapshot_files = Vec::new();
    let mut create_count = 0usize;
    let mut overwrite_count = 0usize;
    let mut unchanged_count = 0usize;

    for file in files {
        let blob = relative_to_fs(&files_dir, &file.path)?;
        if !blob.is_file() {
            missing_snapshot_files.push(file.path);
            continue;
        }
        let target = relative_to_fs(&project.root, &file.path)?;
        let (action, current_sha256) = match fs::read(&target) {
            Ok(current_bytes) => {
                let current_sha = sha256_hex(&current_bytes);
                if current_sha == file.sha256 {
                    (RestoreAction::Unchanged, Some(current_sha))
                } else {
                    (RestoreAction::Overwrite, Some(current_sha))
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => (RestoreAction::Create, None),
            Err(err) => return Err(KernError::Io(err)),
        };
        match action {
            RestoreAction::Create => create_count += 1,
            RestoreAction::Overwrite => overwrite_count += 1,
            RestoreAction::Unchanged => unchanged_count += 1,
        }
        entries.push(RestoreEntry {
            path: file.path,
            action,
            snapshot_sha256: file.sha256,
            current_sha256,
        });
    }

    Ok(RestorePreview {
        checkpoint_id: manifest.id,
        created_at: manifest.created_at,
        entries,
        create_count,
        overwrite_count,
        unchanged_count,
        missing_snapshot_files,
    })
}

/// Apply a previously computed restore preview.
///
/// The caller must have shown the preview to the user and obtained explicit
/// consent before calling this function; `apply_restore` itself has no
/// interactive prompt and performs exactly what the preview describes. All
/// entries are validated and all snapshot blobs are verified against their
/// recorded SHA-256 before any project file is written. Files that are
/// unchanged are skipped, and files not present in the checkpoint are never
/// deleted.
pub fn apply_restore(
    project: &ProjectPaths,
    id: &str,
    preview: &RestorePreview,
) -> Result<RestoreResult> {
    validate_checkpoint_id(id)?;
    if preview.checkpoint_id != id {
        return Err(KernError::InvalidInput(format!(
            "restore preview belongs to checkpoint `{}` but was applied to `{id}`",
            preview.checkpoint_id
        )));
    }
    if !preview.missing_snapshot_files.is_empty() {
        return Err(KernError::Conflict(format!(
            "checkpoint `{id}` is missing {} snapshot blob(s) ({}); refusing a partial restore",
            preview.missing_snapshot_files.len(),
            preview.missing_snapshot_files.join(", ")
        )));
    }
    let files_dir = project.checkpoints_dir.join(id).join("files");

    // Pass 1: validate every path, verify the preview is still current, and
    // verify every snapshot blob before writing anything.
    let mut planned: Vec<(&str, RestoreAction, Vec<u8>)> = Vec::new();
    let mut skipped_unchanged = 0usize;
    for entry in &preview.entries {
        let target = safe_project_target(&project.root, &entry.path)?;
        let (actual_action, actual_current_sha) =
            current_restore_state(&target, &entry.snapshot_sha256)?;
        let stale = actual_action != entry.action
            || actual_current_sha != entry.current_sha256
            || (entry.action == RestoreAction::Overwrite
                && actual_current_sha.as_deref() != entry.current_sha256.as_deref())
            || (entry.action == RestoreAction::Create && actual_current_sha.is_some());
        if stale {
            return Err(KernError::Conflict(format!(
                "restore preview is stale for `{}`: the file changed since the preview was generated; run preview again",
                entry.path
            )));
        }
        match entry.action {
            RestoreAction::Unchanged => {
                skipped_unchanged += 1;
            }
            RestoreAction::Create | RestoreAction::Overwrite => {
                let blob = relative_to_fs(&files_dir, &entry.path)?;
                let bytes = fs::read(&blob).map_err(|err| {
                    KernError::Storage(format!(
                        "snapshot blob for `{}` is missing or unreadable in checkpoint `{id}`: {err}",
                        entry.path
                    ))
                })?;
                let actual = sha256_hex(&bytes);
                if actual != entry.snapshot_sha256 {
                    return Err(KernError::Storage(format!(
                        "snapshot blob for `{}` does not match its recorded SHA-256 (expected {}, got {actual})",
                        entry.path, entry.snapshot_sha256
                    )));
                }
                planned.push((entry.path.as_str(), entry.action, bytes));
            }
        }
    }

    // Pass 2: materialize files with per-file atomic replacement and rollback
    // of already-written files if a later write fails.
    let mut restored_created = 0usize;
    let mut restored_overwritten = 0usize;
    let mut bytes_written: u64 = 0;
    let mut rollback: Vec<(PathBuf, Option<Vec<u8>>)> = Vec::new();
    let write_result: Result<()> = (|| {
        for (rel_path, action, bytes) in planned {
            let target = safe_project_target(&project.root, rel_path)?;
            // Re-check the current state immediately before replacing the file
            // to narrow the window for concurrent edits.
            let preview_entry = preview
                .entries
                .iter()
                .find(|entry| entry.path == rel_path)
                .ok_or_else(|| {
                    KernError::InvalidInput(format!(
                        "restore preview is missing an entry for `{rel_path}`"
                    ))
                })?;
            let (actual_action, actual_current) =
                current_restore_state(&target, &preview_entry.snapshot_sha256)?;
            if actual_action != preview_entry.action
                || actual_current != preview_entry.current_sha256
            {
                return Err(KernError::Conflict(format!(
                    "restore preview became stale for `{rel_path}` during restore; run preview again"
                )));
            }
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            match action {
                RestoreAction::Create => {
                    let mut file = fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&target)
                        .map_err(|err| {
                            if err.kind() == std::io::ErrorKind::AlreadyExists {
                                KernError::Conflict(format!(
                                    "restore target `{rel_path}` was created concurrently; run preview again"
                                ))
                            } else {
                                KernError::Io(err)
                            }
                        })?;
                    rollback.push((target.clone(), None));
                    file.write_all(&bytes).map_err(KernError::Io)?;
                    file.flush().map_err(KernError::Io)?;
                }
                RestoreAction::Overwrite => {
                    let previous = fs::read(&target).ok();
                    let file_name = target
                        .file_name()
                        .map(|name| name.to_string_lossy().to_string())
                        .unwrap_or_else(|| "restore".to_string());
                    let nanos = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|duration| duration.as_nanos())
                        .unwrap_or(0);
                    let tmp = target.with_file_name(format!(
                        ".{file_name}.restore-{}-{nanos}.tmp",
                        std::process::id()
                    ));
                    fs::write(&tmp, &bytes)?;
                    if let Err(err) = fs::rename(&tmp, &target) {
                        let _ = fs::remove_file(&tmp);
                        return Err(KernError::Io(err));
                    }
                    rollback.push((target.clone(), previous));
                }
                RestoreAction::Unchanged => continue,
            }
            bytes_written = bytes_written.saturating_add(bytes.len() as u64);
            match action {
                RestoreAction::Create => restored_created += 1,
                RestoreAction::Overwrite => restored_overwritten += 1,
                RestoreAction::Unchanged => {}
            }
        }
        Ok(())
    })();

    if let Err(err) = write_result {
        // Best-effort rollback of files already written in this attempt.
        for (path, previous) in rollback.into_iter().rev() {
            match previous {
                Some(bytes) => {
                    let _ = fs::write(&path, bytes);
                }
                None => {
                    let _ = fs::remove_file(&path);
                }
            }
        }
        return Err(err);
    }

    Ok(RestoreResult {
        restored_created,
        restored_overwritten,
        skipped_unchanged,
        bytes_written,
    })
}

fn validate_checkpoint_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > MAX_ID_LEN
        || !id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
    {
        return Err(KernError::InvalidInput(format!(
            "invalid checkpoint id `{id}`"
        )));
    }
    Ok(())
}

fn read_manifest_file(path: &Path) -> Result<CheckpointManifest> {
    let text = fs::read_to_string(path).map_err(|err| {
        KernError::Storage(format!(
            "could not read checkpoint manifest {}: {err}",
            path.display()
        ))
    })?;
    let manifest: CheckpointManifest = serde_json::from_str(&text).map_err(|err| {
        KernError::Storage(format!(
            "corrupt checkpoint manifest {}: {err}",
            path.display()
        ))
    })?;
    if manifest.schema_version != CHECKPOINT_SCHEMA_VERSION {
        return Err(KernError::Storage(format!(
            "checkpoint manifest {} uses unsupported schema version {} (supported: {})",
            path.display(),
            manifest.schema_version,
            CHECKPOINT_SCHEMA_VERSION
        )));
    }
    validate_checkpoint_id(&manifest.id)?;
    for file in &manifest.files {
        validate_relative_path(&file.path).map_err(|err| {
            KernError::Storage(format!(
                "checkpoint manifest {} contains an unsafe file path: {err}",
                path.display()
            ))
        })?;
        if file.sha256.len() != 64 || !file.sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(KernError::Storage(format!(
                "checkpoint manifest {} contains an invalid SHA-256 for `{}`",
                path.display(),
                file.path
            )));
        }
    }
    Ok(manifest)
}

/// Validate that `path` is a normalized, relative, forward-slash project path
/// that cannot escape the directory it is joined to.
fn validate_relative_path(path: &str) -> Result<()> {
    if path.is_empty() || path.starts_with('/') || path.contains('\\') || path.contains('\0') {
        return Err(KernError::InvalidInput(format!(
            "unsafe relative path `{path}`"
        )));
    }
    for component in path.split('/') {
        if component.is_empty() || component == "." || component == ".." || component.contains(':')
        {
            return Err(KernError::InvalidInput(format!(
                "unsafe relative path `{path}`"
            )));
        }
    }
    let candidate = Path::new(path);
    if candidate.is_absolute()
        || candidate
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(KernError::InvalidInput(format!(
            "unsafe relative path `{path}`"
        )));
    }
    Ok(())
}

/// Join a validated relative path (forward slashes) onto `base`.
fn relative_to_fs(base: &Path, rel: &str) -> Result<PathBuf> {
    validate_relative_path(rel)?;
    let mut path = base.to_path_buf();
    for component in rel.split('/') {
        path.push(component);
    }
    Ok(path)
}

/// Whether metadata refers to a symlink, junction or other reparse point.
fn is_link_like(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        metadata.file_type().is_symlink()
            || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

/// Resolve a project-relative target for restore, refusing paths that pass
/// through a symlink/junction or canonicalize outside the project root.
fn safe_project_target(root: &Path, rel: &str) -> Result<PathBuf> {
    let target = relative_to_fs(root, rel)?;
    let canonical_root = fs::canonicalize(root).map_err(|err| {
        KernError::Storage(format!(
            "cannot resolve project root {}: {err}",
            root.display()
        ))
    })?;
    let mut current = root.to_path_buf();
    for component in rel.split('/') {
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if is_link_like(&metadata) {
                    return Err(KernError::InvalidInput(format!(
                        "refusing to restore `{rel}` through symlinked or reparse-point path component `{}`",
                        current.display()
                    )));
                }
                let canonical = fs::canonicalize(&current).map_err(|err| {
                    KernError::Storage(format!(
                        "cannot resolve restore target {}: {err}",
                        current.display()
                    ))
                })?;
                if !canonical.starts_with(&canonical_root) {
                    return Err(KernError::InvalidInput(format!(
                        "refusing to restore `{rel}`: path resolves outside the project root"
                    )));
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(KernError::Storage(format!(
                    "cannot inspect restore target {}: {err}",
                    current.display()
                )))
            }
        }
    }
    Ok(target)
}

/// Recompute the would-be restore action for `target` at apply time.
fn current_restore_state(
    target: &Path,
    snapshot_sha256: &str,
) -> Result<(RestoreAction, Option<String>)> {
    match fs::read(target) {
        Ok(bytes) => {
            let sha = sha256_hex(&bytes);
            if sha == snapshot_sha256 {
                Ok((RestoreAction::Unchanged, Some(sha)))
            } else {
                Ok((RestoreAction::Overwrite, Some(sha)))
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok((RestoreAction::Create, None)),
        Err(err) => Err(KernError::Storage(format!(
            "cannot inspect restore target {}: {err}",
            target.display()
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kern_core::models::{FileToIndex, IndexedFile};
    use kern_storage::Store;
    use std::collections::BTreeMap;
    use tempfile::tempdir;

    fn write(root: &Path, rel: &str, contents: &[u8]) {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, contents).unwrap();
    }

    fn track(store: &Store, rel: &str, contents: &[u8]) -> IndexedFile {
        let to_index = FileToIndex {
            path: rel.to_string(),
            sha256: sha256_hex(contents),
            size: contents.len() as i64,
            mtime_ms: Some(1),
            language: Some("rust".into()),
            category: "source".into(),
            line_count: contents.iter().filter(|b| **b == b'\n').count() as i64,
            summary: None,
        };
        store.upsert_indexed_file(&to_index).unwrap()
    }

    fn setup() -> (tempfile::TempDir, ProjectPaths, Store) {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("proj");
        fs::create_dir_all(root.join(".kern")).unwrap();
        let project = ProjectPaths::new(&root);
        fs::create_dir_all(&project.checkpoints_dir).unwrap();
        let store = Store::open(&project.db).unwrap();
        (tmp, project, store)
    }

    #[test]
    fn create_list_load_and_preview_round_trip() {
        let (_tmp, project, store) = setup();
        let root = &project.root;
        write(root, "src/main.rs", b"fn main() {}\n");
        write(root, "README.md", b"# Demo\n");
        write(root, "untracked.txt", b"not indexed\n");
        track(&store, "src/main.rs", b"fn main() {}\n");
        track(&store, "README.md", b"# Demo\n");
        // A tracked file that has disappeared since indexing is skipped.
        track(&store, "gone.rs", b"fn gone() {}\n");

        let manifest = create_checkpoint(
            &project,
            &store,
            &CheckpointCreateOptions {
                label: Some("  before refactor  ".into()),
            },
        )
        .unwrap();
        assert!(manifest.id.starts_with("ckpt_"));
        assert_eq!(manifest.schema_version, 1);
        assert_eq!(manifest.label.as_deref(), Some("before refactor"));
        assert_eq!(manifest.files.len(), 2);
        assert_eq!(
            manifest
                .files
                .iter()
                .map(|f| f.path.as_str())
                .collect::<Vec<_>>(),
            vec!["README.md", "src/main.rs"]
        );
        let expected_total = ("# Demo\n".len() + "fn main() {}\n".len()) as i64;
        assert_eq!(manifest.total_bytes, expected_total);

        let checkpoint_dir = project.checkpoints_dir.join(&manifest.id);
        assert!(checkpoint_dir.join("manifest.json").is_file());
        assert!(checkpoint_dir.join("files/src/main.rs").is_file());
        assert!(checkpoint_dir.join("files/README.md").is_file());

        // Manifest file matches what load returns.
        let loaded = load_checkpoint(&project, &manifest.id).unwrap();
        assert_eq!(loaded, manifest);

        // Empty/whitespace labels become None.
        let second = create_checkpoint(
            &project,
            &store,
            &CheckpointCreateOptions {
                label: Some("   ".into()),
            },
        )
        .unwrap();
        assert_eq!(second.label, None);
        assert_ne!(second.id, manifest.id);

        let listed = list_checkpoints(&project).unwrap();
        assert_eq!(listed.len(), 2);
        // Newest first; equal timestamps fall back to id ascending.
        assert!(listed[0].created_at >= listed[1].created_at);
        let summary = listed
            .iter()
            .find(|summary| summary.id == manifest.id)
            .unwrap();
        assert_eq!(summary.file_count, 2);
        assert_eq!(summary.total_bytes, expected_total);
        assert_eq!(summary.label.as_deref(), Some("before refactor"));

        // Preview against unchanged workspace: everything is unchanged.
        let preview = preview_restore(&project, &manifest.id).unwrap();
        assert_eq!(preview.checkpoint_id, manifest.id);
        assert_eq!(preview.unchanged_count, 2);
        assert_eq!(preview.create_count, 0);
        assert_eq!(preview.overwrite_count, 0);
        assert!(preview.missing_snapshot_files.is_empty());
        assert!(preview
            .entries
            .iter()
            .all(|entry| entry.action == RestoreAction::Unchanged));
    }

    #[test]
    fn preview_and_apply_handle_overwrite_create_and_unchanged() {
        let (_tmp, project, store) = setup();
        let root = &project.root;
        write(root, "a.rs", b"fn a() {}\n");
        write(root, "b.rs", b"fn b() {}\n");
        write(root, "keep.rs", b"fn keep() {}\n");
        track(&store, "a.rs", b"fn a() {}\n");
        track(&store, "b.rs", b"fn b() {}\n");
        track(&store, "keep.rs", b"fn keep() {}\n");

        let manifest =
            create_checkpoint(&project, &store, &CheckpointCreateOptions::default()).unwrap();

        // Mutate workspace: overwrite a.rs, delete b.rs, leave keep.rs alone,
        // and add an extra file that restore must never delete.
        write(root, "a.rs", b"fn a() { changed }\n");
        fs::remove_file(root.join("b.rs")).unwrap();
        write(root, "extra.rs", b"fn extra() {}\n");

        let preview = preview_restore(&project, &manifest.id).unwrap();
        assert_eq!(preview.create_count, 1);
        assert_eq!(preview.overwrite_count, 1);
        assert_eq!(preview.unchanged_count, 1);
        let actions: BTreeMap<&str, RestoreAction> = preview
            .entries
            .iter()
            .map(|entry| (entry.path.as_str(), entry.action))
            .collect();
        assert_eq!(actions["a.rs"], RestoreAction::Overwrite);
        assert_eq!(actions["b.rs"], RestoreAction::Create);
        assert_eq!(actions["keep.rs"], RestoreAction::Unchanged);
        let a_entry = preview
            .entries
            .iter()
            .find(|entry| entry.path == "a.rs")
            .unwrap();
        assert_eq!(
            a_entry.current_sha256.as_deref(),
            Some(sha256_hex(b"fn a() { changed }\n").as_str())
        );
        assert_eq!(a_entry.snapshot_sha256, sha256_hex(b"fn a() {}\n"));
        let b_entry = preview
            .entries
            .iter()
            .find(|entry| entry.path == "b.rs")
            .unwrap();
        assert_eq!(b_entry.current_sha256, None);

        // Preview alone must not touch the workspace.
        assert_eq!(
            fs::read(root.join("a.rs")).unwrap(),
            b"fn a() { changed }\n"
        );
        assert!(!root.join("b.rs").exists());

        let result = apply_restore(&project, &manifest.id, &preview).unwrap();
        assert_eq!(result.restored_created, 1);
        assert_eq!(result.restored_overwritten, 1);
        assert_eq!(result.skipped_unchanged, 1);
        assert_eq!(
            result.bytes_written,
            ("fn a() {}\n".len() + "fn b() {}\n".len()) as u64
        );
        assert_eq!(fs::read(root.join("a.rs")).unwrap(), b"fn a() {}\n");
        assert_eq!(fs::read(root.join("b.rs")).unwrap(), b"fn b() {}\n");
        assert_eq!(fs::read(root.join("keep.rs")).unwrap(), b"fn keep() {}\n");
        // Extra files are never deleted by restore.
        assert_eq!(fs::read(root.join("extra.rs")).unwrap(), b"fn extra() {}\n");

        // Second preview is fully unchanged and a second apply writes nothing.
        let preview2 = preview_restore(&project, &manifest.id).unwrap();
        assert_eq!(preview2.unchanged_count, 3);
        let result2 = apply_restore(&project, &manifest.id, &preview2).unwrap();
        assert_eq!(result2.restored_created, 0);
        assert_eq!(result2.restored_overwritten, 0);
        assert_eq!(result2.skipped_unchanged, 3);
        assert_eq!(result2.bytes_written, 0);
    }

    #[test]
    fn rejects_unsafe_ids_and_mismatched_previews() {
        let (_tmp, project, store) = setup();
        write(&project.root, "a.rs", b"fn a() {}\n");
        track(&store, "a.rs", b"fn a() {}\n");
        let manifest =
            create_checkpoint(&project, &store, &CheckpointCreateOptions::default()).unwrap();

        for bad in [
            "../escape",
            "..",
            "a/b",
            "a\\b",
            "UPPER",
            "",
            "with space",
            "x.y",
        ] {
            assert!(
                load_checkpoint(&project, bad).is_err(),
                "id `{bad}` should be rejected"
            );
        }
        assert!(matches!(
            load_checkpoint(&project, "ckpt_does_not_exist").unwrap_err(),
            KernError::NotFound(_)
        ));

        let preview = preview_restore(&project, &manifest.id).unwrap();
        let err = apply_restore(&project, "ckpt_other123456", &preview).unwrap_err();
        assert!(matches!(err, KernError::InvalidInput(_)));
    }

    #[test]
    fn rejects_path_traversal_in_manifest_and_preview() {
        let (_tmp, project, store) = setup();
        write(&project.root, "a.rs", b"fn a() {}\n");
        track(&store, "a.rs", b"fn a() {}\n");
        let manifest =
            create_checkpoint(&project, &store, &CheckpointCreateOptions::default()).unwrap();

        // Corrupt the manifest with traversal paths and ensure loading fails
        // for every unsafe shape.
        let unsafe_paths = [
            "../outside.txt",
            "a/../../outside.txt",
            "/absolute.txt",
            "C:/windows.txt",
            "a\\b.txt",
            "./a.rs",
            "",
        ];
        for unsafe_path in unsafe_paths {
            let mut corrupted = manifest.clone();
            corrupted.files.push(CheckpointFile {
                path: unsafe_path.to_string(),
                sha256: sha256_hex(b"x"),
                size: 1,
            });
            fs::write(
                project
                    .checkpoints_dir
                    .join(&manifest.id)
                    .join("manifest.json"),
                serde_json::to_string_pretty(&corrupted).unwrap(),
            )
            .unwrap();
            let err = load_checkpoint(&project, &manifest.id).unwrap_err();
            assert!(
                matches!(err, KernError::Storage(_)),
                "unsafe path `{unsafe_path}` should be rejected, got {err:?}"
            );
        }

        // Restore the valid manifest, then try applying a hand-crafted preview
        // with traversal entries.
        fs::write(
            project
                .checkpoints_dir
                .join(&manifest.id)
                .join("manifest.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();
        let mut bad_preview = preview_restore(&project, &manifest.id).unwrap();
        bad_preview.entries.push(RestoreEntry {
            path: "../evil.txt".into(),
            action: RestoreAction::Create,
            snapshot_sha256: sha256_hex(b"evil"),
            current_sha256: None,
        });
        let err = apply_restore(&project, &manifest.id, &bad_preview).unwrap_err();
        assert!(matches!(err, KernError::InvalidInput(_)));
        assert!(!project.root.parent().unwrap().join("evil.txt").exists());
    }

    #[test]
    fn missing_blob_is_reported_and_not_restorable() {
        let (_tmp, project, store) = setup();
        write(&project.root, "a.rs", b"fn a() {}\n");
        write(&project.root, "b.rs", b"fn b() {}\n");
        track(&store, "a.rs", b"fn a() {}\n");
        track(&store, "b.rs", b"fn b() {}\n");
        let manifest =
            create_checkpoint(&project, &store, &CheckpointCreateOptions::default()).unwrap();

        // Remove one snapshot blob and change the workspace.
        fs::remove_file(
            project
                .checkpoints_dir
                .join(&manifest.id)
                .join("files/b.rs"),
        )
        .unwrap();
        write(&project.root, "a.rs", b"changed\n");
        fs::remove_file(project.root.join("b.rs")).unwrap();

        let preview = preview_restore(&project, &manifest.id).unwrap();
        assert_eq!(preview.missing_snapshot_files, vec!["b.rs".to_string()]);
        assert_eq!(preview.entries.len(), 1);
        assert_eq!(preview.entries[0].path, "a.rs");
        assert_eq!(preview.entries[0].action, RestoreAction::Overwrite);

        // Applying an incomplete preview must refuse rather than silently
        // performing a partial restore.
        let err = apply_restore(&project, &manifest.id, &preview).unwrap_err();
        assert!(matches!(err, KernError::Conflict(_)));
        assert!(err.to_string().contains("missing"));
        assert_eq!(fs::read(project.root.join("a.rs")).unwrap(), b"changed\n");
        assert!(!project.root.join("b.rs").exists());
    }

    #[test]
    fn stale_preview_is_rejected_without_overwriting_newer_work() {
        let (_tmp, project, store) = setup();
        write(&project.root, "a.rs", b"snapshot\n");
        track(&store, "a.rs", b"snapshot\n");
        let manifest =
            create_checkpoint(&project, &store, &CheckpointCreateOptions::default()).unwrap();
        write(&project.root, "a.rs", b"agent edit one\n");
        let preview = preview_restore(&project, &manifest.id).unwrap();
        assert_eq!(preview.overwrite_count, 1);
        // File changes again after preview was generated.
        write(&project.root, "a.rs", b"newer user edit\n");
        let err = apply_restore(&project, &manifest.id, &preview).unwrap_err();
        assert!(matches!(err, KernError::Conflict(_)));
        assert!(err.to_string().contains("stale"));
        assert_eq!(
            fs::read(project.root.join("a.rs")).unwrap(),
            b"newer user edit\n"
        );
    }

    #[test]
    fn symlink_target_outside_project_is_rejected() {
        let (tmp, project, store) = setup();
        let outside = tmp.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret.txt"), b"outside original\n").unwrap();
        let link = project.root.join("linkdir");
        let link_ok = {
            #[cfg(windows)]
            {
                std::os::windows::fs::symlink_dir(&outside, &link).is_ok()
            }
            #[cfg(not(windows))]
            {
                std::os::unix::fs::symlink(&outside, &link).is_ok()
            }
        };
        if !link_ok {
            // Creating symlinks can require privileges on Windows; skip.
            return;
        }
        track(&store, "linkdir/secret.txt", b"outside original\n");
        // Checkpoint capture itself refuses to read through the symlink.
        let err =
            create_checkpoint(&project, &store, &CheckpointCreateOptions::default()).unwrap_err();
        assert!(matches!(err, KernError::InvalidInput(_)));
        assert_eq!(
            fs::read(outside.join("secret.txt")).unwrap(),
            b"outside original\n"
        );

        // A symlink swapped in after a checkpoint was created is refused on restore.
        fs::remove_file(link.join("secret.txt")).unwrap();
        let _ = fs::remove_file(&link);
        let _ = fs::remove_dir(&link);
        write(&project.root, "linkdir2/secret.txt", b"inside original\n");
        track(&store, "linkdir2/secret.txt", b"inside original\n");
        let manifest =
            create_checkpoint(&project, &store, &CheckpointCreateOptions::default()).unwrap();
        fs::remove_dir_all(project.root.join("linkdir2")).unwrap();
        let link2 = project.root.join("linkdir2");
        let link2_ok = {
            #[cfg(windows)]
            {
                std::os::windows::fs::symlink_dir(&outside, &link2).is_ok()
            }
            #[cfg(not(windows))]
            {
                std::os::unix::fs::symlink(&outside, &link2).is_ok()
            }
        };
        if link2_ok {
            fs::write(outside.join("secret.txt"), b"outside modified\n").unwrap();
            let preview = preview_restore(&project, &manifest.id).unwrap();
            let err = apply_restore(&project, &manifest.id, &preview).unwrap_err();
            assert!(matches!(err, KernError::InvalidInput(_)));
            assert_eq!(
                fs::read(outside.join("secret.txt")).unwrap(),
                b"outside modified\n"
            );
        }
    }

    #[test]
    fn corrupted_or_tampered_snapshot_blob_is_rejected() {
        let (_tmp, project, store) = setup();
        write(&project.root, "a.rs", b"fn a() {}\n");
        track(&store, "a.rs", b"fn a() {}\n");
        let manifest =
            create_checkpoint(&project, &store, &CheckpointCreateOptions::default()).unwrap();
        write(&project.root, "a.rs", b"changed\n");
        let preview = preview_restore(&project, &manifest.id).unwrap();

        // Tamper with the snapshot blob after the preview was computed.
        fs::write(
            project
                .checkpoints_dir
                .join(&manifest.id)
                .join("files/a.rs"),
            b"tampered",
        )
        .unwrap();
        let err = apply_restore(&project, &manifest.id, &preview).unwrap_err();
        assert!(matches!(err, KernError::Storage(_)));
        assert!(err.to_string().contains("does not match"));
        // Target was not overwritten.
        assert_eq!(fs::read(project.root.join("a.rs")).unwrap(), b"changed\n");
    }

    #[test]
    fn corrupt_manifest_is_reported_with_context() {
        let (_tmp, project, _store) = setup();
        let dir = project.checkpoints_dir.join("ckpt_broken12345");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("manifest.json"), "{ not json").unwrap();
        let err = list_checkpoints(&project).unwrap_err();
        assert!(matches!(err, KernError::Storage(_)));
        assert!(err.to_string().contains("ckpt_broken12345"));
    }
}
