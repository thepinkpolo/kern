//! Machine-level registry of Kern-initialized projects.
//!
//! The registry is a convenience index only. Authoritative project knowledge
//! always lives inside each project's `.kern/` directory, so removing or
//! corrupting the registry never loses project data.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::error::{KernError, Result};
use crate::ids::now_rfc3339;
use crate::paths::{paths_equal, KernPaths};

pub const REGISTRY_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProjectRecord {
    pub id: String,
    pub name: String,
    pub path: String,
    pub created_at: String,
    pub last_opened_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Registry {
    pub version: u32,
    #[serde(default)]
    pub projects: Vec<ProjectRecord>,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            version: REGISTRY_VERSION,
            projects: Vec::new(),
        }
    }
}

impl Registry {
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = fs::read_to_string(path)?;
        let mut registry: Registry = serde_json::from_str(&text)?;
        if registry.version == 0 {
            registry.version = REGISTRY_VERSION;
        }
        Ok(registry)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(self)?;
        // Atomic write with a process-unique sibling temp file so concurrent
        // writers never collide on the temp path.
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let tmp = path.with_extension(format!("json.{}-{nanos}.tmp", std::process::id()));
        fs::write(&tmp, text)?;
        if let Err(err) = fs::rename(&tmp, path) {
            let _ = fs::remove_file(&tmp);
            return Err(KernError::Io(err));
        }
        Ok(())
    }

    /// Insert or update a project record, returning true when newly added.
    pub fn register(
        &mut self,
        id: &str,
        name: &str,
        project_root: &Path,
        created_at: Option<&str>,
    ) -> bool {
        let now = now_rfc3339();
        let path_string = project_root.to_string_lossy().to_string();
        if let Some(existing) = self
            .projects
            .iter_mut()
            .find(|record| paths_equal(Path::new(&record.path), project_root))
        {
            existing.name = name.to_string();
            existing.last_opened_at = now;
            return false;
        }
        self.projects.push(ProjectRecord {
            id: id.to_string(),
            name: name.to_string(),
            path: path_string,
            created_at: created_at
                .map(str::to_string)
                .unwrap_or_else(|| now.clone()),
            last_opened_at: now,
        });
        true
    }

    /// Remove a project by path. Returns the removed record when present.
    pub fn unregister_path(&mut self, project_root: &Path) -> Option<ProjectRecord> {
        let index = self
            .projects
            .iter()
            .position(|record| paths_equal(Path::new(&record.path), project_root))?;
        Some(self.projects.remove(index))
    }

    /// Remove a project by id. Returns the removed record when present.
    pub fn unregister_id(&mut self, id: &str) -> Option<ProjectRecord> {
        let index = self.projects.iter().position(|record| record.id == id)?;
        Some(self.projects.remove(index))
    }

    pub fn touch(&mut self, project_root: &Path) {
        if let Some(record) = self
            .projects
            .iter_mut()
            .find(|record| paths_equal(Path::new(&record.path), project_root))
        {
            record.last_opened_at = now_rfc3339();
        }
    }

    pub fn register_in_home(&self, kerns: &KernPaths) -> Result<()> {
        kerns.ensure_home()?;
        self.save(&kerns.registry())
    }

    pub fn load_from_home(kerns: &KernPaths) -> Result<Self> {
        Self::load(&kerns.registry())
    }

    /// Register or update a project under an exclusive home-directory lock so
    /// concurrent `init` processes cannot lose each other's registry entries.
    pub fn register_project_in_home(
        kerns: &KernPaths,
        id: &str,
        name: &str,
        project_root: &Path,
        created_at: Option<&str>,
    ) -> Result<bool> {
        kerns.ensure_home()?;
        let _guard = HomeLock::acquire(&kerns.home)?;
        let mut registry = Self::load(&kerns.registry())?;
        let added = registry.register(id, name, project_root, created_at);
        registry.save(&kerns.registry())?;
        Ok(added)
    }

    /// Remove a project from the machine registry under the same lock.
    pub fn unregister_project_in_home(
        kerns: &KernPaths,
        project_root: &Path,
    ) -> Result<Option<ProjectRecord>> {
        if !kerns.home.is_dir() {
            return Ok(None);
        }
        let _guard = HomeLock::acquire(&kerns.home)?;
        let mut registry = Self::load(&kerns.registry())?;
        let removed = registry.unregister_path(project_root);
        if removed.is_some() {
            registry.save(&kerns.registry())?;
        }
        Ok(removed)
    }
}

/// Advisory directory lock for machine-level registry updates. The lock
/// directory is removed on drop; stale locks older than 60 seconds are reaped.
struct HomeLock {
    path: PathBuf,
}

impl HomeLock {
    fn acquire(home: &Path) -> Result<Self> {
        let path = home.join("registry.lock");
        for _ in 0..600 {
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self { path }),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    if let Ok(metadata) = fs::metadata(&path) {
                        if let Ok(modified) = metadata.modified() {
                            if modified.elapsed().unwrap_or(Duration::ZERO)
                                > Duration::from_secs(60)
                            {
                                let _ = fs::remove_dir(&path);
                            }
                        }
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                // Windows can transiently report a sharing/access violation
                // while another process is creating or removing the lock
                // directory. Retry briefly instead of failing the whole init.
                Err(err)
                    if matches!(
                        err.kind(),
                        std::io::ErrorKind::PermissionDenied
                            | std::io::ErrorKind::WouldBlock
                            | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(err) => return Err(KernError::Io(err)),
            }
        }
        Err(KernError::Conflict(format!(
            "timed out waiting for registry lock at {}",
            path.display()
        )))
    }
}

impl Drop for HomeLock {
    fn drop(&mut self) {
        // On Windows a transient sharing violation can make the first remove
        // fail; retry briefly so the lock directory is actually released.
        for _ in 0..100 {
            match fs::remove_dir(&self.path) {
                Ok(()) => return,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn register_save_load_round_trip() {
        let tmp = tempdir().unwrap();
        let home = KernPaths::with_home(tmp.path().join("home"));
        let project = tmp.path().join("proj");
        fs::create_dir_all(&project).unwrap();

        let mut registry = Registry::default();
        assert!(registry.register("prj_1", "proj", &project, None));
        // Registering again updates instead of duplicating.
        assert!(!registry.register("prj_1", "renamed", &project, None));
        registry.register_in_home(&home).unwrap();

        let loaded = Registry::load_from_home(&home).unwrap();
        assert_eq!(loaded.projects.len(), 1);
        assert_eq!(loaded.projects[0].name, "renamed");

        let mut loaded = loaded;
        assert!(loaded.unregister_path(&project).is_some());
        assert!(loaded.projects.is_empty());
    }

    #[test]
    fn concurrent_registrations_do_not_lose_entries() {
        let tmp = tempdir().unwrap();
        let home = KernPaths::with_home(tmp.path().join("home"));
        let mut handles = Vec::new();
        for index in 0..8 {
            let kerns = home.clone();
            let root = tmp.path().join(format!("proj-{index}"));
            fs::create_dir_all(&root).unwrap();
            handles.push(std::thread::spawn(move || {
                Registry::register_project_in_home(
                    &kerns,
                    &format!("prj_{index}"),
                    &format!("proj-{index}"),
                    &root,
                    None,
                )
                .unwrap()
            }));
        }
        for handle in handles {
            assert!(handle.join().unwrap());
        }
        let loaded = Registry::load_from_home(&home).unwrap();
        assert_eq!(loaded.projects.len(), 8);
        assert!(!home.home.join("registry.lock").exists());
    }
}
