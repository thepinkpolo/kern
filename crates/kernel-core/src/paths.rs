//! Filesystem layout helpers for machine-level and project-level data.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{KernelError, Result};
use crate::{DB_RELATIVE_PATH, KERNEL_DIR};

/// Machine-level paths under `~/.kernel` (override with `KERNEL_HOME`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KernelPaths {
    pub home: PathBuf,
}

impl KernelPaths {
    /// Resolve the machine-level KERNEL home.
    pub fn resolve() -> Result<Self> {
        if let Some(custom) = env::var_os("KERNEL_HOME").filter(|v| !v.is_empty()) {
            let path = PathBuf::from(custom);
            let home = if path.is_absolute() {
                path
            } else {
                env::current_dir()?.join(path)
            };
            return Ok(Self { home });
        }
        let base = directories::BaseDirs::new().ok_or_else(|| {
            KernelError::Config(
                "could not determine the user home directory; set KERNEL_HOME".into(),
            )
        })?;
        Ok(Self {
            home: base.home_dir().join(KERNEL_DIR),
        })
    }

    pub fn with_home(home: impl Into<PathBuf>) -> Self {
        Self { home: home.into() }
    }

    pub fn registry(&self) -> PathBuf {
        self.home.join("registry.json")
    }

    pub fn global_config(&self) -> PathBuf {
        self.home.join("config.toml")
    }

    pub fn ensure_home(&self) -> Result<()> {
        fs::create_dir_all(&self.home)?;
        Ok(())
    }
}

/// Paths inside a single initialized project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectPaths {
    pub root: PathBuf,
    pub kernel_dir: PathBuf,
    pub config: PathBuf,
    pub state_dir: PathBuf,
    pub db: PathBuf,
    pub exports_dir: PathBuf,
    pub checkpoints_dir: PathBuf,
    pub plugins_dir: PathBuf,
}

impl ProjectPaths {
    /// Build the path set for a project root (does not touch the filesystem).
    pub fn new(root: impl AsRef<Path>) -> Self {
        let root = absolutize(root.as_ref());
        let kernel_dir = root.join(KERNEL_DIR);
        Self {
            config: kernel_dir.join("config.toml"),
            state_dir: kernel_dir.join("state"),
            db: kernel_dir.join(DB_RELATIVE_PATH),
            exports_dir: kernel_dir.join("exports"),
            checkpoints_dir: kernel_dir.join("checkpoints"),
            plugins_dir: kernel_dir.join("plugins"),
            kernel_dir,
            root,
        }
    }

    /// Whether this project has the minimum KERNEL layout on disk.
    pub fn is_initialized(&self) -> bool {
        self.kernel_dir.is_dir()
    }

    /// Walk upwards from `start` to locate an initialized project.
    pub fn discover(start: &Path) -> Result<Option<Self>> {
        let mut current = absolutize(start);
        loop {
            let candidate = Self::new(&current);
            if candidate.is_initialized() {
                return Ok(Some(candidate));
            }
            if !current.pop() {
                return Ok(None);
            }
        }
    }

    /// Walk upwards and return an error when no initialized project is found.
    pub fn discover_or_err(start: &Path) -> Result<Self> {
        Self::discover(start)?
            .ok_or_else(|| KernelError::NotInitialized(absolutize(start)))
    }

    /// Convert an absolute (or project-relative) path into a normalized
    /// project-relative path using forward slashes.
    pub fn relative_string(&self, path: &Path) -> String {
        let rel = match path.strip_prefix(&self.root) {
            Ok(rel) => rel.to_path_buf(),
            Err(_) => path.to_path_buf(),
        };
        rel.to_string_lossy().replace('\\', "/")
    }
}

/// Make a path absolute without requiring it to exist. On Windows this does
/// not add the `\\?\` verbatim prefix, keeping output readable.
pub fn absolutize(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

/// Compare two paths for equality, using canonicalization when both exist.
pub fn paths_equal(a: &Path, b: &Path) -> bool {
    if let (Ok(ca), Ok(cb)) = (fs::canonicalize(a), fs::canonicalize(b)) {
        return ca == cb;
    }
    let a = absolutize(a);
    let b = absolutize(b);
    if cfg!(windows) {
        a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
    } else {
        a == b
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn discovers_project_from_nested_directory() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("project");
        fs::create_dir_all(root.join(".kernel")).unwrap();
        let nested = root.join("a/b/c");
        fs::create_dir_all(&nested).unwrap();

        let found = ProjectPaths::discover(&nested).unwrap().unwrap();
        assert_eq!(found.root, root);
        assert_eq!(found.db, root.join(".kernel/state/kernel.db"));
    }

    #[test]
    fn returns_none_when_not_initialized() {
        let tmp = tempdir().unwrap();
        assert!(ProjectPaths::discover(tmp.path()).unwrap().is_none());
    }

    #[test]
    fn kernel_home_override_is_absolute() {
        let tmp = tempdir().unwrap();
        let custom = tmp.path().join("kh");
        let paths = KernelPaths::with_home(&custom);
        assert_eq!(paths.global_config(), custom.join("config.toml"));
        assert_eq!(paths.registry(), custom.join("registry.json"));
    }

    #[test]
    fn relative_string_uses_forward_slashes() {
        let tmp = tempdir().unwrap();
        let paths = ProjectPaths::new(tmp.path());
        let rel = paths.relative_string(&paths.root.join("src").join("lib.rs"));
        assert_eq!(rel, "src/lib.rs");
    }
}
