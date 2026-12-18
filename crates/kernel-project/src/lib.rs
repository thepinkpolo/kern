//! Project initialization, reconstruction, incremental indexing, Markdown
//! exports and checkpoints for KERNEL.
//!
//! KERNEL is a local-first, harness-agnostic runtime for AI coding agents.
//! This crate owns everything that turns an existing project directory into
//! verified baseline knowledge inside `.kernel/`:
//!
//! - [`init`]: initialize a project, refresh the index incrementally, rebuild
//!   derived knowledge;
//! - [`scan`]: scan, classify and diff project files without reading sensitive
//!   paths;
//! - [`reconstruction`]: evidence-only knowledge derivation with explicit
//!   provenance, confidence and unknown gaps;
//! - [`gitinfo`]: read-only `.git` metadata parsing (no Git binary, no history
//!   enumeration);
//! - [`export`]: deterministic Markdown sections and portable `knowledge.json`;
//! - [`checkpoint`]: explicit, previewable snapshots of indexed project files.

pub mod checkpoint;
pub mod export;
pub mod gitinfo;
pub mod init;
pub mod reconstruction;
pub mod scan;

pub use checkpoint::{
    apply_restore, create_checkpoint, list_checkpoints, load_checkpoint, preview_restore,
    CheckpointCreateOptions, CheckpointFile, CheckpointManifest, CheckpointSummary, RestoreAction,
    RestoreEntry, RestorePreview, RestoreResult,
};
pub use export::{export_markdown, render_all, render_section, ExportSection};
pub use gitinfo::{read_git_summary, GitSummary};
pub use init::{
    initialize_project, rebuild_knowledge, refresh_project, InitOptions, InitReport, RefreshReport,
};
pub use reconstruction::{derive_file_knowledge, derive_global_knowledge};
pub use scan::{
    categorize_file, diff_files, language_for_path, scan_project, ScanOutput, ScannedFile,
};
