//! Versioned Universal Hook Protocol (UHP) for KERNEL.
//!
//! KERNEL normalizes lifecycle events from heterogeneous agent harnesses into
//! a single versioned [`EventEnvelope`] whose schema version is
//! [`EVENT_SCHEMA_VERSION`] (`"1.0"`). Harness adapters translate their native
//! hook payloads into [`EventKind`] values, and the policy layer maps tool
//! calls to deterministic [`ToolAction`]s through [`tool_action`].
//!
//! # Protocol modules
//!
//! - [`event`]: versioned event envelope, event kinds and tool action mapping.
//! - [`capability`]: adapter capability manifests and [`AdapterRegistry`].
//!
//! # Honesty rules
//!
//! - Adapter manifests record only capabilities that were verified against
//!   official documentation or directly observed runtime behavior. All built-in
//!   manifests keep `runtime_tested = false` until the KERNEL adapter itself
//!   has been exercised end to end.
//! - [`Support::Partial`] and [`Support::Unknown`] are distinct: partial means
//!   a documented mechanism covers only part of the behavior or carries
//!   caveats in `notes`; unknown means KERNEL has no verified evidence.
//! - Unsupported capabilities degrade gracefully. Callers must consult the
//!   manifest before relying on blocking, input modification, context
//!   injection or transcript access, and must never present a cooperative
//!   check as a hard security boundary.
//! - Capability claims describe what a harness *can* do, not what a specific
//!   user configuration has enabled.

pub mod capability;
pub mod event;

pub use capability::{
    builtin_adapters, AdapterManifest, AdapterRegistry, Capabilities, McpSupport, Mechanism,
    Support, Verification,
};
pub use event::{tool_action, EventEnvelope, EventKind, ToolAction, EVENT_SCHEMA_VERSION};
