//! KERNEL core: shared identity, configuration, paths and domain models.
//!
//! KERNEL is a local-first, harness-agnostic runtime for AI coding agents.
//! This crate intentionally contains no I/O beyond configuration and registry
//! file handling, so every other crate can depend on it cheaply.

pub mod action;
pub mod config;
pub mod error;
pub mod ids;
pub mod models;
pub mod paths;
pub mod provenance;
pub mod registry;

pub use error::{KernelError, Result};

/// Human-readable product name used in diagnostics and generated documents.
pub const PRODUCT_NAME: &str = "KERNEL";

/// Semantic version of the KERNEL workspace.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Version of the Universal Hook Protocol event envelope.
pub const PROTOCOL_VERSION: &str = "1.0";

/// Directory created inside a project to hold KERNEL data.
pub const KERNEL_DIR: &str = ".kernel";

/// Relative path of the authoritative project database inside `.kernel/`.
pub const DB_RELATIVE_PATH: &str = "state/kernel.db";

/// Default maximum context budget in estimated tokens.
pub const DEFAULT_CONTEXT_TOKENS: usize = 4000;

/// Owner marker assigned to knowledge derived automatically by project
/// reconstruction. Only entries with this owner are ever replaced or deleted
/// by indexing; user- or agent-created entries are always preserved.
pub const DERIVED_OWNER: &str = "kern";
