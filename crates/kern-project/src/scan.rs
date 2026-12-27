//! Filesystem scanning, classification and incremental index diffing.
//!
//! The indexer never reads contents of sensitive paths (`.env`, keys,
//! credentials) and skips binaries and oversized files. Unchanged files are
//! not rewritten in storage.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::time::{Instant, UNIX_EPOCH};

use globset::{Glob, GlobMatcher};
use walkdir::WalkDir;

use kern_core::config::ProjectConfig;
use kern_core::ids::sha256_hex;
use kern_core::models::{FileToIndex, IndexedFile};
use kern_core::paths::ProjectPaths;
use kern_core::{KernError, Result};

/// Directories that are always skipped, in addition to hidden system entries
/// and the project's configured excludes / root `.gitignore`.
pub const DEFAULT_SKIPPED_DIRS: &[&str] = &[
    ".git",
    ".kern",
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    "vendor",
    ".venv",
    "venv",
    "__pycache__",
    ".next",
    ".nuxt",
    ".svelte-kit",
    ".turbo",
    ".cache",
    ".idea",
    ".gradle",
    "coverage",
    "bin",
    "obj",
    ".vs",
];

const SYSTEM_HIDDEN_NAMES: &[&str] = &[
    ".ds_store",
    "thumbs.db",
    "desktop.ini",
    "ehthumbs.db",
    ".spotlight-v100",
    ".trashes",
    ".fseventsd",
    "$recycle.bin",
    "system volume information",
];

/// Maximum number of bytes inspected for NUL bytes when detecting binaries.
const BINARY_PROBE_BYTES: usize = 8192;

/// A text file successfully read and classified during a scan.
#[derive(Debug, Clone, PartialEq)]
pub struct ScannedFile {
    pub path: String,
    pub sha256: String,
    pub size: i64,
    pub mtime_ms: Option<i64>,
    pub language: Option<String>,
    pub category: String,
    pub line_count: i64,
    pub summary: Option<String>,
    /// Decoded text (lossy for non-UTF-8 bytes) used for manifest and test
    /// signal extraction during reconstruction. Never persisted to storage.
    pub content: String,
}

impl ScannedFile {
    /// Convert into the storage record shape (without the file content).
    pub fn to_file_to_index(&self) -> FileToIndex {
        FileToIndex {
            path: self.path.clone(),
            sha256: self.sha256.clone(),
            size: self.size,
            mtime_ms: self.mtime_ms,
            language: self.language.clone(),
            category: self.category.clone(),
            line_count: self.line_count,
            summary: self.summary.clone(),
        }
    }
}

/// Result of scanning a project directory.
#[derive(Debug, Clone, Default)]
pub struct ScanOutput {
    /// Indexable text files sorted by project-relative path.
    pub files: Vec<ScannedFile>,
    /// Number of files or entries skipped (sensitive, binary, oversized,
    /// excluded, unreadable).
    pub skipped: usize,
    /// New or changed files left unread because the scan ran out of time.
    pub unread: usize,
}

#[derive(Debug, Clone)]
struct ExcludeRule {
    matcher: GlobMatcher,
    match_name: bool,
    dir_only: bool,
    dir_prune: Option<GlobMatcher>,
}

#[derive(Debug, Clone, Default)]
struct ExcludeSet {
    rules: Vec<ExcludeRule>,
}

impl ExcludeSet {
    fn add_pattern(&mut self, raw: &str, from_gitignore: bool) {
        let normalized = raw.trim().replace('\\', "/");
        if normalized.is_empty() {
            return;
        }
        if from_gitignore && (normalized.starts_with('#') || normalized.starts_with('!')) {
            return;
        }
        let mut pattern = normalized.as_str();
        if let Some(rest) = pattern.strip_prefix("./") {
            pattern = rest;
        }
        let anchored = pattern.starts_with('/');
        if let Some(rest) = pattern.strip_prefix('/') {
            pattern = rest;
        }
        let mut dir_only = false;
        if let Some(rest) = pattern.strip_suffix('/') {
            dir_only = true;
            pattern = rest;
        }
        if pattern.is_empty() {
            return;
        }
        let match_name = !anchored && !pattern.contains('/');
        let Ok(glob) = Glob::new(pattern) else {
            // Invalid .gitignore patterns are skipped conservatively; config
            // patterns are validated earlier by `ProjectConfig::validate`.
            return;
        };
        let dir_prune = pattern
            .strip_suffix("/**")
            .filter(|prefix| !prefix.is_empty())
            .and_then(|prefix| Glob::new(prefix).ok())
            .map(|glob| glob.compile_matcher());
        self.rules.push(ExcludeRule {
            matcher: glob.compile_matcher(),
            match_name,
            dir_only,
            dir_prune,
        });
    }

    fn is_excluded(&self, rel: &str, name: &str, is_dir: bool) -> bool {
        self.rules.iter().any(|rule| {
            if rule.dir_only && !is_dir {
                return false;
            }
            if rule.matcher.is_match(rel) {
                return true;
            }
            if rule.match_name && rule.matcher.is_match(name) {
                return true;
            }
            if is_dir {
                if let Some(prune) = &rule.dir_prune {
                    if prune.is_match(rel) || (rule.match_name && prune.is_match(name)) {
                        return true;
                    }
                }
            }
            false
        })
    }
}

fn build_exclude_set(root: &Path, config: &ProjectConfig) -> ExcludeSet {
    let mut set = ExcludeSet::default();
    for pattern in &config.indexing.exclude {
        set.add_pattern(pattern, false);
    }
    if let Ok(text) = fs::read_to_string(root.join(".gitignore")) {
        for line in text.lines() {
            set.add_pattern(line, true);
        }
    }
    set
}

fn is_builtin_skipped_dir(name: &str) -> bool {
    DEFAULT_SKIPPED_DIRS
        .iter()
        .any(|dir| dir.eq_ignore_ascii_case(name))
}

fn is_system_hidden(name: &str) -> bool {
    SYSTEM_HIDDEN_NAMES
        .iter()
        .any(|hidden| hidden.eq_ignore_ascii_case(name))
}

/// Scan the project root and return all indexable text files.
pub fn scan_project(project: &ProjectPaths, config: &ProjectConfig) -> Result<ScanOutput> {
    scan_project_inner(project, config, None, true, None)
}

/// Incremental scan used by refresh.
///
/// When `force_full` is false, files whose recorded size and mtime match an
/// existing index entry skip content hashing (their stored SHA-256 is reused)
/// and only read enough content to preserve global test-marker signals and
/// crate manifest metadata. Any content or metadata change triggers a full
/// read and hash. `force_full` always reads and hashes every file (used by
/// knowledge rebuilds and symbol backfills).
pub(crate) fn scan_project_incremental(
    project: &ProjectPaths,
    config: &ProjectConfig,
    existing: &[IndexedFile],
    force_full: bool,
    deadline: Option<Instant>,
) -> Result<ScanOutput> {
    scan_project_inner(project, config, Some(existing), force_full, deadline)
}

fn scan_project_inner(
    project: &ProjectPaths,
    config: &ProjectConfig,
    existing: Option<&[IndexedFile]>,
    force_full: bool,
    deadline: Option<Instant>,
) -> Result<ScanOutput> {
    if !project.root.is_dir() {
        return Err(KernError::ProjectNotFound(project.root.clone()));
    }

    let excludes = build_exclude_set(&project.root, config);
    let follow_links = config.indexing.follow_symlinks;
    let max_file_bytes = config.indexing.max_file_bytes;
    let root = project.root.as_path();
    let canonical_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let cache: Option<HashMap<&str, &IndexedFile>> = if force_full {
        None
    } else {
        existing.map(|files| {
            files
                .iter()
                .map(|file| (file.path.as_str(), file))
                .collect()
        })
    };

    let walker = WalkDir::new(root)
        .follow_links(follow_links)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|entry| {
            if entry.depth() == 0 {
                return true;
            }
            // Never read through symlinks/reparse points unless explicitly
            // enabled, and even then only when they resolve inside the project.
            // While links are followed, `file_type` describes the target.
            if entry.path_is_symlink() {
                if !follow_links {
                    return false;
                }
                match fs::canonicalize(entry.path()) {
                    Ok(canonical) if canonical.starts_with(&canonical_root) => {}
                    _ => return false,
                }
            }
            let Some(name) = entry.file_name().to_str() else {
                return false;
            };
            let is_dir = entry.file_type().is_dir();
            let has_excludes = !excludes.rules.is_empty();
            let rel = if has_excludes {
                match relative_path_string(root, entry.path()) {
                    Some(rel) => rel,
                    None => return false,
                }
            } else {
                String::new()
            };
            if is_dir {
                // Validate directory resolution once per directory (including
                // junctions/reparse points), instead of canonicalizing every
                // file in the tree.
                if !entry.file_type().is_symlink() {
                    match fs::canonicalize(entry.path()) {
                        Ok(canonical) if canonical.starts_with(&canonical_root) => {}
                        _ => return false,
                    }
                }
                return !(is_builtin_skipped_dir(name)
                    || is_system_hidden(name)
                    || (has_excludes && excludes.is_excluded(&rel, name, true)));
            }
            !(is_system_hidden(name)
                || name == ".git"
                || name == ".kern"
                || (has_excludes && excludes.is_excluded(&rel, name, false)))
        });

    let mut output = ScanOutput::default();
    let mut read_any = false;
    for entry in walker {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => {
                output.skipped += 1;
                continue;
            }
        };
        if entry.file_type().is_dir() {
            continue;
        }
        let Some(rel) = relative_path_string(root, entry.path()) else {
            continue;
        };
        if rel.is_empty() {
            continue;
        }

        // Sensitive paths are never opened. Classification happens on the path
        // only, before any content is read.
        if kern_security::is_sensitive_path(&rel) {
            output.skipped += 1;
            continue;
        }

        let meta = match fs::metadata(entry.path()) {
            Ok(meta) => meta,
            Err(_) => {
                output.skipped += 1;
                continue;
            }
        };
        if !meta.is_file() {
            continue;
        }
        if meta.len() > max_file_bytes {
            output.skipped += 1;
            continue;
        }
        let mtime_ms = meta
            .modified()
            .ok()
            .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
            .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX));

        let cached = cache
            .as_ref()
            .and_then(|files| files.get(rel.as_str()).copied())
            .filter(|previous| {
                previous.size == meta.len() as i64
                    && previous.mtime_ms.is_some()
                    && previous.mtime_ms == mtime_ms
            });
        if let Some(previous) = cached {
            let mut content = String::new();
            if is_crate_manifest_path(&rel) {
                match fs::read(entry.path()) {
                    Ok(bytes) => content = String::from_utf8_lossy(&bytes).into_owned(),
                    Err(_) => {
                        output.skipped += 1;
                        continue;
                    }
                }
            } else if language_uses_test_markers(previous.language.as_deref()) {
                if let Some(stored) = previous.summary.as_deref() {
                    if !stored.is_empty() {
                        content = stored.to_string();
                    }
                } else {
                    // Records created before marker summaries were stored fall
                    // back to reading the file so signals stay accurate.
                    match fs::read(entry.path()) {
                        Ok(bytes) => {
                            if let Some(token) =
                                cached_test_marker(previous.language.as_deref(), &bytes)
                            {
                                content = token.to_string();
                            }
                        }
                        Err(_) => {
                            output.skipped += 1;
                            continue;
                        }
                    }
                }
            }
            output.files.push(ScannedFile {
                path: rel,
                sha256: previous.sha256.clone(),
                size: meta.len() as i64,
                mtime_ms,
                language: previous.language.clone(),
                category: previous.category.clone(),
                line_count: previous.line_count,
                summary: previous.summary.clone(),
                content,
            });
            continue;
        }

        // Reading is the slow part (a cold disk or a virus scanner can take
        // tens of milliseconds per file). One file is always read, so every
        // call makes progress.
        if read_any && deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            output.unread += 1;
            continue;
        }
        read_any = true;
        let bytes = match fs::read(entry.path()) {
            Ok(bytes) => bytes,
            Err(_) => {
                output.skipped += 1;
                continue;
            }
        };
        if bytes.len() as u64 > max_file_bytes {
            output.skipped += 1;
            continue;
        }
        if bytes.iter().take(BINARY_PROBE_BYTES).any(|byte| *byte == 0) {
            output.skipped += 1;
            continue;
        }

        let content = String::from_utf8_lossy(&bytes).into_owned();
        let language = language_for_path(&rel);
        let category = categorize_file(&rel);
        let line_count = content.lines().count() as i64;
        let summary = if category == "docs" && language.as_deref() == Some("markdown") {
            markdown_heading_summary(&content)
        } else if language_uses_test_markers(language.as_deref()) {
            // Store the marker signal (or an empty string for "none") so
            // unchanged refreshes can preserve global test signals without
            // reopening and scanning every source file.
            Some(
                cached_test_marker(language.as_deref(), &bytes)
                    .unwrap_or("")
                    .to_string(),
            )
        } else {
            None
        };

        output.files.push(ScannedFile {
            path: rel,
            sha256: sha256_hex(&bytes),
            size: bytes.len() as i64,
            mtime_ms,
            language,
            category,
            line_count,
            summary,
            content,
        });
    }

    output.files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(output)
}

fn relative_path_string(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    let mut out = String::new();
    for component in rel.components() {
        let part = component.as_os_str().to_str()?;
        if !out.is_empty() {
            out.push('/');
        }
        out.push_str(part);
    }
    Some(out)
}

fn is_crate_manifest_path(rel: &str) -> bool {
    let mut segments = rel.split('/');
    matches!(
        (
            segments.next(),
            segments.next(),
            segments.next(),
            segments.next()
        ),
        (Some("crates"), Some(dir), Some("Cargo.toml"), None) if !dir.is_empty()
    )
}

fn language_uses_test_markers(language: Option<&str>) -> bool {
    matches!(
        language,
        Some("rust" | "javascript" | "typescript" | "tsx" | "python" | "go")
    )
}

fn cached_test_marker(language: Option<&str>, bytes: &[u8]) -> Option<&'static str> {
    let contains = |needle: &[u8]| {
        !needle.is_empty() && bytes.windows(needle.len()).any(|window| window == needle)
    };
    match language? {
        "rust" if contains(b"#[test]") || contains(b"#[cfg(test)]") => Some("#[test]"),
        "javascript" | "typescript" | "tsx" if contains(b"describe(") || contains(b"test(") => {
            Some("test(")
        }
        "python" if contains(b"def test_") => Some("def test_"),
        "go" if contains(b"func Test") => Some("func Test"),
        _ => None,
    }
}

/// Compute the new/updated/removed file sets between the scanned files and the
/// existing indexed records. Unchanged paths are not included in any set.
#[derive(Debug, Clone, Default)]
pub struct FileDiff<'a> {
    pub new_files: Vec<&'a ScannedFile>,
    pub changed_files: Vec<(&'a ScannedFile, &'a IndexedFile)>,
    pub unchanged_files: Vec<(&'a ScannedFile, &'a IndexedFile)>,
    /// Paths that exist in storage but are no longer on disk, sorted.
    pub removed_paths: Vec<String>,
}

/// Diff scanned files against indexed records by SHA-256.
pub fn diff_files<'a>(scanned: &'a [ScannedFile], existing: &'a [IndexedFile]) -> FileDiff<'a> {
    let mut diff = FileDiff::default();
    let existing_by_path: std::collections::HashMap<&str, &IndexedFile> = existing
        .iter()
        .map(|file| (file.path.as_str(), file))
        .collect();
    let mut scanned_paths: HashSet<&str> = HashSet::with_capacity(scanned.len());

    for file in scanned {
        scanned_paths.insert(file.path.as_str());
        match existing_by_path.get(file.path.as_str()) {
            None => diff.new_files.push(file),
            Some(previous) if previous.sha256 != file.sha256 => {
                diff.changed_files.push((file, previous));
            }
            Some(previous) => diff.unchanged_files.push((file, previous)),
        }
    }

    let mut removed: Vec<String> = existing
        .iter()
        .filter(|file| !scanned_paths.contains(file.path.as_str()))
        .map(|file| file.path.clone())
        .collect();
    removed.sort();
    diff.removed_paths = removed;
    diff
}

fn extension_of(filename_lower: &str) -> Option<&str> {
    let (stem, ext) = filename_lower.rsplit_once('.')?;
    if stem.is_empty() || ext.is_empty() {
        return None;
    }
    Some(ext)
}

/// Map a project-relative path to a lowercase language identifier.
///
/// Returns `None` for unknown extensions and files without an extension.
pub fn language_for_path(path: &str) -> Option<String> {
    let normalized_owned;
    let normalized: &str = if path.contains('\\') {
        normalized_owned = path.replace('\\', "/");
        &normalized_owned
    } else {
        path
    };
    let name = normalized.rsplit('/').next().unwrap_or(normalized);
    let lower = name.to_ascii_lowercase();
    if lower == "dockerfile" || lower.starts_with("dockerfile.") {
        return Some("dockerfile".to_string());
    }
    let ext = extension_of(&lower)?;
    let language = match ext {
        "rs" => "rust",
        "ts" => "typescript",
        "tsx" => "tsx",
        "js" | "mjs" | "cjs" | "jsx" => "javascript",
        "py" => "python",
        "go" => "go",
        "java" => "java",
        "kt" | "kts" => "kotlin",
        "c" => "c",
        "h" => "c_header",
        "cpp" | "cc" | "cxx" | "hpp" => "cpp",
        "cs" => "csharp",
        "rb" => "ruby",
        "php" => "php",
        "swift" => "swift",
        "sh" | "bash" | "zsh" => "shell",
        "ps1" => "powershell",
        "sql" => "sql",
        "md" | "mdx" => "markdown",
        "json" | "jsonc" => "json",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "xml" => "xml",
        "html" | "htm" => "html",
        "css" | "scss" | "less" => "css",
        "vue" => "vue",
        "svelte" => "svelte",
        "proto" => "protobuf",
        "prisma" => "prisma",
        "lua" => "lua",
        "dart" => "dart",
        "scala" => "scala",
        "r" => "r",
        "ex" | "exs" => "elixir",
        "hs" => "haskell",
        "tf" => "terraform",
        "txt" => "text",
        _ => return None,
    };
    Some(language.to_string())
}

const SOURCE_LANGUAGES: &[&str] = &[
    "rust",
    "typescript",
    "tsx",
    "javascript",
    "python",
    "go",
    "java",
    "kotlin",
    "c",
    "c_header",
    "cpp",
    "csharp",
    "ruby",
    "php",
    "swift",
    "shell",
    "powershell",
    "lua",
    "dart",
    "scala",
    "r",
    "elixir",
    "haskell",
    "terraform",
    "vue",
    "svelte",
    "html",
    "css",
];

const MANIFEST_FILENAMES: &[&str] = &[
    "cargo.toml",
    "package.json",
    "pyproject.toml",
    "setup.py",
    "setup.cfg",
    "pipfile",
    "go.mod",
    // `go.sum` is listed as both manifest and lock in the specification; the
    // documented priority (manifest > lock) classifies it as a manifest.
    "go.sum",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "settings.gradle",
    "gemfile",
    "composer.json",
    "mix.exs",
    "pubspec.yaml",
    "package.swift",
    "deno.json",
    "deno.jsonc",
];

const LOCK_FILENAMES: &[&str] = &[
    "cargo.lock",
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "poetry.lock",
    "gemfile.lock",
    "composer.lock",
    "uv.lock",
    "bun.lockb",
    "bun.lock",
    "pipfile.lock",
];

const ASSET_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "tif", "tiff", "svg", "woff", "woff2",
    "ttf", "otf", "eot", "mp3", "wav", "ogg", "flac", "m4a", "mp4", "mov", "webm", "avi", "mkv",
];

/// Classify a project-relative path into an index category.
///
/// Priority: manifest > lock > test > docs > schema > config > source >
/// asset > other.
pub fn categorize_file(path: &str) -> String {
    let normalized_owned;
    let normalized: &str = if path.contains('\\') {
        normalized_owned = path.replace('\\', "/");
        &normalized_owned
    } else {
        path
    };
    let mut filename_raw = "";
    let mut test_segment = false;
    let mut has_migrations = false;
    for segment in normalized.split('/').filter(|segment| !segment.is_empty()) {
        filename_raw = segment;
        if segment.eq_ignore_ascii_case("test")
            || segment.eq_ignore_ascii_case("tests")
            || segment.eq_ignore_ascii_case("spec")
            || segment.eq_ignore_ascii_case("__tests__")
        {
            test_segment = true;
        }
        if segment.eq_ignore_ascii_case("migrations") {
            has_migrations = true;
        }
    }
    if filename_raw.is_empty() {
        return "other".to_string();
    }
    let filename = filename_raw.to_ascii_lowercase();
    let filename = filename.as_str();
    let ext = extension_of(filename);

    // manifest
    let is_manifest = MANIFEST_FILENAMES.contains(&filename)
        || (filename.starts_with("requirements") && filename.ends_with(".txt"))
        || matches!(ext, Some("csproj" | "sln" | "fsproj"));
    if is_manifest {
        return "manifest".to_string();
    }

    // lock
    if LOCK_FILENAMES.contains(&filename) {
        return "lock".to_string();
    }

    // test
    let stem = filename
        .rsplit_once('.')
        .map(|(stem, _)| stem)
        .unwrap_or(filename);
    let test_name = matches!(stem, "test" | "spec")
        || stem.ends_with("_test")
        || stem.starts_with("test_")
        || stem.starts_with("spec_")
        || filename.contains(".test.")
        || filename.contains(".spec.")
        || filename.starts_with("test.")
        || filename.starts_with("spec.");
    if test_segment || test_name {
        return "test".to_string();
    }

    // docs
    let is_docs =
        matches!(ext, Some("md" | "mdx" | "txt" | "rst" | "adoc")) || is_doc_basename(filename);
    if is_docs {
        return "docs".to_string();
    }

    // schema
    if matches!(ext, Some("sql" | "proto" | "prisma")) || has_migrations {
        return "schema".to_string();
    }

    // config
    let is_dotfile = filename.starts_with('.') && filename.len() > 1;
    let is_config_name = filename == "dockerfile"
        || filename.starts_with("dockerfile.")
        || filename.starts_with("docker-compose")
        || matches!(
            filename,
            "makefile" | "justfile" | "procfile" | "rakefile" | "gnumakefile" | "cmakelists.txt"
        );
    if matches!(
        ext,
        Some("toml" | "yaml" | "yml" | "json" | "jsonc" | "ini" | "cfg" | "conf" | "env")
    ) || is_dotfile
        || is_config_name
    {
        return "config".to_string();
    }

    // source
    if let Some(language) = language_for_path(normalized) {
        if SOURCE_LANGUAGES.contains(&language.as_str()) {
            return "source".to_string();
        }
    }

    // asset
    if let Some(ext) = ext {
        if ASSET_EXTENSIONS.contains(&ext) {
            return "asset".to_string();
        }
    }

    "other".to_string()
}

fn is_doc_basename(filename_lower: &str) -> bool {
    let upper = filename_lower.to_ascii_uppercase();
    for base in ["LICENSE", "LICENCE", "README", "CHANGELOG", "CONTRIBUTING"] {
        if upper == base
            || upper.starts_with(&format!("{base}."))
            || upper.starts_with(&format!("{base}-"))
            || upper.starts_with(&format!("{base}_"))
        {
            return true;
        }
    }
    false
}

/// First non-empty Markdown ATX heading, truncated to 120 characters.
fn markdown_heading_summary(content: &str) -> Option<String> {
    let mut in_fence = false;
    for line in content.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('#') {
            if !(rest.is_empty() || rest.starts_with('#') || rest.starts_with(' ')) {
                continue;
            }
            let text = rest.trim_start_matches('#').trim();
            if !text.is_empty() {
                return Some(text.chars().take(120).collect());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn write(root: &Path, rel: &str, contents: &[u8]) {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, contents).unwrap();
    }

    #[test]
    fn language_detection_is_case_insensitive() {
        assert_eq!(language_for_path("src/main.RS").as_deref(), Some("rust"));
        assert_eq!(language_for_path("a/b.tsx").as_deref(), Some("tsx"));
        assert_eq!(
            language_for_path("Dockerfile").as_deref(),
            Some("dockerfile")
        );
        assert_eq!(language_for_path("src/lib.h").as_deref(), Some("c_header"));
        assert_eq!(language_for_path("Makefile"), None);
        assert_eq!(language_for_path("LICENSE"), None);
    }

    #[test]
    fn categories_follow_priority() {
        assert_eq!(categorize_file("Cargo.toml"), "manifest");
        assert_eq!(categorize_file("requirements-dev.txt"), "manifest");
        assert_eq!(categorize_file("Cargo.lock"), "lock");
        assert_eq!(categorize_file("tests/basic.rs"), "test");
        assert_eq!(categorize_file("src/foo_test.go"), "test");
        assert_eq!(categorize_file("web/app.test.ts"), "test");
        assert_eq!(categorize_file("README.md"), "docs");
        assert_eq!(categorize_file("LICENSE"), "docs");
        assert_eq!(categorize_file("migrations/0001_init.sql"), "schema");
        assert_eq!(categorize_file("src/schema.sql"), "schema");
        assert_eq!(categorize_file(".gitignore"), "config");
        assert_eq!(categorize_file("Dockerfile"), "config");
        assert_eq!(categorize_file("docker-compose.yml"), "config");
        assert_eq!(categorize_file("src/main.rs"), "source");
        assert_eq!(categorize_file("assets/logo.svg"), "asset");
        assert_eq!(categorize_file("notes.bin"), "other");
    }

    #[test]
    fn scan_skips_builtin_excludes_sensitive_binary_and_large_files() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        write(root, "README.md", b"# Demo\n\nHello\n");
        write(root, "src/main.rs", b"fn main() {}\n");
        write(root, ".env", b"API_KEY=secret-value-123\n");
        write(root, "node_modules/x.js", b"console.log(1)\n");
        write(root, "target/debug/a.rs", b"fn x() {}\n");
        write(root, "ignored.log", b"log\n");
        write(root, "sub/ignored.log", b"log\n");
        write(root, "binary.dat", b"abc\0def");
        write(root, "big.txt", &vec![b'a'; 2048]);
        write(root, "custom.skip", b"fn skip() {}\n");
        write(
            root,
            ".gitignore",
            b"*.log\n!keep.log\n# comment\ncustom.skip\n",
        );
        write(root, ".DS_Store", b"junk");

        let project = ProjectPaths::new(root);
        let mut config = ProjectConfig::default();
        config.indexing.max_file_bytes = 1024;
        let output = scan_project(&project, &config).unwrap();
        let paths: Vec<&str> = output.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, vec![".gitignore", "README.md", "src/main.rs"]);
        // Skipped counter covers sensitive, binary, oversized and unreadable
        // files; built-in/excluded paths are pruned before inspection.
        assert_eq!(output.skipped, 3);

        let readme = &output.files[1];
        assert_eq!(readme.category, "docs");
        assert_eq!(readme.language.as_deref(), Some("markdown"));
        assert_eq!(readme.summary.as_deref(), Some("Demo"));
        assert_eq!(readme.line_count, 3);
        assert_eq!(readme.size, 14);
    }

    #[test]
    fn config_exclude_matches_names_and_directory_trees() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        write(root, "src/main.rs", b"fn main() {}\n");
        write(root, "src/generated.rs", b"// gen\n");
        write(root, "docs/guide.md", b"# Guide\n");
        write(root, "nested/docs/a.md", b"# A\n");
        write(root, "scratch/tmp.txt", b"tmp\n");

        let project = ProjectPaths::new(root);
        let mut config = ProjectConfig::default();
        config.indexing.exclude = vec![
            "*.generated.rs".into(),
            "generated.rs".into(),
            "**/docs/**".into(),
            "scratch/".into(),
        ];
        let output = scan_project(&project, &config).unwrap();
        let paths: Vec<&str> = output.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, vec!["src/main.rs"]);
    }

    #[test]
    fn scan_never_reads_through_symlinks_outside_project() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tmp.path().join("outside");
        let root = tmp.path().join("project");
        fs::create_dir_all(&outside).unwrap();
        fs::create_dir_all(&root).unwrap();
        fs::write(outside.join("secret.txt"), b"outside secret content\n").unwrap();
        write(&root, "src/main.rs", b"fn main() {}\n");
        let link_ok = {
            #[cfg(windows)]
            {
                std::os::windows::fs::symlink_file(
                    outside.join("secret.txt"),
                    root.join("leak.txt"),
                )
                .is_ok()
                    && std::os::windows::fs::symlink_dir(&outside, root.join("linkdir")).is_ok()
            }
            #[cfg(not(windows))]
            {
                std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("leak.txt"))
                    .is_ok()
                    && std::os::unix::fs::symlink(&outside, root.join("linkdir")).is_ok()
            }
        };
        if !link_ok {
            return;
        }
        let project = ProjectPaths::new(&root);
        let mut config = ProjectConfig::default();
        config.indexing.follow_symlinks = false;
        let output = scan_project(&project, &config).unwrap();
        let paths: Vec<&str> = output.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, vec!["src/main.rs"]);

        // Even with follow_symlinks enabled, escapes outside the project root
        // must never be indexed.
        config.indexing.follow_symlinks = true;
        let output = scan_project(&project, &config).unwrap();
        let paths: Vec<&str> = output.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, vec!["src/main.rs"]);
    }

    #[test]
    fn markdown_summary_ignores_fenced_code() {
        let content = "```sh\n# not a heading\n```\n\n## Real heading  \nbody\n";
        assert_eq!(
            markdown_heading_summary(content).as_deref(),
            Some("Real heading")
        );
        assert_eq!(markdown_heading_summary("#hashtag\n"), None);
    }

    #[test]
    fn incremental_scan_reuses_stored_hash_but_full_scan_rehashes() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        write(root, "src/main.ts", b"export function one() {}\n");
        let project = ProjectPaths::new(root);
        let config = ProjectConfig::default();
        let initial = scan_project(&project, &config).unwrap().files;
        let file = &initial[0];
        let existing = IndexedFile {
            path: file.path.clone(),
            // Simulate a stale cached hash with matching size and mtime.
            sha256: "cached-hash".into(),
            size: file.size,
            mtime_ms: file.mtime_ms,
            language: file.language.clone(),
            category: file.category.clone(),
            line_count: file.line_count,
            summary: file.summary.clone(),
            last_indexed_at: "2026-01-01T00:00:00Z".into(),
        };

        let incremental = scan_project_incremental(
            &project,
            &config,
            std::slice::from_ref(&existing),
            false,
            None,
        )
        .unwrap()
        .files;
        assert_eq!(incremental[0].sha256, "cached-hash");
        assert_eq!(incremental[0].content, "");

        let forced = scan_project_incremental(&project, &config, &[existing], true, None)
            .unwrap()
            .files;
        assert_eq!(forced[0].sha256, file.sha256);
        assert_eq!(forced[0].content, file.content);
    }
}
