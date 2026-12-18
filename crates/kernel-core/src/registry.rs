//! Machine-level registry of KERNEL-initialized projects.
//!
//! The registry is a convenience index only. Authoritative project knowledge
//! always lives inside each project's `.kernel/` directory, so removing or
//! corrupting the registry never loses project data.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

use crate::error::Result;
use crate::ids::now_rfc3339;
use crate::paths::{paths_equal, KernelPaths};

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
        // Atomic-ish write: write a sibling temp file, then rename.
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, text)?;
        fs::rename(&tmp, path)?;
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

    pub fn register_in_home(&self, kernels: &KernelPaths) -> Result<()> {
        kernels.ensure_home()?;
        self.save(&kernels.registry())
    }

    pub fn load_from_home(kernels: &KernelPaths) -> Result<Self> {
        Self::load(&kernels.registry())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn register_save_load_round_trip() {
        let tmp = tempdir().unwrap();
        let home = KernelPaths::with_home(tmp.path().join("home"));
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
}
