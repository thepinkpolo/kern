use std::path::PathBuf;

/// Unified error type for KERNEL crates.
#[derive(Debug, thiserror::Error)]
pub enum KernelError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("TOML error: {0}")]
    Toml(#[from] toml::de::Error),

    #[error("configuration error: {0}")]
    Config(String),

    #[error("invalid input: {0}")]
    InvalidInput(String),

    #[error("storage error: {0}")]
    Storage(String),

    #[error("project is not initialized at {0} (run `kernel init` first)")]
    NotInitialized(PathBuf),

    #[error("project is already initialized at {0}")]
    AlreadyInitialized(PathBuf),

    #[error("project root not found for {0}")]
    ProjectNotFound(PathBuf),

    #[error("policy denied the operation: {0}")]
    PolicyDenied(String),

    #[error("coordination conflict: {0}")]
    Conflict(String),

    #[error("resource not found: {0}")]
    NotFound(String),

    #[error("operation is not supported by this integration: {0}")]
    Unsupported(String),
}

impl From<toml::ser::Error> for KernelError {
    fn from(err: toml::ser::Error) -> Self {
        KernelError::Config(err.to_string())
    }
}

/// Convenience result alias used across the workspace.
pub type Result<T> = std::result::Result<T, KernelError>;
