//! Evidence-based project reconstruction.
//!
//! Everything generated here is derived only from observable project sources:
//! the filesystem, parsed dependency manifests, lightweight test markers and
//! read-only `.git` metadata. Inferences are clearly labeled and carry
//! confidence values; missing information is recorded as `unknown` instead of
//! being fabricated. No commit history or feature narrative is invented.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use kernel_core::config::ProjectConfig;
use kernel_core::models::NewKnowledge;
use kernel_core::paths::ProjectPaths;
use kernel_core::provenance::{KnowledgeKind, Provenance};
use kernel_security::Redactor;

use crate::gitinfo::{read_git_summary, GitSummary};
use crate::scan::ScannedFile;

/// Tag applied to every derived global entry (identity, summaries, layout,
/// gaps). Used to rebuild globals idempotently on refresh.
pub const GLOBAL_TAG: &str = "global";
/// Tag applied to unknown-gap entries.
pub const GAP_TAG: &str = "gap";

const MAX_DOCS_LISTED: usize = 10;
const MAX_CRATE_COMPONENTS: usize = 20;
const MAX_LAYOUT_DIRS: usize = 20;
const MAX_SIGNAL_LISTED: usize = 10;

const AGENT_FILE_PATHS: &[&str] = &[
    "CLAUDE.md",
    "AGENTS.md",
    "GEMINI.md",
    ".cursor/hooks.json",
    ".cursor/mcp.json",
    ".mcp.json",
    ".claude/settings.json",
    ".claude/settings.local.json",
    ".codex/hooks.json",
    ".codex/config.toml",
    ".gemini/settings.json",
    "opencode.json",
    "opencode.jsonc",
    ".windsurf/hooks.json",
    ".devin/hooks.v1.json",
    ".agents/hooks.json",
    ".agents/mcp_config.json",
    ".github/copilot-instructions.md",
    ".aider.conf.yml",
    ".clinerules",
];

const AGENT_DIR_PATHS: &[&str] = &[
    ".cursor/rules",
    ".opencode/plugins",
    ".github/hooks",
    ".github/instructions",
    ".cline/rules",
    ".roo/rules",
    ".kilo/plugin",
    ".windsurf/rules",
    ".devin/rules",
];

fn file_verified(
    kind: KnowledgeKind,
    title: impl Into<String>,
    content: impl Into<String>,
    rel: &str,
) -> NewKnowledge {
    NewKnowledge::verified(kind, title, content, rel.to_string()).with_source_path(rel.to_string())
}

fn unknown_gap(title: impl Into<String>, content: impl Into<String>) -> NewKnowledge {
    NewKnowledge {
        kind: KnowledgeKind::Unknown,
        title: title.into(),
        content: content.into(),
        provenance: Provenance::Unknown,
        source: None,
        source_path: None,
        confidence: Some(0.0),
        critical: false,
        tags: vec![GLOBAL_TAG.to_string(), GAP_TAG.to_string()],
        observed_at: None,
        valid_until: None,
        owner: None,
    }
}

fn unreadable_manifest(rel: &str, reason: &str) -> NewKnowledge {
    NewKnowledge {
        kind: KnowledgeKind::Unknown,
        title: format!("Unreadable manifest {rel}"),
        content: format!(
            "{rel} exists in the project but could not be parsed: {reason}. \
             KERNEL does not guess or fabricate manifest contents."
        ),
        provenance: Provenance::Unknown,
        source: Some(rel.to_string()),
        source_path: Some(rel.to_string()),
        confidence: Some(0.0),
        critical: false,
        tags: vec!["manifest".to_string(), "unreadable".to_string()],
        observed_at: None,
        valid_until: None,
        owner: None,
    }
}

/// Defense in depth: every generated string passes through the redactor before
/// it is inserted into storage, even though sensitive files are never read.
const MAX_GENERATED_CONTENT_CHARS: usize = 4000;
const MAX_GENERATED_TITLE_CHARS: usize = 200;

/// Collapse a repository-controlled manifest field to a single bounded line so
/// arbitrary multi-line prompt payloads cannot dominate derived knowledge.
fn clean_manifest_field(value: &str) -> String {
    let collapsed = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() > 200 {
        let mut out: String = collapsed.chars().take(199).collect();
        out.push('…');
        out
    } else {
        collapsed
    }
}

fn clean_generated_text(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if ch.is_control() && ch != '\n' && ch != '\t' {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    if out.chars().count() > max_chars {
        let mut truncated: String = out.chars().take(max_chars).collect();
        truncated.push_str("\n...[truncated]");
        truncated
    } else {
        out
    }
}

fn finalize_entries(entries: Vec<NewKnowledge>, redactor: &Redactor) -> Vec<NewKnowledge> {
    entries
        .into_iter()
        .map(|mut entry| {
            entry.title = redactor
                .redact(&entry.title)
                .text
                .chars()
                .filter(|ch| !ch.is_control())
                .take(MAX_GENERATED_TITLE_CHARS)
                .collect();
            entry.content = clean_generated_text(
                &redactor.redact(&entry.content).text,
                MAX_GENERATED_CONTENT_CHARS,
            );
            if let Some(source) = &entry.source {
                entry.source = Some(redactor.redact(source).text);
            }
            if let Some(path) = &entry.source_path {
                entry.source_path = Some(redactor.redact(path).text);
            }
            entry.tags = entry
                .tags
                .iter()
                .map(|tag| redactor.redact(tag).text)
                .collect();
            if entry.title.trim().is_empty() {
                entry.title = "Redacted entry".to_string();
            }
            if entry.content.trim().is_empty() {
                entry.content = "[content fully redacted]".to_string();
            }
            entry
        })
        .collect()
}

/// Derive knowledge for a single indexed file (manifest facts).
///
/// Returns an empty vector for files that carry no derivable facts. All
/// returned entries carry `source_path = rel_path` so they can be replaced or
/// marked stale when the file changes or disappears.
pub fn derive_file_knowledge(rel_path: &str, content: &str) -> Vec<NewKnowledge> {
    derive_file_knowledge_with(rel_path, content, &Redactor::new())
}

/// Derive knowledge for one indexed file using a caller-supplied redactor
/// (for example one loaded from machine-level extra patterns).
pub fn derive_file_knowledge_with(
    rel_path: &str,
    content: &str,
    redactor: &Redactor,
) -> Vec<NewKnowledge> {
    let normalized = rel_path.replace('\\', "/");
    let filename = normalized.rsplit('/').next().unwrap_or(&normalized);
    let lower = filename.to_ascii_lowercase();

    let raw = match lower.as_str() {
        "cargo.toml" => cargo_manifest(&normalized, content),
        "package.json" => node_manifest(&normalized, content),
        "pyproject.toml" => pyproject_manifest(&normalized, content),
        "go.mod" => go_manifest(&normalized, content),
        "pom.xml" => pom_manifest(&normalized),
        _ if lower.starts_with("requirements") && lower.ends_with(".txt") => {
            requirements_manifest(&normalized, content)
        }
        _ => Vec::new(),
    };
    finalize_entries(raw, redactor)
}

/// Derive global knowledge (identity, Git baseline, language summary, docs,
/// test signals, agent configuration, deployment signals, inferred layout and
/// unknown gaps) from the scanned project state.
pub fn derive_global_knowledge(
    project: &ProjectPaths,
    config: &ProjectConfig,
    scanned: &[ScannedFile],
) -> Vec<NewKnowledge> {
    derive_global_knowledge_with(project, config, scanned, &Redactor::new())
}

/// Derive global project knowledge using a caller-supplied redactor.
pub fn derive_global_knowledge_with(
    project: &ProjectPaths,
    config: &ProjectConfig,
    scanned: &[ScannedFile],
    redactor: &Redactor,
) -> Vec<NewKnowledge> {
    let mut entries = Vec::new();

    // Identity.
    let name = config.effective_name(&project.root);
    let mut identity_lines = vec![
        format!("Name: {name}"),
        format!("Root: {}", project.root.display()),
    ];
    let description = config.project.description.trim();
    if !description.is_empty() {
        identity_lines.push(format!("Description: {description}"));
    }
    entries.push(
        NewKnowledge::verified(
            KnowledgeKind::Identity,
            "Project identity",
            identity_lines.join("\n"),
            "kernel init",
        )
        .with_tags([GLOBAL_TAG, "identity"]),
    );

    // Git baseline.
    let git = read_git_summary(&project.root).ok().flatten();
    match &git {
        Some(summary) => entries.push(git_entry(summary)),
        None => entries.push(unknown_gap(
            "Git history unavailable",
            "No .git metadata was found at the project root, so branch, HEAD and commit history are unknown. \
             KERNEL does not reconstruct or invent Git history.",
        )),
    }

    // Language counts from source and test files.
    let mut language_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut source_and_test_files = 0usize;
    for file in scanned {
        if !matches!(file.category.as_str(), "source" | "test") {
            continue;
        }
        let Some(language) = &file.language else {
            continue;
        };
        *language_counts.entry(language.clone()).or_insert(0) += 1;
        source_and_test_files += 1;
    }
    let mut languages: Vec<(String, usize)> = language_counts.into_iter().collect();
    languages.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    if !languages.is_empty() {
        let lines: Vec<String> = languages
            .iter()
            .map(|(language, count)| format!("- {language}: {count} file(s)"))
            .collect();
        entries.push(
            NewKnowledge::verified(
                KnowledgeKind::Fact,
                "Languages detected",
                format!(
                    "Source and test files grouped by detected language:\n{}",
                    lines.join("\n")
                ),
                "filesystem scan",
            )
            .with_tags([GLOBAL_TAG, "languages"]),
        );

        let (top_language, top_count) = &languages[0];
        entries.push(
            NewKnowledge::inferred(
                KnowledgeKind::Architecture,
                format!("Primary language appears to be {top_language}"),
                format!(
                    "{top_language} accounts for {top_count} of {source_and_test_files} source and test files. \
                     This is inferred from file extensions and may not reflect runtime usage."
                ),
                Some("file extension counts".to_string()),
                0.6,
            )
            .with_tags([GLOBAL_TAG, "languages"]),
        );
    }

    // Documentation presence.
    let docs: Vec<&ScannedFile> = scanned
        .iter()
        .filter(|file| file.category == "docs")
        .collect();
    if docs.is_empty() {
        entries.push(unknown_gap(
            "No project documentation found",
            "No documentation files (README, docs/, CHANGELOG, CONTRIBUTING, LICENSE) were found among indexed files. \
             Project intent and conventions are unknown; KERNEL does not invent them.",
        ));
    } else {
        let mut lines: Vec<String> = docs
            .iter()
            .take(MAX_DOCS_LISTED)
            .map(|file| format!("- {}", file.path))
            .collect();
        if docs.len() > MAX_DOCS_LISTED {
            lines.push(format!(
                "- ... and {} more documentation file(s)",
                docs.len() - MAX_DOCS_LISTED
            ));
        }
        entries.push(
            NewKnowledge::verified(
                KnowledgeKind::Fact,
                "Documentation files present",
                format!(
                    "Indexed documentation files ({} total):\n{}",
                    docs.len(),
                    lines.join("\n")
                ),
                "filesystem scan",
            )
            .with_tags([GLOBAL_TAG, "docs"]),
        );
    }

    // Test signals / gap.
    let test_entries = test_signal_entries(scanned);
    entries.extend(test_entries);

    // Agent configuration presence.
    let agent_configs = agent_config_presence(&project.root);
    if agent_configs.is_empty() {
        entries.push(
            NewKnowledge::verified(
                KnowledgeKind::Fact,
                "No existing agent configuration files detected",
                "No recognized agent configuration files or rule directories were found at the project root. \
                 KERNEL relies on its own project files.",
                "filesystem scan",
            )
            .with_tags([GLOBAL_TAG, "agents"]),
        );
    } else {
        let lines: Vec<String> = agent_configs
            .iter()
            .map(|path| format!("- {path}"))
            .collect();
        entries.push(
            NewKnowledge::verified(
                KnowledgeKind::Fact,
                "Agent configuration files present",
                format!(
                    "Existing agent configuration files or rule directories detected on disk:\n{}",
                    lines.join("\n")
                ),
                "filesystem scan",
            )
            .with_tags([GLOBAL_TAG, "agents"]),
        );
    }

    // Database schema and deployment configuration signals.
    entries.extend(deployment_signal_entries(project, scanned));

    // Inferred layout map.
    entries.extend(layout_entries(scanned));

    // Inferred workspace crate components.
    entries.extend(crate_component_entries(scanned));

    // Manifest gap.
    let has_manifest = scanned.iter().any(|file| file.category == "manifest");
    if !has_manifest {
        entries.push(unknown_gap(
            "No dependency manifest detected",
            "No recognized dependency manifest (such as Cargo.toml, package.json, pyproject.toml, go.mod, or requirements.txt) was found among indexed files. \
             Dependencies and build tooling are unknown; KERNEL does not guess them.",
        ));
    }

    finalize_entries(entries, redactor)
}

fn git_entry(summary: &GitSummary) -> NewKnowledge {
    let branch_line = match &summary.branch {
        Some(branch) => format!("Branch: {branch}"),
        None if summary.head.is_some() => "Branch: none (detached HEAD)".to_string(),
        None => "Branch: unknown (could not be resolved from .git metadata)".to_string(),
    };
    let head_line = match &summary.head {
        Some(head) => format!("HEAD: {head}"),
        None => "HEAD: unknown (could not be resolved from .git metadata)".to_string(),
    };
    let worktree_line = if summary.is_worktree {
        "Linked worktree: yes"
    } else {
        "Linked worktree: no"
    };
    NewKnowledge::verified(
        KnowledgeKind::Fact,
        "Git repository detected",
        format!(
            "{branch_line}\n{head_line}\n{worktree_line}\n\
             Observed by reading .git metadata only; commit history was not enumerated."
        ),
        "git:HEAD",
    )
    .with_tags([GLOBAL_TAG, "git"])
}

fn test_signal_entries(scanned: &[ScannedFile]) -> Vec<NewKnowledge> {
    let test_file_count = scanned
        .iter()
        .filter(|file| file.category == "test")
        .count();

    let mut test_dirs: BTreeSet<&str> = BTreeSet::new();
    let mut indicators: BTreeMap<&str, usize> = BTreeMap::new();
    for file in scanned {
        for segment in file.path.split('/') {
            if matches!(segment, "test" | "tests" | "__tests__" | "spec") {
                test_dirs.insert(segment);
            }
        }
        let language = file.language.as_deref();
        let content = file.content.as_str();
        let hit = match language {
            Some("rust") => content.contains("#[test]") || content.contains("#[cfg(test)]"),
            Some("javascript" | "typescript" | "tsx") => {
                content.contains("describe(") || content.contains("test(")
            }
            Some("python") => content.contains("def test_"),
            Some("go") => content.contains("func Test"),
            _ => false,
        };
        if hit {
            let key = match language {
                Some("rust") => "rust",
                Some("javascript" | "typescript" | "tsx") => "javascript/typescript",
                Some("python") => "python",
                Some("go") => "go",
                _ => continue,
            };
            *indicators.entry(key).or_insert(0) += 1;
        }
    }

    let total_indicators: usize = indicators.values().sum();
    if test_file_count == 0 && total_indicators == 0 && test_dirs.is_empty() {
        return vec![unknown_gap(
            "No automated tests detected",
            "No test files, test directories, or test framework markers were observed among indexed files. \
             KERNEL does not assume that automated tests exist.",
        )];
    }

    let indicator_summary = if indicators.is_empty() {
        "none".to_string()
    } else {
        indicators
            .iter()
            .map(|(language, count)| format!("{language} ({count})"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let dirs_summary = if test_dirs.is_empty() {
        "none observed".to_string()
    } else {
        test_dirs
            .iter()
            .map(|dir| format!("{dir}/"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut lines = vec![
        format!("Test-category files: {test_file_count}"),
        format!(
            "Files containing test markers: {total_indicators} ({indicator_summary}); markers checked: \
             #[test]/#[cfg(test)] in Rust, describe(/test( in JS/TS, def test_ in Python, func Test in Go"
        ),
        format!("Test directories observed: {dirs_summary}"),
    ];
    lines.push("Test framework declarations in manifests are recorded separately.".to_string());

    vec![NewKnowledge::verified(
        KnowledgeKind::Fact,
        format!("Test signals: {test_file_count} test files; indicators: {indicator_summary}"),
        lines.join("\n"),
        "filesystem scan",
    )
    .with_tags([GLOBAL_TAG, "tests"])]
}

fn non_empty_dir(path: &Path) -> bool {
    fs::read_dir(path)
        .map(|mut entries| entries.any(|entry| entry.is_ok()))
        .unwrap_or(false)
}

fn agent_config_presence(root: &Path) -> Vec<String> {
    let mut found: BTreeSet<String> = BTreeSet::new();
    for rel in AGENT_FILE_PATHS {
        let path = root.join(rel);
        if path.is_file() {
            found.insert((*rel).to_string());
        } else if path.is_dir() && non_empty_dir(&path) {
            found.insert(format!("{rel}/"));
        }
    }
    for rel in AGENT_DIR_PATHS {
        let path = root.join(rel);
        if path.is_dir() && non_empty_dir(&path) {
            found.insert(format!("{rel}/"));
        }
    }
    found.into_iter().collect()
}

fn deployment_signal_entries(project: &ProjectPaths, scanned: &[ScannedFile]) -> Vec<NewKnowledge> {
    let root = &project.root;
    let mut entries = Vec::new();

    // Database migrations.
    let migration_files: Vec<&str> = scanned
        .iter()
        .filter(|file| file.path.split('/').any(|segment| segment == "migrations"))
        .map(|file| file.path.as_str())
        .collect();
    if root.join("migrations").is_dir() || !migration_files.is_empty() {
        let content = if migration_files.is_empty() {
            "A migrations directory exists at the project root; no migration files were indexed."
                .to_string()
        } else {
            let mut lines: Vec<String> = migration_files
                .iter()
                .take(MAX_SIGNAL_LISTED)
                .map(|path| format!("- {path}"))
                .collect();
            if migration_files.len() > MAX_SIGNAL_LISTED {
                lines.push(format!(
                    "- ... and {} more migration file(s)",
                    migration_files.len() - MAX_SIGNAL_LISTED
                ));
            }
            format!(
                "Indexed migration files ({} total):\n{}",
                migration_files.len(),
                lines.join("\n")
            )
        };
        entries.push(
            NewKnowledge::verified(
                KnowledgeKind::Fact,
                "Database migrations present",
                content,
                "filesystem scan",
            )
            .with_tags([GLOBAL_TAG, "schema"]),
        );
    }

    // Container configuration.
    let mut container: BTreeSet<String> = BTreeSet::new();
    for name in [
        "Dockerfile",
        "docker-compose.yml",
        "docker-compose.yaml",
        "compose.yml",
        "compose.yaml",
    ] {
        if root.join(name).is_file() {
            container.insert(name.to_string());
        }
    }
    for file in scanned {
        let filename = file.path.rsplit('/').next().unwrap_or(&file.path);
        let lower = filename.to_ascii_lowercase();
        if lower == "dockerfile"
            || lower.starts_with("dockerfile.")
            || lower.starts_with("docker-compose")
        {
            container.insert(file.path.clone());
        }
    }
    if !container.is_empty() {
        let lines: Vec<String> = container
            .iter()
            .take(MAX_SIGNAL_LISTED)
            .map(|path| format!("- {path}"))
            .collect();
        entries.push(
            NewKnowledge::verified(
                KnowledgeKind::Fact,
                "Container configuration present",
                format!(
                    "Container build/runtime files detected:\n{}",
                    lines.join("\n")
                ),
                "filesystem scan",
            )
            .with_tags([GLOBAL_TAG, "deploy"]),
        );
    }

    // CI workflows.
    let workflows: Vec<&str> = scanned
        .iter()
        .filter(|file| {
            file.path.starts_with(".github/workflows/")
                && (file.path.ends_with(".yml") || file.path.ends_with(".yaml"))
        })
        .map(|file| file.path.as_str())
        .collect();
    if !workflows.is_empty() {
        let mut lines: Vec<String> = workflows
            .iter()
            .take(MAX_SIGNAL_LISTED)
            .map(|path| format!("- {path}"))
            .collect();
        if workflows.len() > MAX_SIGNAL_LISTED {
            lines.push(format!(
                "- ... and {} more workflow file(s)",
                workflows.len() - MAX_SIGNAL_LISTED
            ));
        }
        entries.push(
            NewKnowledge::verified(
                KnowledgeKind::Fact,
                "CI workflows present",
                format!(
                    "Indexed GitHub Actions workflow files ({} total):\n{}",
                    workflows.len(),
                    lines.join("\n")
                ),
                "filesystem scan",
            )
            .with_tags([GLOBAL_TAG, "deploy"]),
        );
    }

    // Infrastructure (Kubernetes / Terraform).
    let mut infra: BTreeSet<String> = BTreeSet::new();
    for dir in ["k8s", "kubernetes", "terraform", "infra", "deploy"] {
        if root.join(dir).is_dir() && non_empty_dir(&root.join(dir)) {
            infra.insert(format!("{dir}/"));
        }
    }
    for file in scanned {
        if file.language.as_deref() == Some("terraform") {
            infra.insert(file.path.clone());
        }
    }
    if !infra.is_empty() {
        let lines: Vec<String> = infra
            .iter()
            .take(MAX_SIGNAL_LISTED)
            .map(|path| format!("- {path}"))
            .collect();
        entries.push(
            NewKnowledge::verified(
                KnowledgeKind::Fact,
                "Infrastructure configuration present",
                format!(
                    "Deployment/infrastructure directories or Terraform files detected:\n{}",
                    lines.join("\n")
                ),
                "filesystem scan",
            )
            .with_tags([GLOBAL_TAG, "deploy"]),
        );
    }

    entries
}

fn role_for_top_dir(dir: &str) -> &'static str {
    match dir.to_ascii_lowercase().as_str() {
        "src" => "application source",
        "crates" => "Rust workspace crates",
        "tests" | "test" | "__tests__" => "automated tests",
        "docs" | "doc" => "documentation",
        "scripts" => "automation scripts",
        "migrations" => "database migrations",
        "apps" | "packages" | "services" => "components",
        "api" => "API layer",
        "web" | "frontend" => "frontend",
        "infra" | "deploy" => "infrastructure",
        "k8s" | "kubernetes" | "terraform" => "infrastructure configuration",
        "benches" => "benchmarks",
        "examples" => "examples",
        "config" | "configs" => "configuration",
        _ => "project files (role not inferred)",
    }
}

fn layout_entries(scanned: &[ScannedFile]) -> Vec<NewKnowledge> {
    let mut top_dirs: BTreeMap<String, usize> = BTreeMap::new();
    let mut workflow_files = 0usize;
    for file in scanned {
        let mut segments = file.path.split('/');
        let Some(first) = segments.next() else {
            continue;
        };
        if first.is_empty() {
            continue;
        }
        if file.path.starts_with(".github/workflows/") {
            workflow_files += 1;
        }
        if segments.next().is_none() {
            continue;
        }
        *top_dirs.entry(first.to_string()).or_insert(0) += 1;
    }

    let mut dirs: Vec<(String, usize)> = top_dirs.into_iter().collect();
    dirs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    if dirs.is_empty() && workflow_files == 0 {
        return Vec::new();
    }

    let mut lines = Vec::new();
    for (dir, count) in dirs.iter().take(MAX_LAYOUT_DIRS) {
        let role = if dir == ".github" && workflow_files > 0 {
            "GitHub configuration and CI workflows"
        } else {
            role_for_top_dir(dir)
        };
        lines.push(format!("- {dir}/ ({count} indexed files) — {role}"));
    }
    if dirs.len() > MAX_LAYOUT_DIRS {
        lines.push(format!(
            "- ... and {} more top-level directories",
            dirs.len() - MAX_LAYOUT_DIRS
        ));
    }
    if workflow_files > 0 {
        lines.push(format!(
            "- .github/workflows/ ({workflow_files} indexed files) — CI workflows"
        ));
    }

    vec![NewKnowledge::inferred(
        KnowledgeKind::Architecture,
        "Inferred layout map",
        format!(
            "Top-level directories observed in the indexed file set:\n{}",
            lines.join("\n")
        ),
        Some("top-level directory file counts".to_string()),
        0.5,
    )
    .with_tags([GLOBAL_TAG, "layout"])]
}

fn crate_component_entries(scanned: &[ScannedFile]) -> Vec<NewKnowledge> {
    let mut crates: Vec<(&str, &ScannedFile)> = scanned
        .iter()
        .filter_map(|file| {
            let mut segments = file.path.split('/');
            match (
                segments.next(),
                segments.next(),
                segments.next(),
                segments.next(),
            ) {
                (Some("crates"), Some(dir), Some("Cargo.toml"), None) => Some((dir, file)),
                _ => None,
            }
        })
        .collect();
    crates.sort_by(|a, b| a.0.cmp(b.0));

    let mut entries = Vec::new();
    for (dir, manifest) in crates.into_iter().take(MAX_CRATE_COMPONENTS) {
        let package_name = toml::from_str::<toml::Value>(&manifest.content)
            .ok()
            .and_then(|value| {
                value
                    .get("package")
                    .and_then(|package| package.get("name"))
                    .and_then(|name| name.as_str())
                    .map(str::to_string)
            });
        let (title, content) = match package_name {
            Some(name) => (
                format!("Workspace crate `{name}` at crates/{dir}"),
                format!(
                    "Directory `crates/{dir}` contains a Cargo manifest for package `{name}`. \
                     Inferred from directory layout and manifest presence."
                ),
            ),
            None => (
                format!("Workspace crate at crates/{dir}"),
                format!(
                    "Directory `crates/{dir}` contains a Cargo manifest whose package name could not be read. \
                     Inferred from directory layout and manifest presence."
                ),
            ),
        };
        entries.push(
            NewKnowledge::inferred(
                KnowledgeKind::Component,
                title,
                content,
                Some("directory layout".to_string()),
                0.7,
            )
            .with_source_path(format!("crates/{dir}"))
            .with_tags([GLOBAL_TAG, "layout"]),
        );
    }
    entries
}

// ---------------------------------------------------------------------------
// Manifest parsers
// ---------------------------------------------------------------------------

fn sorted_string_keys(value: Option<&serde_json::Value>) -> Vec<String> {
    let mut keys: Vec<String> = value
        .and_then(|v| v.as_object())
        .map(|object| object.keys().cloned().collect())
        .unwrap_or_default();
    keys.sort();
    keys
}

fn cargo_manifest(rel: &str, content: &str) -> Vec<NewKnowledge> {
    let value: toml::Value = match toml::from_str(content) {
        Ok(value) => value,
        Err(err) => return vec![unreadable_manifest(rel, &err.to_string())],
    };
    let mut out = Vec::new();

    if let Some(package) = value.get("package").and_then(|v| v.as_table()) {
        if let Some(name) = package.get("name").and_then(|v| v.as_str()) {
            let version = package.get("version").and_then(|v| v.as_str());
            let edition = package.get("edition").and_then(|v| v.as_str());
            let title = match version {
                Some(version) => format!("Rust package: {name} {version}"),
                None => format!("Rust package: {name}"),
            };
            let mut lines = vec![format!("Name: {name}")];
            if let Some(version) = version {
                lines.push(format!("Version: {version}"));
            }
            if let Some(edition) = edition {
                lines.push(format!("Edition: {edition}"));
            }
            lines.push(format!("Declared in: {rel}"));
            out.push(
                file_verified(KnowledgeKind::Identity, title, lines.join("\n"), rel)
                    .with_tags(["manifest", "rust"]),
            );
        }
    }

    if let Some(workspace) = value.get("workspace") {
        if let Some(members) = workspace.get("members").and_then(|v| v.as_array()) {
            let names: Vec<&str> = members
                .iter()
                .filter_map(|member| member.as_str())
                .collect();
            if !names.is_empty() {
                let lines: Vec<String> = names.iter().map(|name| format!("- {name}")).collect();
                out.push(
                    file_verified(
                        KnowledgeKind::Architecture,
                        "Cargo workspace members",
                        format!("Declared in {rel}:\n{}", lines.join("\n")),
                        rel,
                    )
                    .with_tags(["manifest", "rust", "workspace"]),
                );
            }
        }
    }

    let mut dependency_lines = Vec::new();
    let dependency_tables: [(&str, Option<&toml::Value>); 3] = [
        ("dependencies", value.get("dependencies")),
        ("dev-dependencies", value.get("dev-dependencies")),
        ("build-dependencies", value.get("build-dependencies")),
    ];
    for (label, table) in dependency_tables {
        if let Some(table) = table.and_then(|v| v.as_table()) {
            let mut keys: Vec<&str> = table.keys().map(String::as_str).collect();
            keys.sort_unstable();
            if !keys.is_empty() {
                dependency_lines.push(format!("[{label}] {}", keys.join(", ")));
            }
        }
    }
    if let Some(workspace_deps) = value
        .get("workspace")
        .and_then(|workspace| workspace.get("dependencies"))
        .and_then(|v| v.as_table())
    {
        let mut keys: Vec<&str> = workspace_deps.keys().map(String::as_str).collect();
        keys.sort_unstable();
        if !keys.is_empty() {
            dependency_lines.push(format!("[workspace.dependencies] {}", keys.join(", ")));
        }
    }
    if !dependency_lines.is_empty() {
        out.push(
            file_verified(
                KnowledgeKind::Fact,
                format!("Declared Rust dependencies ({rel})"),
                format!(
                    "Dependency table keys declared in {rel}:\n{}",
                    dependency_lines.join("\n")
                ),
                rel,
            )
            .with_tags(["manifest", "rust", "dependencies"]),
        );
    }

    out
}

fn dependency_matches_framework(dep: &str, framework: &str) -> bool {
    let dep = dep.to_ascii_lowercase();
    dep == framework
        || dep.starts_with(&format!("{framework}-"))
        || dep.starts_with(&format!("@{framework}/"))
        || dep.starts_with(&format!("{framework}/"))
}

fn node_manifest(rel: &str, content: &str) -> Vec<NewKnowledge> {
    let value: serde_json::Value = match serde_json::from_str(content) {
        Ok(value) => value,
        Err(err) => return vec![unreadable_manifest(rel, &err.to_string())],
    };
    let Some(object) = value.as_object() else {
        return vec![unreadable_manifest(rel, "JSON root is not an object")];
    };
    let mut out = Vec::new();

    let name = object.get("name").and_then(|v| v.as_str());
    let version = object.get("version").and_then(|v| v.as_str());
    if let Some(name) = name {
        let title = match version {
            Some(version) => format!("Node package: {name} {version}"),
            None => format!("Node package: {name}"),
        };
        let mut lines = vec![format!("Name: {name}")];
        if let Some(version) = version {
            lines.push(format!("Version: {version}"));
        }
        if let Some(module_type) = object.get("type").and_then(|v| v.as_str()) {
            lines.push(format!("Module type: {module_type}"));
        }
        if let Some(description) = object
            .get("description")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|text| !text.is_empty())
        {
            lines.push(format!(
                "Description: {}",
                clean_manifest_field(description)
            ));
        }
        lines.push(format!("Declared in: {rel}"));
        out.push(
            file_verified(KnowledgeKind::Identity, title, lines.join("\n"), rel)
                .with_tags(["manifest", "node"]),
        );
    }

    if let Some(scripts) = object.get("scripts").and_then(|v| v.as_object()) {
        let mut entries: Vec<(&str, &str)> = scripts
            .iter()
            .filter_map(|(key, value)| value.as_str().map(|script| (key.as_str(), script)))
            .collect();
        entries.sort_by(|a, b| a.0.cmp(b.0));
        if !entries.is_empty() {
            let lines: Vec<String> = entries
                .iter()
                .map(|(key, script)| {
                    format!(
                        "- {}: {}",
                        clean_manifest_field(key),
                        clean_manifest_field(script)
                    )
                })
                .collect();
            out.push(
                file_verified(
                    KnowledgeKind::Feature,
                    "npm scripts",
                    format!("Scripts declared in {rel}:\n{}", lines.join("\n")),
                    rel,
                )
                .with_tags(["manifest", "node", "scripts"]),
            );
        }
    }

    let dependencies = sorted_string_keys(object.get("dependencies"));
    let dev_dependencies = sorted_string_keys(object.get("devDependencies"));
    if !dependencies.is_empty() || !dev_dependencies.is_empty() {
        let mut lines = Vec::new();
        if !dependencies.is_empty() {
            lines.push(format!("[dependencies] {}", dependencies.join(", ")));
        }
        if !dev_dependencies.is_empty() {
            lines.push(format!("[devDependencies] {}", dev_dependencies.join(", ")));
        }
        out.push(
            file_verified(
                KnowledgeKind::Fact,
                format!("Declared JavaScript dependencies ({rel})"),
                format!("Dependency keys declared in {rel}:\n{}", lines.join("\n")),
                rel,
            )
            .with_tags(["manifest", "node", "dependencies"]),
        );
    }

    let frameworks = ["jest", "vitest", "mocha", "ava", "playwright", "cypress"];
    let found: Vec<&str> = frameworks
        .iter()
        .filter(|framework| {
            dev_dependencies
                .iter()
                .any(|dep| dependency_matches_framework(dep, framework))
        })
        .copied()
        .collect();
    if !found.is_empty() {
        out.push(
            file_verified(
                KnowledgeKind::Fact,
                format!("JavaScript test framework(s): {}", found.join(", ")),
                format!("Declared in devDependencies of {rel}: {}", found.join(", ")),
                rel,
            )
            .with_tags(["manifest", "node", "tests"]),
        );
    }

    if let Some(workspaces) = object.get("workspaces") {
        let packages: Vec<&str> = match workspaces {
            serde_json::Value::Array(items) => {
                items.iter().filter_map(|item| item.as_str()).collect()
            }
            serde_json::Value::Object(map) => map
                .get("packages")
                .and_then(|v| v.as_array())
                .map(|items| items.iter().filter_map(|item| item.as_str()).collect())
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        if !packages.is_empty() {
            let lines: Vec<String> = packages.iter().map(|pkg| format!("- {pkg}")).collect();
            out.push(
                file_verified(
                    KnowledgeKind::Architecture,
                    "npm workspaces",
                    format!(
                        "Workspace patterns declared in {rel}:\n{}",
                        lines.join("\n")
                    ),
                    rel,
                )
                .with_tags(["manifest", "node", "workspace"]),
            );
        }
    }

    out
}

/// Extract a distribution name from a PEP 508 requirement string or a
/// `requirements.txt` line. Returns `None` for comments, options and blank
/// lines.
fn parse_requirement_name(line: &str) -> Option<String> {
    let mut text = line.trim();
    if text.is_empty() || text.starts_with('#') || text.starts_with('-') {
        return None;
    }
    if let Some(index) = text.find(" #") {
        text = text[..index].trim();
    }
    if let Some(index) = text.find('@') {
        text = text[..index].trim();
    }
    let end = text
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
        .unwrap_or(text.len());
    let name = text[..end].trim();
    if name.is_empty() || name.starts_with('.') || name.starts_with('-') {
        return None;
    }
    Some(name.to_string())
}

fn sorted_unique_requirements<'a>(lines: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut names: Vec<String> = Vec::new();
    for line in lines {
        if let Some(name) = parse_requirement_name(line) {
            let key = name.to_ascii_lowercase();
            if seen.insert(key) {
                names.push(name);
            }
        }
    }
    names.sort_by_key(|name| name.to_ascii_lowercase());
    names
}

fn python_framework_entries(
    rel: &str,
    dependency_names: &[String],
    pytest_declared: bool,
) -> Vec<NewKnowledge> {
    let has_pytest = pytest_declared
        || dependency_names
            .iter()
            .any(|name| name.eq_ignore_ascii_case("pytest"));
    if has_pytest {
        vec![file_verified(
            KnowledgeKind::Fact,
            "Python test framework(s): pytest",
            format!("pytest is declared in {rel}."),
            rel,
        )
        .with_tags(["manifest", "python", "tests"])]
    } else {
        Vec::new()
    }
}

fn pyproject_manifest(rel: &str, content: &str) -> Vec<NewKnowledge> {
    let value: toml::Value = match toml::from_str(content) {
        Ok(value) => value,
        Err(err) => return vec![unreadable_manifest(rel, &err.to_string())],
    };
    let mut out = Vec::new();
    let mut dependency_groups: Vec<(String, Vec<String>)> = Vec::new();
    let mut identity: Option<(String, Option<String>, &'static str)> = None;
    let mut all_dependency_names: Vec<String> = Vec::new();
    let mut pytest_declared = false;

    if let Some(project) = value.get("project").and_then(|v| v.as_table()) {
        if let Some(name) = project.get("name").and_then(|v| v.as_str()) {
            let version = project.get("version").and_then(|v| v.as_str());
            identity = Some((name.to_string(), version.map(str::to_string), "[project]"));
        }
        if let Some(dependencies) = project.get("dependencies").and_then(|v| v.as_array()) {
            let names = sorted_unique_requirements(
                dependencies
                    .iter()
                    .filter_map(|dependency| dependency.as_str()),
            );
            if !names.is_empty() {
                all_dependency_names.extend(names.clone());
                dependency_groups.push(("[project.dependencies]".to_string(), names));
            }
        }
        if let Some(optional) = project
            .get("optional-dependencies")
            .and_then(|v| v.as_table())
        {
            let mut groups: Vec<(&String, &toml::Value)> = optional.iter().collect();
            groups.sort_by(|a, b| a.0.cmp(b.0));
            for (group, items) in groups {
                let Some(items) = items.as_array() else {
                    continue;
                };
                let names = sorted_unique_requirements(
                    items.iter().filter_map(|dependency| dependency.as_str()),
                );
                if !names.is_empty() {
                    all_dependency_names.extend(names.clone());
                    dependency_groups
                        .push((format!("[project.optional-dependencies.{group}]"), names));
                }
            }
        }
        if let Some(scripts) = project.get("scripts").and_then(|v| v.as_table()) {
            let mut keys: Vec<&str> = scripts.keys().map(String::as_str).collect();
            keys.sort_unstable();
            if !keys.is_empty() {
                let lines: Vec<String> = keys.iter().map(|key| format!("- {key}")).collect();
                out.push(
                    file_verified(
                        KnowledgeKind::Feature,
                        "Python console scripts",
                        format!("Console scripts declared in {rel}:\n{}", lines.join("\n")),
                        rel,
                    )
                    .with_tags(["manifest", "python", "scripts"]),
                );
            }
        }
    }

    if let Some(poetry) = value
        .get("tool")
        .and_then(|tool| tool.get("poetry"))
        .and_then(|poetry| poetry.as_table())
    {
        if identity.is_none() {
            if let Some(name) = poetry.get("name").and_then(|v| v.as_str()) {
                let version = poetry.get("version").and_then(|v| v.as_str());
                identity = Some((
                    name.to_string(),
                    version.map(str::to_string),
                    "[tool.poetry]",
                ));
            }
        }
        if let Some(dependencies) = poetry.get("dependencies").and_then(|v| v.as_table()) {
            let mut names: Vec<String> = dependencies
                .keys()
                .filter(|key| key.as_str() != "python")
                .cloned()
                .collect();
            names.sort_by_key(|name| name.to_ascii_lowercase());
            if !names.is_empty() {
                all_dependency_names.extend(names.clone());
                dependency_groups.push(("[tool.poetry.dependencies]".to_string(), names));
            }
        }
        let mut dev_tables: Vec<(String, &toml::Value)> = Vec::new();
        if let Some(dev) = poetry.get("dev-dependencies") {
            dev_tables.push(("[tool.poetry.dev-dependencies]".to_string(), dev));
        }
        if let Some(group_dev) = poetry
            .get("group")
            .and_then(|groups| groups.get("dev"))
            .and_then(|dev| dev.get("dependencies"))
        {
            dev_tables.push((
                "[tool.poetry.group.dev.dependencies]".to_string(),
                group_dev,
            ));
        }
        for (label, table) in dev_tables {
            if let Some(table) = table.as_table() {
                let mut names: Vec<String> = table.keys().cloned().collect();
                names.sort_by_key(|name| name.to_ascii_lowercase());
                if !names.is_empty() {
                    all_dependency_names.extend(names.clone());
                    dependency_groups.push((label, names));
                }
            }
        }
    }

    if value
        .get("tool")
        .and_then(|tool| tool.get("pytest"))
        .is_some()
    {
        pytest_declared = true;
    }

    if let Some((name, version, origin)) = identity {
        let title = match &version {
            Some(version) => format!("Python package: {name} {version}"),
            None => format!("Python package: {name}"),
        };
        let mut lines = vec![format!("Name: {name}")];
        if let Some(version) = &version {
            lines.push(format!("Version: {version}"));
        }
        lines.push(format!("Declared in: {rel} ({origin})"));
        out.push(
            file_verified(KnowledgeKind::Identity, title, lines.join("\n"), rel)
                .with_tags(["manifest", "python"]),
        );
    }

    if !dependency_groups.is_empty() {
        let lines: Vec<String> = dependency_groups
            .iter()
            .map(|(group, names)| format!("{group} {}", names.join(", ")))
            .collect();
        out.push(
            file_verified(
                KnowledgeKind::Fact,
                format!("Declared Python dependencies ({rel})"),
                format!("Dependency names declared in {rel}:\n{}", lines.join("\n")),
                rel,
            )
            .with_tags(["manifest", "python", "dependencies"]),
        );
    }

    out.extend(python_framework_entries(
        rel,
        &all_dependency_names,
        pytest_declared,
    ));
    out
}

fn go_manifest(rel: &str, content: &str) -> Vec<NewKnowledge> {
    let mut module: Option<String> = None;
    let mut go_version: Option<String> = None;
    let mut requires: BTreeMap<String, String> = BTreeMap::new();
    let mut in_require_block = false;

    for raw_line in content.lines() {
        let line = match raw_line.split_once("//") {
            Some((before, _)) => before.trim(),
            None => raw_line.trim(),
        };
        if line.is_empty() {
            continue;
        }
        if in_require_block {
            if line.starts_with(')') {
                in_require_block = false;
                continue;
            }
            let mut parts = line.split_whitespace();
            if let (Some(path), Some(version)) = (parts.next(), parts.next()) {
                requires.insert(path.to_string(), version.to_string());
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("module") {
            if rest.is_empty() || rest.starts_with(char::is_whitespace) {
                if let Some(first) = rest.split_whitespace().next() {
                    module = Some(first.trim_matches('"').to_string());
                }
                continue;
            }
        }
        if let Some(rest) = line.strip_prefix("go") {
            if rest.starts_with(char::is_whitespace) {
                if let Some(first) = rest.split_whitespace().next() {
                    go_version = Some(first.to_string());
                }
                continue;
            }
        }
        if let Some(rest) = line.strip_prefix("require") {
            if !rest.is_empty() && !rest.starts_with(char::is_whitespace) && !rest.starts_with('(')
            {
                continue;
            }
            let rest = rest.trim();
            if rest == "(" {
                in_require_block = true;
            } else if !rest.is_empty() {
                let mut parts = rest.split_whitespace();
                if let (Some(path), Some(version)) = (parts.next(), parts.next()) {
                    requires.insert(path.to_string(), version.to_string());
                }
            }
        }
    }

    let Some(module) = module else {
        return vec![unreadable_manifest(rel, "no module directive found")];
    };

    let mut out = Vec::new();
    let mut lines = vec![format!("Module: {module}")];
    if let Some(version) = &go_version {
        lines.push(format!("Go version: {version}"));
    }
    lines.push(format!("Declared in: {rel}"));
    out.push(
        file_verified(
            KnowledgeKind::Identity,
            format!("Go module: {module}"),
            lines.join("\n"),
            rel,
        )
        .with_tags(["manifest", "go"]),
    );

    if !requires.is_empty() {
        let dep_lines: Vec<String> = requires
            .iter()
            .map(|(path, version)| format!("- {path} {version}"))
            .collect();
        out.push(
            file_verified(
                KnowledgeKind::Fact,
                format!("Declared Go dependencies ({rel})"),
                format!(
                    "Required modules declared in {rel} ({} total):\n{}",
                    requires.len(),
                    dep_lines.join("\n")
                ),
                rel,
            )
            .with_tags(["manifest", "go", "dependencies"]),
        );
    }

    out
}

fn requirements_manifest(rel: &str, content: &str) -> Vec<NewKnowledge> {
    let names = sorted_unique_requirements(content.lines().filter(|line| {
        // Skip pip options such as `-r other.txt` or `--index-url ...`; they
        // are not dependency names and may carry credentials in URLs.
        !line.trim_start().starts_with('-')
    }));
    if names.is_empty() {
        return Vec::new();
    }
    let lines: Vec<String> = names.iter().map(|name| format!("- {name}")).collect();
    let mut out = vec![file_verified(
        KnowledgeKind::Fact,
        format!("Declared Python dependencies ({rel})"),
        format!(
            "Requirement names listed in {rel} ({} total):\n{}",
            names.len(),
            lines.join("\n")
        ),
        rel,
    )
    .with_tags(["manifest", "python", "dependencies"])];
    out.extend(python_framework_entries(rel, &names, false));
    out
}

fn pom_manifest(rel: &str) -> Vec<NewKnowledge> {
    vec![file_verified(
        KnowledgeKind::Fact,
        format!("Maven build file present ({rel})"),
        format!(
            "{rel} is a Maven project object model file. \
             Dependencies and plugins are not parsed by KERNEL; this entry records only the file's presence."
        ),
        rel,
    )
    .with_tags(["manifest", "maven"])]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{scan_project, ScannedFile};
    use kernel_core::paths::ProjectPaths;
    use tempfile::tempdir;

    fn write(root: &Path, rel: &str, contents: &str) {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, contents).unwrap();
    }

    #[test]
    fn cargo_manifest_facts_and_invalid_toml_gap() {
        let content = r#"
[package]
name = "demo"
version = "0.2.0"
edition = "2021"

[dependencies]
serde = "1"
anyhow = "1"

[dev-dependencies]
tempfile = "3"

[workspace]
members = ["crates/a", "crates/b"]

[workspace.dependencies]
toml = "1"
"#;
        let entries = derive_file_knowledge("Cargo.toml", content);
        assert!(entries.iter().any(|e| e.title == "Rust package: demo 0.2.0"
            && e.kind == KnowledgeKind::Identity
            && e.source_path.as_deref() == Some("Cargo.toml")));
        let deps = entries
            .iter()
            .find(|e| e.title == "Declared Rust dependencies (Cargo.toml)")
            .unwrap();
        assert!(deps.content.contains("anyhow, serde"));
        assert!(deps.content.contains("tempfile"));
        assert!(deps.content.contains("toml"));
        assert!(entries
            .iter()
            .any(|e| e.title == "Cargo workspace members" && e.content.contains("crates/a")));

        let broken = derive_file_knowledge("Cargo.toml", "[package\nname = ");
        assert_eq!(broken.len(), 1);
        assert_eq!(broken[0].provenance, Provenance::Unknown);
        assert_eq!(broken[0].source_path.as_deref(), Some("Cargo.toml"));
        assert_eq!(broken[0].confidence, Some(0.0));
    }

    #[test]
    fn package_json_facts() {
        let content = r#"{
            "name": "web-app",
            "version": "1.4.0",
            "type": "module",
            "scripts": {"build": "tsc", "test": "vitest"},
            "dependencies": {"react": "^18"},
            "devDependencies": {"vitest": "^1", "@playwright/test": "^1"},
            "workspaces": ["packages/*"]
        }"#;
        let entries = derive_file_knowledge("web/package.json", content);
        assert!(entries
            .iter()
            .any(|e| e.title == "Node package: web-app 1.4.0"));
        assert!(entries.iter().any(|e| e.title == "npm scripts"
            && e.content.contains("test: vitest")
            && e.kind == KnowledgeKind::Feature));
        let frameworks = entries
            .iter()
            .find(|e| e.title.starts_with("JavaScript test framework(s):"))
            .unwrap();
        assert!(frameworks.title.contains("playwright"));
        assert!(frameworks.title.contains("vitest"));
        assert!(entries.iter().any(|e| e.title == "npm workspaces"));

        let broken = derive_file_knowledge("package.json", "{not json");
        assert_eq!(broken[0].provenance, Provenance::Unknown);
        assert_eq!(broken[0].source_path.as_deref(), Some("package.json"));
    }

    #[test]
    fn pyproject_go_and_requirements_facts() {
        let pyproject = r#"
[project]
name = "ml-tool"
version = "0.1.0"
dependencies = ["requests>=2", "pytest>=8"]

[project.scripts]
ml-tool = "ml_tool.cli:main"
"#;
        let entries = derive_file_knowledge("pyproject.toml", pyproject);
        assert!(entries
            .iter()
            .any(|e| e.title == "Python package: ml-tool 0.1.0"));
        let deps = entries
            .iter()
            .find(|e| e.title == "Declared Python dependencies (pyproject.toml)")
            .unwrap();
        assert!(deps.content.contains("pytest, requests"));
        assert!(entries
            .iter()
            .any(|e| e.title == "Python test framework(s): pytest"));

        let go_mod = "module example.com/demo\n\ngo 1.22\n\nrequire (\n\tgithub.com/a/b v1.2.3 // indirect\n\tgithub.com/c/d v0.1.0\n)\n";
        let go_entries = derive_file_knowledge("go.mod", go_mod);
        assert!(go_entries
            .iter()
            .any(|e| e.title == "Go module: example.com/demo"
                && e.content.contains("Go version: 1.22")));
        let go_deps = go_entries
            .iter()
            .find(|e| e.title == "Declared Go dependencies (go.mod)")
            .unwrap();
        assert!(go_deps.content.contains("github.com/a/b v1.2.3"));
        assert!(go_deps.content.contains("github.com/c/d v0.1.0"));

        let requirements = "# deps\nDjango==5.0\nrequests[socks]>=2  # http\n-r other.txt\n--index-url https://user:pass@example.com\npytest\n";
        let req_entries = derive_file_knowledge("requirements-dev.txt", requirements);
        let req_deps = req_entries
            .iter()
            .find(|e| e.title == "Declared Python dependencies (requirements-dev.txt)")
            .unwrap();
        assert!(req_deps.content.contains("Django"));
        assert!(req_deps.content.contains("requests"));
        assert!(!req_deps.content.contains("user:pass"));
        assert!(!req_deps.content.contains("other.txt"));
        assert!(req_entries
            .iter()
            .any(|e| e.title == "Python test framework(s): pytest"));

        let pom = derive_file_knowledge("pom.xml", "<project/>");
        assert_eq!(pom[0].title, "Maven build file present (pom.xml)");
    }

    #[test]
    fn global_reconstruction_without_git_reports_honest_gaps() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        write(root, "README.md", "# Demo Project\n\nDescription.\n");
        write(
            root,
            "Cargo.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
        );
        write(
            root,
            "src/lib.rs",
            "pub fn add(a: i32, b: i32) -> i32 { a + b }\n",
        );
        write(
            root,
            "crates/sub/Cargo.toml",
            "[package]\nname = \"sub\"\nversion = \"0.1.0\"\n",
        );

        let project = ProjectPaths::new(root);
        let mut config = ProjectConfig::default();
        config.project.name = "demo".into();
        let scanned = scan_project(&project, &config).unwrap().files;
        let entries = derive_global_knowledge(&project, &config, &scanned);

        let titles: Vec<&str> = entries.iter().map(|e| e.title.as_str()).collect();
        assert!(titles.contains(&"Project identity"));
        assert!(titles.contains(&"Git history unavailable"));
        assert!(titles.contains(&"Languages detected"));
        assert!(titles.contains(&"Documentation files present"));
        assert!(titles.contains(&"No automated tests detected"));
        assert!(titles.contains(&"No existing agent configuration files detected"));
        assert!(titles.contains(&"Inferred layout map"));
        let component = entries
            .iter()
            .find(|e| e.title == "Workspace crate `sub` at crates/sub")
            .expect("crate component fact");
        assert_eq!(component.provenance, Provenance::Inferred);
        assert_eq!(component.source_path.as_deref(), Some("crates/sub"));

        let git_gap = entries
            .iter()
            .find(|e| e.title == "Git history unavailable")
            .unwrap();
        assert_eq!(git_gap.provenance, Provenance::Unknown);
        assert!(git_gap.content.contains("does not reconstruct"));
        assert!(git_gap.source_path.is_none());

        let primary = entries
            .iter()
            .find(|e| e.title.starts_with("Primary language appears to be"))
            .unwrap();
        assert_eq!(primary.provenance, Provenance::Inferred);
        assert!(primary.confidence.unwrap() <= 0.9);

        let layout = entries
            .iter()
            .find(|e| e.title == "Inferred layout map")
            .unwrap();
        assert!(layout.content.contains("src/"));
        assert!(layout.content.contains("application source"));
        assert_eq!(layout.provenance, Provenance::Inferred);
    }

    #[test]
    fn global_reconstruction_with_git_and_components() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        write(
            root,
            "Cargo.toml",
            "[workspace]\nmembers = [\"crates/alpha\"]\n",
        );
        write(
            root,
            "crates/alpha/Cargo.toml",
            "[package]\nname = \"alpha\"\nversion = \"0.1.0\"\n",
        );
        write(
            root,
            "crates/alpha/src/lib.rs",
            "#[cfg(test)]\nmod tests { #[test] fn t() {} }\n",
        );
        write(root, "tests/integration.rs", "#[test]\nfn works() {}\n");
        write(root, ".git/HEAD", "ref: refs/heads/main\n");
        write(
            root,
            ".git/refs/heads/main",
            "0123456789abcdef0123456789abcdef01234567\n",
        );

        let project = ProjectPaths::new(root);
        let config = ProjectConfig::default();
        let scanned: Vec<ScannedFile> = scan_project(&project, &config).unwrap().files;
        let entries = derive_global_knowledge(&project, &config, &scanned);

        let git = entries
            .iter()
            .find(|e| e.title == "Git repository detected")
            .unwrap();
        assert_eq!(git.source.as_deref(), Some("git:HEAD"));
        assert!(git.content.contains("Branch: main"));
        assert!(git.content.contains("0123456789abcdef"));
        assert!(!entries.iter().any(|e| e.title == "Git history unavailable"));

        let tests = entries
            .iter()
            .find(|e| e.title.starts_with("Test signals:"))
            .unwrap();
        assert!(tests.content.contains("Test-category files: 1"));
        assert!(tests.title.contains("rust (2)"));

        let component = entries
            .iter()
            .find(|e| e.title == "Workspace crate `alpha` at crates/alpha")
            .unwrap();
        assert_eq!(component.kind, KnowledgeKind::Component);
        assert_eq!(component.provenance, Provenance::Inferred);
        assert_eq!(component.source_path.as_deref(), Some("crates/alpha"));
        assert!(component.confidence.unwrap() <= 0.7);
    }

    #[test]
    fn redaction_is_applied_to_generated_text() {
        let redacted = finalize_entries(
            vec![NewKnowledge::verified(
                KnowledgeKind::Fact,
                "Token",
                "api_key = \"sk-1234567890abcdef1234567890abcdef\"",
                "test",
            )],
            &Redactor::new(),
        );
        assert!(!redacted[0]
            .content
            .contains("sk-1234567890abcdef1234567890abcdef"));
    }
}
