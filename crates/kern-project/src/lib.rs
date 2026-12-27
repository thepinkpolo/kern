//! Project initialization, reconstruction, incremental indexing, Markdown
//! exports and checkpoints for Kern.
//!
//! Kern is a local-first, harness-agnostic runtime for AI coding agents.
//! This crate owns everything that turns an existing project directory into
//! verified baseline knowledge inside `.kern/`:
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
pub mod symbols;

pub use checkpoint::{
    apply_restore, create_checkpoint, list_checkpoints, load_checkpoint, preview_restore,
    CheckpointCreateOptions, CheckpointFile, CheckpointManifest, CheckpointSummary, RestoreAction,
    RestoreEntry, RestorePreview, RestoreResult,
};
pub use export::{
    export_markdown, export_markdown_with_redactor, render_all, render_all_with_redactor,
    render_section, render_section_with_redactor, ExportSection,
};
pub use gitinfo::{read_git_summary, GitSummary};
pub use init::{
    adopt_project, auto_refresh_project, auto_refresh_within, initialize_project,
    rebuild_knowledge, rebuild_knowledge_with_redactor, refresh_project,
    refresh_project_with_redactor, InitOptions, InitReport, RefreshReport, AUTO_REFRESH_META_KEY,
};
pub use reconstruction::{
    derive_file_knowledge, derive_file_knowledge_with, derive_global_knowledge,
    derive_global_knowledge_with, GAP_TAG, GLOBAL_TAG,
};
pub use scan::{
    categorize_file, diff_files, language_for_path, scan_project, ScanOutput, ScannedFile,
};
pub use symbols::{extract_symbols, MAX_LINE_CHARS, MAX_SYMBOLS_PER_FILE};
