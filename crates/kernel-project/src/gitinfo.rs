//! Read-only Git metadata parsing without external Git libraries or processes.
//!
//! KERNEL only needs to know where the repository is, which branch is checked
//! out, which commit `HEAD` points at and whether this is a linked worktree.
//! Commit history is never enumerated or summarized.

use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use kernel_core::Result;

/// Minimal observable Git baseline for a project root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitSummary {
    /// Branch name when `HEAD` is a symbolic ref under `refs/heads/`.
    pub branch: Option<String>,
    /// Resolved commit hash for `HEAD`, when it can be read from metadata.
    pub head: Option<String>,
    /// True when the repository uses a linked worktree (`commondir` present).
    pub is_worktree: bool,
}

/// Read Git metadata for `root` when a `.git` directory or `.git` file exists.
///
/// Returns `Ok(None)` when no `.git` entry is present or when it does not
/// resolve to a usable Git directory. Corrupt or partially readable metadata
/// yields a partial summary with `None` fields instead of an error.
pub fn read_git_summary(root: &Path) -> Result<Option<GitSummary>> {
    let dot_git = root.join(".git");
    let meta = match fs::metadata(&dot_git) {
        Ok(meta) => meta,
        Err(_) => return Ok(None),
    };

    let git_dir = if meta.is_dir() {
        dot_git
    } else if meta.is_file() {
        match resolve_git_file(root, &dot_git) {
            Some(dir) if dir.is_dir() => dir,
            _ => return Ok(None),
        }
    } else {
        return Ok(None);
    };

    let is_worktree = git_dir.join("commondir").is_file();
    let common_dir = if is_worktree {
        resolve_common_dir(&git_dir).unwrap_or_else(|| git_dir.clone())
    } else {
        git_dir.clone()
    };

    let mut branch = None;
    let mut head = None;

    if let Ok(raw) = fs::read_to_string(git_dir.join("HEAD")) {
        let trimmed = raw.trim();
        if let Some(rest) = trimmed.strip_prefix("ref:") {
            let ref_name = rest.trim();
            if is_safe_ref_name(ref_name) {
                branch = ref_name
                    .strip_prefix("refs/heads/")
                    .map(|name| name.to_string());
                head = resolve_ref(&git_dir, &common_dir, ref_name);
            }
        } else if is_hash(trimmed) {
            head = Some(trimmed.to_ascii_lowercase());
        }
    }

    Ok(Some(GitSummary {
        branch,
        head,
        is_worktree,
    }))
}

fn resolve_git_file(root: &Path, path: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(path).ok()?;
    let first_line = text.lines().next()?.trim();
    let target = first_line.strip_prefix("gitdir:")?.trim();
    if target.is_empty() {
        return None;
    }
    let target_path = PathBuf::from(target);
    if target_path.is_absolute() {
        Some(target_path)
    } else {
        Some(root.join(target_path))
    }
}

fn resolve_common_dir(git_dir: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(git_dir.join("commondir")).ok()?;
    let target = text.trim();
    if target.is_empty() {
        return None;
    }
    let target_path = PathBuf::from(target);
    if target_path.is_absolute() {
        Some(target_path)
    } else {
        Some(git_dir.join(target_path))
    }
}

/// Ref names read from `.git/HEAD` are used to build filesystem paths, so
/// reject anything that is not a plain `refs/...` name.
fn is_safe_ref_name(ref_name: &str) -> bool {
    if !ref_name.starts_with("refs/") || ref_name.contains('\\') || ref_name.contains('\0') {
        return false;
    }
    let path = Path::new(ref_name);
    path.components()
        .all(|component| matches!(component, Component::Normal(_)))
}

fn is_hash(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn resolve_ref(git_dir: &Path, common_dir: &Path, ref_name: &str) -> Option<String> {
    for base in [git_dir, common_dir] {
        if let Ok(raw) = fs::read_to_string(base.join(ref_name)) {
            let value = raw.trim();
            if is_hash(value) {
                return Some(value.to_ascii_lowercase());
            }
            // A symbolic ref file pointing at another ref is not expected for
            // HEAD's target in normal repositories; stop rather than loop.
            return None;
        }
    }
    for base in [git_dir, common_dir] {
        if let Some(hash) = lookup_packed_ref(&base.join("packed-refs"), ref_name) {
            return Some(hash);
        }
    }
    None
}

fn lookup_packed_ref(packed_refs: &Path, ref_name: &str) -> Option<String> {
    let text = fs::read_to_string(packed_refs).ok()?;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('^') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?;
        if name == ref_name && is_hash(hash) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn write(path: &Path, contents: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, contents).unwrap();
    }

    #[test]
    fn returns_none_without_dot_git() {
        let tmp = tempdir().unwrap();
        assert!(read_git_summary(tmp.path()).unwrap().is_none());
    }

    #[test]
    fn reads_branch_head_and_loose_ref() {
        let tmp = tempdir().unwrap();
        let hash = "0123456789abcdef0123456789abcdef01234567";
        write(&tmp.path().join(".git/HEAD"), "ref: refs/heads/main\n");
        write(
            &tmp.path().join(".git/refs/heads/main"),
            &format!("{hash}\n"),
        );

        let summary = read_git_summary(tmp.path()).unwrap().unwrap();
        assert_eq!(summary.branch.as_deref(), Some("main"));
        assert_eq!(summary.head.as_deref(), Some(hash));
        assert!(!summary.is_worktree);
    }

    #[test]
    fn resolves_ref_from_packed_refs() {
        let tmp = tempdir().unwrap();
        let hash = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let other = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        write(&tmp.path().join(".git/HEAD"), "ref: refs/heads/feature/x\n");
        write(
            &tmp.path().join(".git/packed-refs"),
            &format!(
                "# pack-refs with: peeled fully-peeled sorted\n{other} refs/heads/main\n{hash} refs/heads/feature/x\n^{other}\n"
            ),
        );

        let summary = read_git_summary(tmp.path()).unwrap().unwrap();
        assert_eq!(summary.branch.as_deref(), Some("feature/x"));
        assert_eq!(summary.head.as_deref(), Some(hash));
    }

    #[test]
    fn reads_detached_head() {
        let tmp = tempdir().unwrap();
        let hash = "1234567890abcdef1234567890abcdef12345678";
        write(&tmp.path().join(".git/HEAD"), &format!("{hash}\n"));

        let summary = read_git_summary(tmp.path()).unwrap().unwrap();
        assert_eq!(summary.branch, None);
        assert_eq!(summary.head.as_deref(), Some(hash));
    }

    #[test]
    fn follows_git_file_and_commondir_for_worktree() {
        let tmp = tempdir().unwrap();
        let main_git = tmp.path().join("repo/.git");
        let hash = "fedcba9876543210fedcba9876543210fedcba98";
        write(&main_git.join("HEAD"), "ref: refs/heads/main\n");
        write(&main_git.join("refs/heads/main"), &format!("{hash}\n"));
        write(&main_git.join("worktrees/wt/commondir"), "../..\n");
        write(
            &main_git.join("worktrees/wt/HEAD"),
            "ref: refs/heads/wt-branch\n",
        );
        write(
            &main_git.join("worktrees/wt/refs/heads/wt-branch"),
            &format!("{hash}\n"),
        );

        let worktree = tmp.path().join("wt");
        fs::create_dir_all(&worktree).unwrap();
        fs::write(worktree.join(".git"), "gitdir: ../repo/.git/worktrees/wt\n").unwrap();

        let summary = read_git_summary(&worktree).unwrap().unwrap();
        assert_eq!(summary.branch.as_deref(), Some("wt-branch"));
        assert_eq!(summary.head.as_deref(), Some(hash));
        assert!(summary.is_worktree);
    }

    #[test]
    fn corrupt_metadata_returns_partial_summary() {
        let tmp = tempdir().unwrap();
        write(&tmp.path().join(".git/HEAD"), "not a valid head\n");
        let summary = read_git_summary(tmp.path()).unwrap().unwrap();
        assert_eq!(summary.branch, None);
        assert_eq!(summary.head, None);
        assert!(!summary.is_worktree);

        let other = tempdir().unwrap();
        write(&other.path().join(".git"), "garbage\n");
        assert!(read_git_summary(other.path()).unwrap().is_none());
    }

    #[test]
    fn rejects_escaping_ref_names() {
        let tmp = tempdir().unwrap();
        write(&tmp.path().join(".git/HEAD"), "ref: refs/../../outside\n");
        let summary = read_git_summary(tmp.path()).unwrap().unwrap();
        assert_eq!(summary.branch, None);
        assert_eq!(summary.head, None);
    }
}
