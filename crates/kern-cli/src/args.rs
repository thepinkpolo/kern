//! Command-line interface definitions.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

#[derive(Parser, Debug)]
#[command(
    name = "kern",
    version,
    about = "Kern — universal, local-first runtime for AI coding agents",
    long_about = "Kern is a local-first, harness-agnostic runtime for AI coding agents.\n\
It provides persistent project intelligence, deterministic policies, cooperative\n\
coordination, audit and continuity across harnesses. No cloud, no telemetry.",
    propagate_version = true
)]
pub struct Cli {
    /// Emit machine-readable JSON instead of human-readable text.
    #[arg(long, global = true)]
    pub json: bool,

    /// Start project discovery from this directory instead of the current one.
    #[arg(long, global = true, value_name = "DIR")]
    pub dir: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Initialize Kern in an existing project (never modifies source files).
    Init(InitArgs),
    /// Run read-only diagnostics on the environment, integrations and project.
    Doctor,
    /// Show a project overview: knowledge, index, sessions, tasks and locks.
    Status,
    /// Incrementally scan project files and refresh derived knowledge.
    Index(IndexArgs),
    /// Write human-readable Markdown and JSON exports into .kern/exports.
    Export,
    /// Manage agent sessions.
    Sessions {
        #[command(subcommand)]
        command: SessionsCommand,
    },
    /// Manage tasks, ownership, dependencies and handoffs.
    Tasks {
        #[command(subcommand)]
        command: TasksCommand,
    },
    /// Build a budgeted context pack for a task query.
    Context(ContextArgs),
    /// Locate likely code definitions for a prompt as path:line hints.
    Locate(LocateArgs),
    /// Manage persistent project knowledge.
    Knowledge {
        #[command(subcommand)]
        command: KnowledgeCommand,
    },
    /// Inspect and evaluate deterministic project policies.
    Policies {
        #[command(subcommand)]
        command: PoliciesCommand,
    },
    /// Manage cooperative, expiring file/resource locks.
    Locks {
        #[command(subcommand)]
        command: LocksCommand,
    },
    /// Inspect, prune and export the audit trail.
    Audit {
        #[command(subcommand)]
        command: AuditCommand,
    },
    /// Inspect token/usage accounting (measured vs estimated).
    Usage {
        #[command(subcommand)]
        command: UsageCommand,
    },
    /// Run and inspect recorded local quality gates.
    Check {
        #[command(subcommand)]
        command: CheckCommand,
    },
    /// Inspect repeated command failure signatures.
    Failures {
        #[command(subcommand)]
        command: FailuresCommand,
    },
    /// Send and read project-scoped messages between sessions.
    Messages {
        #[command(subcommand)]
        command: MessagesCommand,
    },
    /// Create and inspect recovery checkpoints.
    Checkpoint {
        #[command(subcommand)]
        command: CheckpointCommand,
    },
    /// Preview or apply restoration from a checkpoint.
    Restore(RestoreArgs),
    /// List and validate declarative plugin manifests.
    Plugins {
        #[command(subcommand)]
        command: PluginsCommand,
    },
    /// Print or apply integration snippets for an agent harness.
    Integrate(IntegrateArgs),
    /// Run the MCP server over stdio (newline-delimited JSON-RPC).
    Mcp(McpArgs),
    /// Handle a harness hook event read as JSON from stdin.
    Hook(HookArgs),
    /// Remove Kern from this project (preview unless --yes).
    Uninstall(UninstallArgs),
}

#[derive(Args, Debug)]
pub struct InitArgs {
    /// Project directory (defaults to the current directory).
    pub path: Option<PathBuf>,
    /// Override the project display name.
    #[arg(long)]
    pub name: Option<String>,
    /// Short project description stored in config.
    #[arg(long)]
    pub description: Option<String>,
    /// Create the project without scanning or indexing files.
    #[arg(long)]
    pub no_index: bool,
}

#[derive(Args, Debug)]
pub struct IndexArgs {
    /// Re-derive all project knowledge instead of only changed files.
    #[arg(long)]
    pub rebuild: bool,
}

#[derive(Args, Debug)]
pub struct ContextArgs {
    /// Task description or question used to rank knowledge.
    #[arg(long, short)]
    pub query: Option<String>,
    /// Override the configured token budget (minimum 64).
    #[arg(long)]
    pub max_tokens: Option<usize>,
    /// Session id recorded on the usage event.
    #[arg(long)]
    pub session: Option<String>,
    /// Build a session recovery bundle (requires --session).
    #[arg(long)]
    pub recover: bool,
    /// Print the complete pack object as JSON (same as global --json).
    #[arg(long)]
    pub show_meta: bool,
}

#[derive(Args, Debug)]
pub struct LocateArgs {
    /// Prompt, question or identifiers describing the code to locate.
    #[arg(required = true, num_args = 1..)]
    pub query: Vec<String>,
    /// Maximum number of hints to print.
    #[arg(long, default_value_t = 5)]
    pub limit: usize,
}

#[derive(Subcommand, Debug)]
pub enum SessionsCommand {
    /// List sessions (active only unless --all).
    List {
        #[arg(long)]
        all: bool,
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    /// Register (or resume) a session.
    Register {
        #[arg(long)]
        harness: String,
        /// Harness-side session id; registering again resumes the session.
        #[arg(long)]
        external_id: Option<String>,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        worktree: Option<String>,
        /// JSON object stored as session metadata.
        #[arg(long)]
        metadata: Option<String>,
    },
    /// Send a heartbeat for an active session.
    Heartbeat { session: String },
    /// End an active session.
    End { session: String },
}

#[derive(Subcommand, Debug)]
pub enum TasksCommand {
    /// List tasks (non-terminal by default).
    List {
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        owner: Option<String>,
        /// Include done and abandoned tasks.
        #[arg(long)]
        all: bool,
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    /// Create a task.
    Add {
        title: String,
        #[arg(long, default_value = "")]
        description: String,
        #[arg(long, default_value = "normal")]
        priority: String,
        /// Project-relative file this task expects to touch (repeatable).
        #[arg(long = "file")]
        files: Vec<String>,
        /// Dependency task id (repeatable).
        #[arg(long = "depends-on")]
        depends_on: Vec<String>,
        /// Actor session id recorded as creator.
        #[arg(long)]
        session: Option<String>,
        /// Create even if an active task with the same title exists.
        #[arg(long)]
        allow_duplicate: bool,
    },
    /// Show a task with dependencies.
    Show { task_id: String },
    /// Claim an open task for a session.
    Claim {
        task_id: String,
        #[arg(long)]
        session: String,
    },
    /// Release ownership of a task.
    Release {
        task_id: String,
        #[arg(long)]
        session: String,
    },
    /// Mark a task done; evidence is mandatory.
    Complete {
        task_id: String,
        #[arg(long)]
        evidence: String,
        #[arg(long)]
        session: Option<String>,
    },
    /// Change task status (open, in_progress, blocked, abandoned).
    Status {
        task_id: String,
        status: String,
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        note: Option<String>,
    },
    /// Update description, priority or declared files.
    Update {
        task_id: String,
        #[arg(long)]
        description: Option<String>,
        #[arg(long)]
        priority: Option<String>,
        /// Comma-separated file list (or repeat --file).
        #[arg(long = "file")]
        files: Vec<String>,
        #[arg(long)]
        session: Option<String>,
    },
    /// Add a dependency (this task depends on another).
    DepAdd { task_id: String, depends_on: String },
    /// Remove a dependency.
    DepRemove { task_id: String, depends_on: String },
    /// Hand a task to another active session.
    Handoff {
        task_id: String,
        #[arg(long)]
        from: String,
        #[arg(long)]
        to: String,
        #[arg(long, default_value = "")]
        note: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum KnowledgeCommand {
    /// List knowledge entries.
    List {
        #[arg(long)]
        kind: Option<String>,
        #[arg(long)]
        provenance: Option<String>,
        #[arg(long)]
        critical: bool,
        #[arg(long)]
        tag: Option<String>,
        /// Exclude entries marked stale.
        #[arg(long)]
        fresh: bool,
        #[arg(long, default_value_t = 200)]
        limit: usize,
    },
    /// Full-text search knowledge.
    Search {
        query: String,
        #[arg(long, default_value_t = 10)]
        limit: usize,
        #[arg(long)]
        include_stale: bool,
    },
    /// Add human-confirmed knowledge (redacted before storage).
    Add {
        #[arg(long)]
        kind: String,
        #[arg(long)]
        title: String,
        #[arg(long)]
        content: String,
        #[arg(long)]
        source: Option<String>,
        #[arg(long = "tag")]
        tags: Vec<String>,
        #[arg(long)]
        critical: bool,
        /// Provenance: user_confirmed (default), verified_fact, inferred, unknown, imported_untrusted.
        #[arg(long, default_value = "user_confirmed")]
        provenance: String,
        /// Confidence 0..1 (inferred defaults to 0.5 and is capped at 0.9).
        #[arg(long)]
        confidence: Option<f64>,
    },
    /// Show a single entry.
    Show { id: String },
    /// Delete a knowledge entry.
    Remove { id: String },
    /// Promote an entry to user_confirmed (human verification).
    Confirm { id: String },
    /// Rebuild the FTS5 index from the authoritative knowledge table.
    RebuildIndex,
}

#[derive(Subcommand, Debug)]
pub enum PoliciesCommand {
    /// List compiled policy rules.
    List,
    /// Evaluate a proposed action against project policies.
    Check {
        /// file_write, file_delete, command, dependency_add, deploy, network
        action: String,
        /// Path, command, dependency name or target.
        target: String,
        #[arg(long)]
        session: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum LocksCommand {
    /// List active locks (include expired with --all).
    List {
        #[arg(long)]
        all: bool,
    },
    /// Acquire or renew a lock. Plain paths are treated as `file:<path>`.
    Acquire {
        resource: String,
        #[arg(long)]
        session: String,
        #[arg(long, default_value = "exclusive")]
        mode: String,
        #[arg(long)]
        reason: Option<String>,
        #[arg(long)]
        ttl: Option<u64>,
    },
    /// Release a lock held by a session (or force-release any holder).
    Release {
        resource: String,
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        force: bool,
    },
    /// Extend a lock's expiry.
    Renew {
        resource: String,
        #[arg(long)]
        session: String,
        #[arg(long)]
        ttl: Option<u64>,
    },
    /// Delete expired locks.
    Expire,
}

#[derive(Subcommand, Debug)]
pub enum AuditCommand {
    /// List audit records (newest first).
    List {
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long)]
        outcome: Option<String>,
        #[arg(long)]
        action: Option<String>,
        #[arg(long)]
        subject: Option<String>,
        #[arg(long)]
        since: Option<String>,
    },
    /// Apply configured retention to audit, usage and ended sessions.
    Prune,
    /// Export audit records as JSON Lines.
    Export {
        #[arg(long, default_value_t = 10000)]
        limit: usize,
        #[arg(long)]
        outcome: Option<String>,
        #[arg(long)]
        action: Option<String>,
        #[arg(long)]
        since: Option<String>,
        /// Write to a file instead of stdout (must not already exist unless --force).
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(long)]
        force: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum UsageCommand {
    /// Summarize measured consumption, estimates and Kern overhead.
    Summary {
        #[arg(long)]
        since: Option<String>,
    },
    /// Show tokens measured from harness transcripts, per session.
    Sessions {
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// List recent usage events.
    List {
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long)]
        since: Option<String>,
    },
    /// Record measured token usage reported by a harness integration.
    Record {
        /// Operation label, e.g. `claude-code.turn`.
        #[arg(long, default_value = "harness.usage")]
        operation: String,
        /// Registered session id the usage belongs to.
        #[arg(long)]
        session: Option<String>,
        /// Reported input tokens.
        #[arg(long)]
        input_tokens: Option<i64>,
        /// Reported output tokens.
        #[arg(long)]
        output_tokens: Option<i64>,
        /// Reported total tokens (must equal input + output when both are given).
        #[arg(long)]
        measured_tokens: Option<i64>,
        /// Provenance label for the measurement, e.g. `claude-code transcript`.
        #[arg(long)]
        source: Option<String>,
        /// Optional JSON object with extra provenance metadata.
        #[arg(long, value_name = "JSON")]
        details: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum CheckCommand {
    /// Run configured local quality gates and record their evidence.
    Run {
        /// Run only this configured gate (default: all gates).
        #[arg(long)]
        gate: Option<String>,
        /// Attach recorded evidence to this task for the optional completion gate.
        #[arg(long)]
        task: Option<String>,
        /// Registered session id recorded as the actor.
        #[arg(long)]
        session: Option<String>,
    },
    /// List recorded quality-gate runs (newest first).
    List {
        #[arg(long)]
        gate: Option<String>,
        #[arg(long)]
        task: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
}

#[derive(Subcommand, Debug)]
pub enum FailuresCommand {
    /// List failure signatures ordered by repeat count.
    List {
        #[arg(long)]
        all: bool,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Mark a failure signature resolved.
    Resolve { signature: String },
}

#[derive(Subcommand, Debug)]
pub enum MessagesCommand {
    /// Send a message from a session (direct or broadcast).
    Send {
        #[arg(long)]
        from: String,
        #[arg(long)]
        to: Option<String>,
        #[arg(long)]
        task: Option<String>,
        #[arg(long, default_value = "update")]
        kind: String,
        body: String,
    },
    /// Read messages for a session.
    Inbox {
        #[arg(long)]
        session: String,
        /// Include already-read messages.
        #[arg(long)]
        all: bool,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Mark a message read for a session.
    Read {
        #[arg(long)]
        session: String,
        message_id: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum CheckpointCommand {
    /// Capture all indexed files into a new checkpoint.
    Create {
        #[arg(long)]
        label: Option<String>,
    },
    /// List checkpoints.
    List,
    /// Show a checkpoint manifest.
    Show { id: String },
}

#[derive(Args, Debug)]
pub struct RestoreArgs {
    pub checkpoint_id: String,
    /// Apply the restore. Without this flag only a preview is printed.
    #[arg(long)]
    pub yes: bool,
}

#[derive(Subcommand, Debug)]
pub enum PluginsCommand {
    /// Discover and describe plugin manifests.
    List,
    /// Validate plugin manifests (non-zero exit if any is invalid).
    Validate,
}

#[derive(Args, Debug)]
pub struct IntegrateArgs {
    /// Harness id (currently: claude-code).
    pub adapter: String,
    /// Print configuration snippets without touching files (default unless --yes).
    #[arg(long, conflicts_with = "remove")]
    pub print: bool,
    /// Merge snippets into project config files after backing up existing files.
    #[arg(long, conflicts_with = "print")]
    pub yes: bool,
    /// Remove Kern-managed hooks and the Kern MCP entry (preview unless --yes).
    #[arg(long)]
    pub remove: bool,
}

#[derive(Args, Debug)]
pub struct McpArgs {
    /// Existing active session id to attach to (defaults to a fresh mcp session).
    #[arg(long)]
    pub session: Option<String>,
}

#[derive(Args, Debug)]
pub struct HookArgs {
    /// Harness adapter id (currently: claude-code).
    pub adapter: String,
}

#[derive(Args, Debug)]
pub struct UninstallArgs {
    /// Apply removal. Without this flag only the plan is printed.
    #[arg(long)]
    pub yes: bool,
    /// Also remove machine-level files in ~/.kern (registry + global config).
    #[arg(long)]
    pub purge_home: bool,
    /// Keep Kern hooks and the Kern MCP entry in harness config files.
    #[arg(long)]
    pub keep_integration: bool,
}
