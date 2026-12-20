//! Session registration, task ownership, handoffs, cooperative locks,
//! messaging and duplicate work detection.
//!
//! This crate is the high-level coordination layer over
//! [`kern_storage::Store`]. Every mutating operation delegates persistence
//! to the store and appends a structured audit record for observable state
//! changes. Advisory checks (duplicate titles, overlapping files, lock
//! conflicts) are surfaced deterministically so hooks and CLI commands do not
//! have to reimplement them.
//!
//! # Audit actions
//!
//! | Action | When |
//! | --- | --- |
//! | `task.create` | Task created (details include an overlap warning when relevant) |
//! | `task.claim` / `task.release` | Ownership claimed or released |
//! | `task.handoff` | Ownership transferred and handoff message sent |
//! | `task.complete` | Task completed with evidence (byte length only, never content) |
//! | `task.update` | Description, priority or files changed |
//! | `task.status` | Status changed through the non-terminal transition API |
//! | `task.dependency.add` / `task.dependency.remove` | Dependency edge changed |
//! | `session.register` / `session.end` | Session lifecycle |
//! | `lock.acquire` / `lock.renew` / `lock.release` / `lock.force_release` / `lock.expire` | Lock lifecycle |
//! | `message.send` / `message.read` | Message sent or marked read (never the body) |
//! | `failure.detected` | Failure signature recorded (repeated flag when count > 1) |
//!
//! Heartbeats deliberately do not produce audit records: they happen
//! frequently and would drown useful operational history in noise.

use std::collections::{BTreeSet, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use kern_core::action::normalize_rel_path;
use kern_core::config::{CoordinationSection, ProjectConfig};
use kern_core::ids::{now_rfc3339, timestamp_after_seconds};
use kern_core::models::{
    AuditOutcome, FailureRecord, Lock, LockMode, Message, MessageKind, NewAudit, NewSession,
    NewTask, Session, SessionStatus, Task, TaskPriority, TaskStatus,
};
use kern_core::{KernError, Result};
use kern_storage::{check_run_is_current_passing, Store, TaskFilter};

/// Upper bound on rows fetched for coordination scans and pairwise conflict
/// detection. This is intentionally generous: a single project is not expected
/// to hold anywhere near this many concurrent tasks or sessions, and a fixed
/// bound keeps SQL queries deterministic.
const SCAN_LIMIT: usize = 100_000;

/// Upper bound on the stale-session lookback window (100 years). Guards
/// timestamp arithmetic against absurd configuration values.
const MAX_STALE_WINDOW_SECONDS: u64 = 100 * 365 * 86_400;

/// Result of [`create_task`]: the created task plus any active tasks whose
/// declared files overlap with it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TaskCreation {
    pub task: Task,
    pub overlaps: Vec<Task>,
}

/// Result of [`handoff_task`]: the refreshed task (owned by the target
/// session) and the handoff message delivered to that session.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HandoffResult {
    pub task: Task,
    pub message: Message,
}

/// Result of [`report_failure`]: the failure record and whether this signature
/// has now been observed more than once.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FailureOutcome {
    pub record: FailureRecord,
    pub repeated: bool,
}

/// Two active tasks owned by different actors that declare at least one file
/// in common.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskConflict {
    pub task_a: String,
    pub task_b: String,
    pub owner_a: Option<String>,
    pub owner_b: Option<String>,
    pub shared_files: Vec<String>,
}

/// Operational coordination snapshot used by `kern doctor` and status views.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CoordinationHealth {
    /// Number of sessions currently marked active.
    pub active_sessions: usize,
    /// Active sessions whose last heartbeat is older than the configured
    /// staleness window.
    pub stale_sessions: Vec<Session>,
    /// Locks still present in the store whose expiry is at or before now.
    pub expired_locks: Vec<Lock>,
    /// Unexpired locks held by ended or missing sessions.
    pub locks_held_by_inactive_sessions: Vec<Lock>,
    /// Active task pairs with different owners sharing declared files.
    pub task_conflicts: Vec<TaskConflict>,
    /// Tasks in progress that nobody owns.
    pub unowned_in_progress_tasks: Vec<Task>,
}

// ----------------------------------------------------------------------
// Internal helpers
// ----------------------------------------------------------------------

fn require_session(store: &Store, session_id: &str) -> Result<Session> {
    store
        .get_session(session_id)?
        .ok_or_else(|| KernError::NotFound(format!("session `{session_id}`")))
}

fn require_active_session(store: &Store, session_id: &str) -> Result<Session> {
    let session = require_session(store, session_id)?;
    if session.status != SessionStatus::Active {
        return Err(KernError::Conflict(format!(
            "session `{session_id}` is ended"
        )));
    }
    Ok(session)
}

fn require_task(store: &Store, task_id: &str) -> Result<Task> {
    store
        .get_task(task_id)?
        .ok_or_else(|| KernError::NotFound(format!("task `{task_id}`")))
}

fn validate_actor(store: &Store, actor_session: Option<&str>) -> Result<()> {
    if let Some(actor) = actor_session {
        require_session(store, actor)?;
    }
    Ok(())
}

fn record_audit(
    store: &Store,
    actor: Option<&str>,
    action: &str,
    subject: Option<&str>,
    outcome: AuditOutcome,
    details: Value,
) -> Result<()> {
    let mut audit = NewAudit::info(action, details);
    audit.actor = actor.map(str::to_string);
    audit.subject = subject.map(str::to_string);
    audit.outcome = outcome;
    store.append_audit(&audit)?;
    Ok(())
}

fn record_info(
    store: &Store,
    actor: Option<&str>,
    action: &str,
    subject: Option<&str>,
    details: Value,
) -> Result<()> {
    record_audit(store, actor, action, subject, AuditOutcome::Info, details)
}

// ----------------------------------------------------------------------
// Tasks
// ----------------------------------------------------------------------

/// Create a task with duplicate-title and file-overlap checks.
///
/// * When `actor_session` is supplied it must exist; it becomes `created_by`
///   when the input does not already name a creator.
/// * If an active (non-terminal) task with the same normalized title exists,
///   creation fails with [`KernError::Conflict`] unless `allow_duplicate` is
///   `true`.
/// * Active tasks sharing any declared file are returned in `overlaps` and
///   flagged with a warning in the `task.create` audit record. Overlaps never
///   block creation; they are advisory.
pub fn create_task(
    store: &mut Store,
    input: &NewTask,
    actor_session: Option<&str>,
    allow_duplicate: bool,
) -> Result<TaskCreation> {
    validate_actor(store, actor_session)?;

    if !allow_duplicate {
        if let Some(existing) = store.find_active_by_title(&input.title)? {
            return Err(KernError::Conflict(format!(
                "an active task with the same title already exists: {} ({})",
                existing.id, existing.status
            )));
        }
    }

    // Detect overlaps before insertion so the new task never overlaps itself.
    let overlaps = store.find_overlapping_tasks(&input.files, None)?;

    let mut to_create = input.clone();
    if to_create.created_by.is_none() {
        to_create.created_by = actor_session.map(str::to_string);
    }
    let task = store.create_task(&to_create)?;

    let mut details = json!({
        "task_id": &task.id,
        "title": &task.title,
        "overlaps": overlaps.len(),
        "duplicate_allowed": allow_duplicate,
    });
    if !overlaps.is_empty() {
        details["warning"] = json!(format!(
            "task shares declared files with {} active task(s)",
            overlaps.len()
        ));
        details["overlap_ids"] = json!(overlaps.iter().map(|t| &t.id).collect::<Vec<_>>());
    }
    record_info(store, actor_session, "task.create", Some(&task.id), details)?;

    Ok(TaskCreation { task, overlaps })
}

/// Transfer ownership of a task from one active session to another.
///
/// The source session must currently own the task and the task must not be
/// terminal. The target session must exist and be active. Ownership is handed
/// over before a [`MessageKind::Handoff`] message is delivered to the target's
/// inbox. An empty or whitespace-only `note` is replaced with
/// `"Handoff of task <id>"`.
pub fn handoff_task(
    store: &mut Store,
    task_id: &str,
    from_session: &str,
    to_session: &str,
    note: &str,
) -> Result<HandoffResult> {
    require_session(store, from_session)?;
    let target = require_session(store, to_session)?;
    if from_session == to_session {
        return Err(KernError::InvalidInput(
            "handoff source and target sessions must differ".into(),
        ));
    }

    let task = require_task(store, task_id)?;
    if task.status.is_terminal() {
        return Err(KernError::Conflict(format!(
            "task `{task_id}` is {} and cannot be handed off",
            task.status
        )));
    }
    match task.owner_session.as_deref() {
        Some(owner) if owner == from_session => {}
        Some(owner) => {
            return Err(KernError::Conflict(format!(
                "task `{task_id}` is owned by session `{owner}`, not `{from_session}`"
            )));
        }
        None => {
            return Err(KernError::Conflict(format!(
                "task `{task_id}` is not owned by session `{from_session}`"
            )));
        }
    }
    if target.status != SessionStatus::Active {
        return Err(KernError::Conflict("target session is ended".into()));
    }

    let body = if note.trim().is_empty() {
        format!("Handoff of task {task_id}")
    } else {
        note.to_string()
    };
    // Ownership transfer and the handoff message commit atomically so a
    // concurrent claimant can never observe an unowned task mid-handoff.
    let (task, message) =
        store.transfer_task_with_message(task_id, from_session, to_session, &body)?;

    record_info(
        store,
        Some(from_session),
        "task.handoff",
        Some(task_id),
        json!({
            "task_id": task_id,
            "from_session": from_session,
            "to_session": to_session,
            "message_id": &message.id,
        }),
    )?;

    Ok(HandoffResult { task, message })
}

/// Claim a task for an active session (the session must exist).
pub fn claim_task(store: &Store, task_id: &str, session_id: &str) -> Result<Task> {
    require_session(store, session_id)?;
    let task = store.claim_task(task_id, session_id)?;
    record_info(
        store,
        Some(session_id),
        "task.claim",
        Some(task_id),
        json!({
            "task_id": task_id,
            "session_id": session_id,
            "status": task.status.as_str(),
        }),
    )?;
    Ok(task)
}

/// Release ownership of a task owned by `session_id`.
pub fn release_task(store: &Store, task_id: &str, session_id: &str) -> Result<Task> {
    require_session(store, session_id)?;
    let task = store.release_task(task_id, session_id)?;
    record_info(
        store,
        Some(session_id),
        "task.release",
        Some(task_id),
        json!({
            "task_id": task_id,
            "session_id": session_id,
            "status": task.status.as_str(),
        }),
    )?;
    Ok(task)
}

/// Enforce the optional task-completion quality gate.
///
/// When `checks.require_for_task_completion` is true and gates are configured,
/// the task must have a passing recorded check run for every configured gate
/// whose timestamp is at or after the task's last update. With the option
/// disabled (the default) this is a no-op. Read-only; called before
/// [`complete_task`] by CLI and MCP surfaces.
pub fn verify_task_completion_gate(
    store: &Store,
    config: &ProjectConfig,
    task_id: &str,
) -> Result<()> {
    if !config.checks.require_for_task_completion || config.checks.gates.is_empty() {
        return Ok(());
    }
    let task = store
        .get_task(task_id)?
        .ok_or_else(|| KernError::NotFound(format!("task `{task_id}`")))?;
    let mut missing = Vec::new();
    for gate in &config.checks.gates {
        match store.latest_check_run_for_task(task_id, &gate.name)? {
            Some(run) if check_run_is_current_passing(&run, &task.updated_at) => {}
            Some(run) => missing.push(format!(
                "{} (latest run at {} is {} and may predate the task update)",
                gate.name, run.ts, run.status
            )),
            None => missing.push(format!("{} (no recorded check run)", gate.name)),
        }
    }
    if !missing.is_empty() {
        return Err(KernError::Conflict(format!(
            "task completion quality gate requires passing `kern check run --task {task_id}` for: {}",
            missing.join(", ")
        )));
    }
    Ok(())
}

/// Mark a task done with completion evidence.
///
/// The evidence is stored on the task as provided (trimmed by storage), but
/// the audit record only carries its byte length so secret-like evidence never
/// leaks into the audit trail.
pub fn complete_task(
    store: &Store,
    task_id: &str,
    actor_session: Option<&str>,
    evidence: &str,
) -> Result<Task> {
    validate_actor(store, actor_session)?;
    let task = store.complete_task(task_id, actor_session, evidence)?;
    record_info(
        store,
        actor_session,
        "task.complete",
        Some(task_id),
        json!({
            "task_id": &task.id,
            "evidence_bytes": evidence.trim().len(),
        }),
    )?;
    Ok(task)
}

/// Update mutable task fields (description, priority, files).
pub fn update_task(
    store: &Store,
    task_id: &str,
    description: Option<&str>,
    priority: Option<TaskPriority>,
    files: Option<&[String]>,
    actor_session: Option<&str>,
) -> Result<Task> {
    validate_actor(store, actor_session)?;
    let mut updated_fields = Vec::new();
    if description.is_some() {
        updated_fields.push("description");
    }
    if priority.is_some() {
        updated_fields.push("priority");
    }
    if files.is_some() {
        updated_fields.push("files");
    }
    let task = store.update_task(task_id, description, priority, files)?;
    record_info(
        store,
        actor_session,
        "task.update",
        Some(task_id),
        json!({
            "task_id": &task.id,
            "updated_fields": updated_fields,
            "priority": task.priority.as_str(),
        }),
    )?;
    Ok(task)
}

/// Transition a task to a non-terminal status and record the previous status.
pub fn set_task_status(
    store: &Store,
    task_id: &str,
    status: TaskStatus,
    actor_session: Option<&str>,
    note: Option<&str>,
) -> Result<Task> {
    validate_actor(store, actor_session)?;
    let before = require_task(store, task_id)?;
    let task = store.set_task_status(task_id, status, actor_session, note)?;
    record_info(
        store,
        actor_session,
        "task.status",
        Some(task_id),
        json!({
            "task_id": &task.id,
            "from": before.status.as_str(),
            "to": task.status.as_str(),
        }),
    )?;
    Ok(task)
}

/// Add a dependency edge (`task_id` depends on `depends_on`).
pub fn add_dependency(store: &Store, task_id: &str, depends_on: &str) -> Result<Task> {
    let task = store.add_task_dependency(task_id, depends_on)?;
    record_info(
        store,
        None,
        "task.dependency.add",
        Some(task_id),
        json!({
            "task_id": task_id,
            "depends_on": depends_on,
            "dependencies": &task.dependencies,
        }),
    )?;
    Ok(task)
}

/// Remove a dependency edge (`task_id` no longer depends on `depends_on`).
pub fn remove_dependency(store: &Store, task_id: &str, depends_on: &str) -> Result<Task> {
    let task = store.remove_task_dependency(task_id, depends_on)?;
    record_info(
        store,
        None,
        "task.dependency.remove",
        Some(task_id),
        json!({
            "task_id": task_id,
            "depends_on": depends_on,
            "dependencies": &task.dependencies,
        }),
    )?;
    Ok(task)
}

// ----------------------------------------------------------------------
// Sessions
// ----------------------------------------------------------------------

/// Register (or resume) an agent session and audit the registration.
pub fn register_session(store: &Store, input: &NewSession) -> Result<Session> {
    let session = store.register_session(input)?;
    record_info(
        store,
        Some(&session.id),
        "session.register",
        Some(&session.id),
        json!({
            "session_id": &session.id,
            "harness": &session.harness,
            "external_id": &session.external_id,
        }),
    )?;
    Ok(session)
}

/// Refresh a session's heartbeat timestamp.
///
/// Fails with [`KernError::NotFound`] when the session does not exist and
/// [`KernError::Conflict`] when it has ended. Heartbeats are intentionally
/// not audited to keep the audit trail focused on lifecycle transitions.
pub fn heartbeat_session(store: &Store, session_id: &str) -> Result<Session> {
    let session = require_session(store, session_id)?;
    if session.status != SessionStatus::Active {
        return Err(KernError::Conflict(format!(
            "session `{session_id}` is ended"
        )));
    }
    if !store.touch_session(session_id)? {
        return Err(KernError::Conflict(format!(
            "session `{session_id}` is not active"
        )));
    }
    require_session(store, session_id)
}

/// End an active session. Ending an already-ended session is an idempotent
/// no-op that returns the existing record without adding another audit entry.
pub fn end_session(store: &Store, session_id: &str) -> Result<Session> {
    let session = require_session(store, session_id)?;
    if session.status == SessionStatus::Active && store.end_session(session_id)? {
        let ended = require_session(store, session_id)?;
        record_info(
            store,
            Some(session_id),
            "session.end",
            Some(session_id),
            json!({
                "session_id": &ended.id,
                "harness": &ended.harness,
            }),
        )?;
        return Ok(ended);
    }
    require_session(store, session_id)
}

// ----------------------------------------------------------------------
// Cooperative locks
// ----------------------------------------------------------------------

/// Canonical lock resource for a project-relative file path:
/// `file:` followed by the normalized forward-slash path.
pub fn file_lock_resource(path: &str) -> String {
    format!("file:{}", normalize_rel_path(path.trim()))
}

/// Normalize a lock resource. Resources beginning with `file:` have their
/// path portion normalized so `file:.\src\lib.rs`, `file:./src/lib.rs` and
/// `file:src/lib.rs` all refer to the same lock. Other resource namespaces
/// (for example `task:...` or `module:...`) are only trimmed.
pub fn lock_resource(resource: &str) -> String {
    let trimmed = resource.trim();
    match trimmed.strip_prefix("file:") {
        Some(path) => file_lock_resource(path),
        None => trimmed.to_string(),
    }
}

/// Acquire or renew a cooperative lock for an active session.
///
/// The TTL defaults to `config.lock_ttl_seconds` when `ttl_seconds` is `None`.
/// Successful acquisitions are audited as `lock.acquire` (`info`); conflicts
/// are recorded best-effort as `lock.acquire` with outcome `deny` before the
/// original error is returned.
pub fn acquire_lock(
    store: &mut Store,
    config: &CoordinationSection,
    session_id: &str,
    resource: &str,
    mode: LockMode,
    reason: Option<&str>,
    ttl_seconds: Option<u64>,
) -> Result<Lock> {
    require_active_session(store, session_id)?;
    let resource = lock_resource(resource);
    if resource.is_empty() || resource == "file:" {
        return Err(KernError::InvalidInput(
            "lock resource must not be empty".into(),
        ));
    }
    let ttl = ttl_seconds.unwrap_or(config.lock_ttl_seconds);

    match store.acquire_lock(&resource, session_id, mode, reason, ttl) {
        Ok(lock) => {
            record_info(
                store,
                Some(session_id),
                "lock.acquire",
                Some(&lock.resource),
                json!({
                    "resource": &lock.resource,
                    "mode": lock.mode.as_str(),
                    "expires_at": &lock.expires_at,
                    "ttl_seconds": ttl,
                }),
            )?;
            Ok(lock)
        }
        Err(err) => {
            if matches!(err, KernError::Conflict(_)) {
                // Denials are useful history, but the original conflict must
                // still reach the caller even if this best-effort write fails.
                let _ = record_audit(
                    store,
                    Some(session_id),
                    "lock.acquire",
                    Some(&resource),
                    AuditOutcome::Deny,
                    json!({
                        "resource": &resource,
                        "mode": mode.as_str(),
                        "error": err.to_string(),
                    }),
                );
            }
            Err(err)
        }
    }
}

/// Extend an existing, unexpired lock held by `session_id`.
pub fn renew_lock(
    store: &Store,
    config: &CoordinationSection,
    session_id: &str,
    resource: &str,
    ttl_seconds: Option<u64>,
) -> Result<Lock> {
    let resource = lock_resource(resource);
    let ttl = ttl_seconds.unwrap_or(config.lock_ttl_seconds);
    let lock = store.renew_lock(&resource, session_id, ttl)?;
    record_info(
        store,
        Some(session_id),
        "lock.renew",
        Some(&lock.resource),
        json!({
            "resource": &lock.resource,
            "mode": lock.mode.as_str(),
            "expires_at": &lock.expires_at,
            "ttl_seconds": ttl,
        }),
    )?;
    Ok(lock)
}

/// Release a lock held by `session_id`, or force-release every holder of the
/// resource when `force` is `true`.
///
/// Regular releases are audited only when a lock was actually removed. Forced
/// releases are always audited with the acting session so administrative
/// overrides remain visible even when nothing was held.
pub fn release_lock(store: &Store, session_id: &str, resource: &str, force: bool) -> Result<bool> {
    let resource = lock_resource(resource);
    if force {
        let released = store.force_release_lock(&resource)?;
        record_info(
            store,
            Some(session_id),
            "lock.force_release",
            Some(&resource),
            json!({
                "resource": &resource,
                "actor": session_id,
                "released": released,
            }),
        )?;
        return Ok(released > 0);
    }

    let released = store.release_lock(&resource, session_id)?;
    if released {
        record_info(
            store,
            Some(session_id),
            "lock.release",
            Some(&resource),
            json!({
                "resource": &resource,
                "session_id": session_id,
            }),
        )?;
    }
    Ok(released)
}

/// Remove all expired locks. Audited as `lock.expire` only when at least one
/// lock was reaped.
pub fn expire_locks(store: &Store) -> Result<usize> {
    let expired = store.expire_locks()?;
    if expired > 0 {
        record_info(
            store,
            None,
            "lock.expire",
            None,
            json!({ "expired": expired }),
        )?;
    }
    Ok(expired)
}

// ----------------------------------------------------------------------
// Messaging
// ----------------------------------------------------------------------

/// Send a project-scoped message and audit its metadata.
///
/// The message body is deliberately omitted from the audit record to respect
/// privacy; only routing metadata and kind are stored.
pub fn send_message(
    store: &Store,
    from_session: &str,
    to_session: Option<&str>,
    task_id: Option<&str>,
    kind: MessageKind,
    body: &str,
) -> Result<Message> {
    let message = store.send_message(from_session, to_session, task_id, kind, body)?;
    record_info(
        store,
        Some(from_session),
        "message.send",
        Some(&message.id),
        json!({
            "message_id": &message.id,
            "from_session": &message.from_session,
            "to_session": &message.to_session,
            "task_id": &message.task_id,
            "kind": message.kind.as_str(),
        }),
    )?;
    Ok(message)
}

/// Mark a message as read by `reader_session`. Audited only when the message
/// transitioned from unread to read.
pub fn mark_read(store: &Store, message_id: &str, reader_session: &str) -> Result<bool> {
    require_session(store, reader_session)?;
    let marked = store.mark_message_read(message_id, Some(reader_session))?;
    if marked {
        record_info(
            store,
            Some(reader_session),
            "message.read",
            Some(message_id),
            json!({
                "message_id": message_id,
                "reader_session": reader_session,
            }),
        )?;
    }
    Ok(marked)
}

// ----------------------------------------------------------------------
// Failures
// ----------------------------------------------------------------------

/// Record a command failure and detect repeats of the same signature.
///
/// The `failure.detected` audit record carries the signature, total count and
/// `repeated` flag (true when count > 1); the command output itself is never
/// copied into the audit trail.
pub fn report_failure(
    store: &Store,
    command: &str,
    output: &str,
    session_id: Option<&str>,
) -> Result<FailureOutcome> {
    validate_actor(store, session_id)?;
    let record = store.record_failure(command, output, session_id)?;
    let repeated = record.count > 1;
    record_info(
        store,
        session_id,
        "failure.detected",
        Some(&record.signature),
        json!({
            "signature": &record.signature,
            "count": record.count,
            "repeated": repeated,
        }),
    )?;
    Ok(FailureOutcome { record, repeated })
}

// ----------------------------------------------------------------------
// Conflict and health detection
// ----------------------------------------------------------------------

/// Detect pairs of non-terminal tasks that are owned by different actors and
/// declare at least one shared file.
///
/// Ownership `None` differs from `Some(session)`, so an unowned task that
/// overlaps a claimed task is reported; two unowned tasks (or two tasks with
/// the same owner) are not. Results are canonicalized so `task_a <= task_b`
/// and sorted by `(task_a, task_b)` for deterministic output.
pub fn detect_task_conflicts(store: &Store) -> Result<Vec<TaskConflict>> {
    let tasks = store.list_tasks(
        &TaskFilter {
            include_terminal: false,
            ..TaskFilter::default()
        },
        SCAN_LIMIT,
    )?;

    let mut conflicts = Vec::new();
    for i in 0..tasks.len() {
        for j in (i + 1)..tasks.len() {
            let (a, b) = if tasks[i].id <= tasks[j].id {
                (&tasks[i], &tasks[j])
            } else {
                (&tasks[j], &tasks[i])
            };
            if a.owner_session == b.owner_session {
                continue;
            }
            let files_a: HashSet<&str> = a.files.iter().map(String::as_str).collect();
            let files_b: HashSet<&str> = b.files.iter().map(String::as_str).collect();
            let shared: BTreeSet<&str> = files_a.intersection(&files_b).copied().collect();
            if shared.is_empty() {
                continue;
            }
            conflicts.push(TaskConflict {
                task_a: a.id.clone(),
                task_b: b.id.clone(),
                owner_a: a.owner_session.clone(),
                owner_b: b.owner_session.clone(),
                shared_files: shared.into_iter().map(str::to_string).collect(),
            });
        }
    }
    conflicts.sort_by(|x, y| {
        (x.task_a.as_str(), x.task_b.as_str()).cmp(&(y.task_a.as_str(), y.task_b.as_str()))
    });
    Ok(conflicts)
}

/// Build a coordination health snapshot for `kern doctor` and status views.
///
/// * `stale_sessions`: active sessions whose `last_seen_at` is older than
///   `config.session_stale_seconds`.
/// * `expired_locks`: locks listed by the store whose `expires_at` is at or
///   before now. RFC 3339 UTC timestamps are fixed-width and compared
///   lexicographically.
/// * `locks_held_by_inactive_sessions`: unexpired locks whose holder is not an
///   active session (ended or missing).
/// * `task_conflicts`: see [`detect_task_conflicts`].
/// * `unowned_in_progress_tasks`: tasks in `in_progress` with no owner.
///
/// This function is read-only and never writes audit records.
pub fn coordination_health(
    store: &Store,
    config: &CoordinationSection,
) -> Result<CoordinationHealth> {
    let stale_window = config.session_stale_seconds.min(MAX_STALE_WINDOW_SECONDS) as i64;
    let cutoff = timestamp_after_seconds(-stale_window);
    let now = now_rfc3339();

    let active_sessions = store.list_sessions(true, SCAN_LIMIT)?;
    let active_ids: HashSet<&str> = active_sessions.iter().map(|s| s.id.as_str()).collect();
    let active_count = active_sessions.len();
    let stale_sessions = store.stale_sessions(&cutoff)?;

    let mut expired_locks = Vec::new();
    let mut locks_held_by_inactive_sessions = Vec::new();
    for lock in store.list_locks(true)? {
        if lock.expires_at.as_str() <= now.as_str() {
            expired_locks.push(lock);
        } else if !active_ids.contains(lock.session_id.as_str()) {
            locks_held_by_inactive_sessions.push(lock);
        }
    }

    let task_conflicts = detect_task_conflicts(store)?;

    let in_progress = store.list_tasks(
        &TaskFilter {
            status: Some(TaskStatus::InProgress),
            include_terminal: false,
            owner: None,
        },
        SCAN_LIMIT,
    )?;
    let unowned_in_progress_tasks = in_progress
        .into_iter()
        .filter(|task| task.owner_session.is_none())
        .collect();

    Ok(CoordinationHealth {
        active_sessions: active_count,
        stale_sessions,
        expired_locks,
        locks_held_by_inactive_sessions,
        task_conflicts,
        unowned_in_progress_tasks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kern_storage::AuditFilter;

    fn mem() -> Store {
        Store::open_in_memory().expect("open in-memory store")
    }

    fn register(store: &Store, harness: &str) -> Session {
        register_session(store, &NewSession::new(harness)).expect("register session")
    }

    fn task_with_files(title: &str, files: &[&str]) -> NewTask {
        let mut input = NewTask::new(title);
        input.files = files.iter().map(|f| (*f).to_string()).collect();
        input
    }

    fn audits_for(store: &Store, action: &str) -> Vec<kern_core::models::AuditRecord> {
        let filter = AuditFilter {
            action: Some(action.to_string()),
            limit: 500,
            ..AuditFilter::default()
        };
        store.list_audit(&filter).expect("list audit")
    }

    #[test]
    fn create_task_rejects_duplicate_titles_unless_allowed() {
        let mut store = mem();
        let input = task_with_files("Fix login bug", &["src/login.rs"]);
        let first = create_task(&mut store, &input, None, false).unwrap();
        assert_eq!(first.task.title, "Fix login bug");
        assert!(first.overlaps.is_empty());
        assert!(first.task.created_by.is_none());

        let err = create_task(&mut store, &input, None, false).unwrap_err();
        match err {
            KernError::Conflict(message) => {
                assert!(
                    message.contains(&format!(
                        "an active task with the same title already exists: {} (open)",
                        first.task.id
                    )),
                    "unexpected message: {message}"
                );
            }
            other => panic!("expected conflict, got {other:?}"),
        }

        // Normalized titles (case and whitespace) also count as duplicates.
        let err =
            create_task(&mut store, &NewTask::new("  fix   LOGIN bug "), None, false).unwrap_err();
        assert!(matches!(err, KernError::Conflict(_)));

        let allowed = create_task(&mut store, &input, None, true).unwrap();
        assert_ne!(allowed.task.id, first.task.id);
        assert_eq!(allowed.overlaps.len(), 1);
        assert_eq!(allowed.overlaps[0].id, first.task.id);

        let audits = audits_for(&store, "task.create");
        assert_eq!(audits.len(), 2);
        let first_audit = audits
            .iter()
            .find(|a| a.subject.as_deref() == Some(first.task.id.as_str()))
            .expect("audit for first task");
        assert_eq!(first_audit.outcome, AuditOutcome::Info);
        assert_eq!(first_audit.details["overlaps"], 0);
        assert_eq!(first_audit.details["duplicate_allowed"], false);
        assert!(first_audit.details.get("warning").is_none());

        let second_audit = audits
            .iter()
            .find(|a| a.subject.as_deref() == Some(allowed.task.id.as_str()))
            .expect("audit for duplicate task");
        assert_eq!(second_audit.details["overlaps"], 1);
        assert_eq!(second_audit.details["duplicate_allowed"], true);
        assert!(second_audit.details["warning"].as_str().is_some());
        assert_eq!(second_audit.details["overlap_ids"][0], json!(first.task.id));
    }

    #[test]
    fn create_task_records_actor_and_overlap_warning() {
        let mut store = mem();
        let a = register(&store, "claude-code");
        let first = create_task(
            &mut store,
            &task_with_files("Edit parser", &["src/parser.rs"]),
            Some(&a.id),
            false,
        )
        .unwrap();
        assert_eq!(first.task.created_by.as_deref(), Some(a.id.as_str()));
        assert_eq!(first.task.files, vec!["src/parser.rs".to_string()]);

        // Explicit creator is preserved even when an actor is supplied.
        let mut explicit = task_with_files("Edit lexer", &["src/parser.rs"]);
        explicit.created_by = Some("human".into());
        let second = create_task(&mut store, &explicit, Some(&a.id), false).unwrap();
        assert_eq!(second.task.created_by.as_deref(), Some("human"));
        assert_eq!(second.overlaps.len(), 1);
        assert_eq!(second.overlaps[0].id, first.task.id);

        let audits = audits_for(&store, "task.create");
        let second_audit = audits
            .iter()
            .find(|a| a.subject.as_deref() == Some(second.task.id.as_str()))
            .unwrap();
        assert_eq!(second_audit.actor.as_deref(), Some(a.id.as_str()));
        assert_eq!(second_audit.details["overlaps"], 1);
        assert!(second_audit.details["warning"].is_string());

        // Missing actor is rejected before anything is created.
        let missing = create_task(
            &mut store,
            &NewTask::new("Ghost task"),
            Some("ses_missing"),
            false,
        );
        assert!(matches!(missing, Err(KernError::NotFound(_))));
        assert!(store.get_task("ses_missing").unwrap().is_none());
        assert_eq!(audits_for(&store, "task.create").len(), 2);
    }

    #[test]
    fn create_task_overlap_ignores_terminal_and_normalizes_paths() {
        let mut store = mem();
        let done = create_task(
            &mut store,
            &task_with_files("Finished work", &["src/a.rs"]),
            None,
            false,
        )
        .unwrap();
        complete_task(&store, &done.task.id, None, "done").unwrap();

        let current = create_task(
            &mut store,
            &task_with_files("Current work", &[".\\src\\b.rs"]),
            None,
            false,
        )
        .unwrap();
        let overlapping = create_task(
            &mut store,
            &task_with_files("Overlapping work", &["/src/b.rs", "src/a.rs"]),
            None,
            false,
        )
        .unwrap();
        assert_eq!(overlapping.overlaps.len(), 1);
        assert_eq!(overlapping.overlaps[0].id, current.task.id);
    }

    #[test]
    fn handoff_transfers_ownership_and_delivers_message() {
        let mut store = mem();
        let a = register(&store, "claude-code");
        let b = register(&store, "codex");

        let created = create_task(
            &mut store,
            &NewTask::new("Investigate flaky test"),
            None,
            false,
        )
        .unwrap();
        claim_task(&store, &created.task.id, &a.id).unwrap();

        // Empty note falls back to a deterministic default body.
        let handed = handoff_task(&mut store, &created.task.id, &a.id, &b.id, "   ").unwrap();
        assert_eq!(handed.task.id, created.task.id);
        assert_eq!(handed.task.owner_session.as_deref(), Some(b.id.as_str()));
        assert_eq!(handed.task.status, TaskStatus::InProgress);
        assert_eq!(handed.message.kind, MessageKind::Handoff);
        assert_eq!(handed.message.from_session, a.id);
        assert_eq!(handed.message.to_session.as_deref(), Some(b.id.as_str()));
        assert_eq!(
            handed.message.task_id.as_deref(),
            Some(created.task.id.as_str())
        );
        assert_eq!(
            handed.message.body,
            format!("Handoff of task {}", created.task.id)
        );

        let inbox = store.list_messages(Some(&b.id), true, 20).unwrap();
        assert_eq!(inbox.len(), 1);
        assert_eq!(inbox[0].kind, MessageKind::Handoff);
        assert_eq!(inbox[0].id, handed.message.id);
        assert!(store
            .list_messages(Some(&a.id), true, 20)
            .unwrap()
            .is_empty());

        // Non-empty note is preserved and a second handoff sends it back.
        let back =
            handoff_task(&mut store, &created.task.id, &b.id, &a.id, "found the race").unwrap();
        assert_eq!(back.task.owner_session.as_deref(), Some(a.id.as_str()));
        assert_eq!(back.message.body, "found the race");

        let handoff_audits = audits_for(&store, "task.handoff");
        assert_eq!(handoff_audits.len(), 2);
        let first = handoff_audits
            .iter()
            .find(|audit| audit.details["from_session"] == json!(a.id))
            .unwrap();
        assert_eq!(first.actor.as_deref(), Some(a.id.as_str()));
        assert_eq!(first.subject.as_deref(), Some(created.task.id.as_str()));
        assert_eq!(first.details["to_session"], json!(b.id));
        assert_eq!(first.details["task_id"], json!(created.task.id));
    }

    #[test]
    fn handoff_validates_sessions_ownership_and_terminal_state() {
        let mut store = mem();
        let a = register(&store, "claude-code");
        let b = register(&store, "codex");
        let ended = register(&store, "opencode");
        let task = create_task(&mut store, &NewTask::new("Handoff target"), None, false)
            .unwrap()
            .task;

        // Unknown sessions and self-handoff are rejected.
        assert!(matches!(
            handoff_task(&mut store, &task.id, &a.id, "ses_missing", "note"),
            Err(KernError::NotFound(_))
        ));
        assert!(matches!(
            handoff_task(&mut store, &task.id, "ses_missing", &b.id, "note"),
            Err(KernError::NotFound(_))
        ));
        assert!(matches!(
            handoff_task(&mut store, &task.id, &a.id, &a.id, "note"),
            Err(KernError::InvalidInput(_))
        ));

        // Unowned tasks cannot be handed off.
        assert!(matches!(
            handoff_task(&mut store, &task.id, &a.id, &b.id, "note"),
            Err(KernError::Conflict(_))
        ));

        claim_task(&store, &task.id, &a.id).unwrap();

        // Non-owner cannot hand off.
        assert!(matches!(
            handoff_task(&mut store, &task.id, &b.id, &a.id, "note"),
            Err(KernError::Conflict(_))
        ));

        // Ended target session is rejected without releasing ownership.
        end_session(&store, &ended.id).unwrap();
        let err = handoff_task(&mut store, &task.id, &a.id, &ended.id, "note").unwrap_err();
        assert!(matches!(err, KernError::Conflict(_)));
        assert!(err.to_string().contains("target session is ended"));
        let still = store.get_task(&task.id).unwrap().unwrap();
        assert_eq!(still.owner_session.as_deref(), Some(a.id.as_str()));

        // Terminal tasks cannot be handed off.
        complete_task(&store, &task.id, Some(&a.id), "verified").unwrap();
        assert!(matches!(
            handoff_task(&mut store, &task.id, &a.id, &b.id, "note"),
            Err(KernError::Conflict(_))
        ));

        // No handoff succeeded, so no handoff audit records exist.
        assert!(audits_for(&store, "task.handoff").is_empty());
    }

    #[test]
    fn task_lifecycle_operations_validate_actors_and_audit() {
        let mut store = mem();
        let a = register(&store, "claude-code");
        let b = register(&store, "codex");

        let created = create_task(&mut store, &NewTask::new("Lifecycle"), None, false)
            .unwrap()
            .task;
        let task_id = created.id.clone();

        assert!(matches!(
            claim_task(&store, &task_id, "ses_missing"),
            Err(KernError::NotFound(_))
        ));
        let claimed = claim_task(&store, &task_id, &a.id).unwrap();
        assert_eq!(claimed.status, TaskStatus::InProgress);
        assert_eq!(claimed.owner_session.as_deref(), Some(a.id.as_str()));
        assert!(matches!(
            claim_task(&store, &task_id, &b.id),
            Err(KernError::Conflict(_))
        ));

        assert!(matches!(
            release_task(&store, &task_id, "ses_missing"),
            Err(KernError::NotFound(_))
        ));
        assert!(matches!(
            release_task(&store, &task_id, &b.id),
            Err(KernError::Conflict(_))
        ));
        let released = release_task(&store, &task_id, &a.id).unwrap();
        assert_eq!(released.status, TaskStatus::Open);
        assert!(released.owner_session.is_none());

        // Update fields with actor validation.
        let files = vec!["src/lib.rs".to_string()];
        assert!(matches!(
            update_task(
                &store,
                &task_id,
                Some("desc"),
                None,
                None,
                Some("ses_missing")
            ),
            Err(KernError::NotFound(_))
        ));
        let updated = update_task(
            &store,
            &task_id,
            Some("new description"),
            Some(TaskPriority::High),
            Some(&files),
            Some(&a.id),
        )
        .unwrap();
        assert_eq!(updated.description, "new description");
        assert_eq!(updated.priority, TaskPriority::High);
        assert_eq!(updated.files, files);
        let update_audit = &audits_for(&store, "task.update")[0];
        assert_eq!(update_audit.actor.as_deref(), Some(a.id.as_str()));
        assert_eq!(
            update_audit.details["updated_fields"],
            json!(["description", "priority", "files"])
        );

        // Status transitions record from/to.
        assert!(matches!(
            set_task_status(
                &store,
                &task_id,
                TaskStatus::Blocked,
                Some("ses_missing"),
                None
            ),
            Err(KernError::NotFound(_))
        ));
        let blocked = set_task_status(
            &store,
            &task_id,
            TaskStatus::Blocked,
            Some(&a.id),
            Some("waiting on API"),
        )
        .unwrap();
        assert_eq!(blocked.status, TaskStatus::Blocked);
        let status_audit = &audits_for(&store, "task.status")[0];
        assert_eq!(status_audit.details["from"], "open");
        assert_eq!(status_audit.details["to"], "blocked");

        // Completion checks actor existence and never puts evidence in audit.
        let secret_evidence = "cargo test passed token=super-secret-value";
        assert!(matches!(
            complete_task(&store, &task_id, Some("ses_missing"), secret_evidence),
            Err(KernError::NotFound(_))
        ));
        let done = complete_task(&store, &task_id, Some(&a.id), secret_evidence).unwrap();
        assert_eq!(done.status, TaskStatus::Done);
        let complete_audit = &audits_for(&store, "task.complete")[0];
        assert_eq!(complete_audit.details["task_id"], json!(task_id));
        assert_eq!(
            complete_audit.details["evidence_bytes"],
            json!(secret_evidence.len())
        );
        assert!(!complete_audit.details.to_string().contains("super-secret"));

        // Successful audits exist for each mutation; failed calls added none.
        assert_eq!(audits_for(&store, "task.claim").len(), 1);
        assert_eq!(audits_for(&store, "task.release").len(), 1);
        assert_eq!(audits_for(&store, "task.update").len(), 1);
        assert_eq!(audits_for(&store, "task.status").len(), 1);
        assert_eq!(audits_for(&store, "task.complete").len(), 1);
    }

    #[test]
    fn dependencies_are_added_removed_and_audited() {
        let mut store = mem();
        let first = create_task(&mut store, &NewTask::new("A"), None, false)
            .unwrap()
            .task;
        let second = create_task(&mut store, &NewTask::new("B"), None, false)
            .unwrap()
            .task;

        let updated = add_dependency(&store, &second.id, &first.id).unwrap();
        assert_eq!(updated.dependencies, vec![first.id.clone()]);
        let audits = audits_for(&store, "task.dependency.add");
        assert_eq!(audits.len(), 1);
        assert_eq!(audits[0].subject.as_deref(), Some(second.id.as_str()));
        assert_eq!(audits[0].details["depends_on"], json!(first.id));

        // Cycles fail and are not audited.
        assert!(add_dependency(&store, &first.id, &second.id).is_err());
        assert_eq!(audits_for(&store, "task.dependency.add").len(), 1);

        let removed = remove_dependency(&store, &second.id, &first.id).unwrap();
        assert!(removed.dependencies.is_empty());
        let remove_audits = audits_for(&store, "task.dependency.remove");
        assert_eq!(remove_audits.len(), 1);
        assert_eq!(remove_audits[0].details["depends_on"], json!(first.id));

        assert!(remove_dependency(&store, &second.id, &first.id).is_err());
        assert_eq!(audits_for(&store, "task.dependency.remove").len(), 1);
    }

    #[test]
    fn session_lifecycle_registers_heartbeats_and_ends() {
        let store = mem();
        let mut input = NewSession::new("claude-code");
        input.external_id = Some("ext-1".into());
        let session = register_session(&store, &input).unwrap();
        assert_eq!(session.status, SessionStatus::Active);

        let audits = audits_for(&store, "session.register");
        assert_eq!(audits.len(), 1);
        assert_eq!(audits[0].actor.as_deref(), Some(session.id.as_str()));
        assert_eq!(audits[0].details["session_id"], json!(session.id));
        assert_eq!(audits[0].details["harness"], json!("claude-code"));
        assert_eq!(audits[0].details["external_id"], json!("ext-1"));

        assert!(matches!(
            heartbeat_session(&store, "ses_missing"),
            Err(KernError::NotFound(_))
        ));
        let beat = heartbeat_session(&store, &session.id).unwrap();
        assert_eq!(beat.id, session.id);
        // Heartbeats are not audited.
        assert_eq!(audits_for(&store, "session.register").len(), 1);

        let ended = end_session(&store, &session.id).unwrap();
        assert_eq!(ended.status, SessionStatus::Ended);
        assert!(ended.ended_at.is_some());
        let end_audits = audits_for(&store, "session.end");
        assert_eq!(end_audits.len(), 1);
        assert_eq!(end_audits[0].details["session_id"], json!(session.id));

        // Ending again is idempotent and does not duplicate the audit record.
        let again = end_session(&store, &session.id).unwrap();
        assert_eq!(again.status, SessionStatus::Ended);
        assert_eq!(audits_for(&store, "session.end").len(), 1);

        assert!(matches!(
            heartbeat_session(&store, &session.id),
            Err(KernError::Conflict(_))
        ));
        assert!(matches!(
            end_session(&store, "ses_missing"),
            Err(KernError::NotFound(_))
        ));
    }

    #[test]
    fn lock_resource_normalization() {
        assert_eq!(file_lock_resource("src/lib.rs"), "file:src/lib.rs");
        assert_eq!(file_lock_resource(".\\src\\lib.rs"), "file:src/lib.rs");
        assert_eq!(file_lock_resource("./src/lib.rs"), "file:src/lib.rs");
        assert_eq!(file_lock_resource("/src/lib.rs"), "file:src/lib.rs");
        assert_eq!(lock_resource("file:.\\src\\main.rs"), "file:src/main.rs");
        assert_eq!(lock_resource("  file:./a/b.rs  "), "file:a/b.rs");
        assert_eq!(lock_resource("task:task_123"), "task:task_123");
        assert_eq!(lock_resource("  repo:root  "), "repo:root");
    }

    #[test]
    fn lock_lifecycle_audits_success_and_conflict() {
        let mut store = mem();
        let a = register(&store, "claude-code");
        let b = register(&store, "codex");
        let config = CoordinationSection {
            lock_ttl_seconds: 120,
            session_stale_seconds: 300,
        };

        assert!(matches!(
            acquire_lock(
                &mut store,
                &config,
                "ses_missing",
                "file:src/lib.rs",
                LockMode::Exclusive,
                None,
                None,
            ),
            Err(KernError::NotFound(_))
        ));

        // File paths normalize to the same resource regardless of separators.
        let lock = acquire_lock(
            &mut store,
            &config,
            &a.id,
            "file:.\\src\\lib.rs",
            LockMode::Exclusive,
            Some("editing"),
            None,
        )
        .unwrap();
        assert_eq!(lock.resource, "file:src/lib.rs");
        assert_eq!(lock.mode, LockMode::Exclusive);

        let acquire_audits = audits_for(&store, "lock.acquire");
        assert_eq!(acquire_audits.len(), 1);
        assert_eq!(acquire_audits[0].outcome, AuditOutcome::Info);
        assert_eq!(acquire_audits[0].actor.as_deref(), Some(a.id.as_str()));
        assert_eq!(acquire_audits[0].details["resource"], "file:src/lib.rs");
        assert_eq!(acquire_audits[0].details["mode"], "exclusive");
        assert_eq!(acquire_audits[0].details["ttl_seconds"], 120);
        assert_eq!(
            acquire_audits[0].details["expires_at"],
            json!(lock.expires_at)
        );

        // A conflicting acquisition fails and is recorded as a denial.
        let conflict = acquire_lock(
            &mut store,
            &config,
            &b.id,
            "file:src/lib.rs",
            LockMode::Shared,
            None,
            Some(60),
        )
        .unwrap_err();
        assert!(matches!(conflict, KernError::Conflict(_)));
        let acquire_audits = audits_for(&store, "lock.acquire");
        assert_eq!(acquire_audits.len(), 2);
        let denial = acquire_audits
            .iter()
            .find(|audit| audit.outcome == AuditOutcome::Deny)
            .expect("denied acquire audit");
        assert_eq!(denial.actor.as_deref(), Some(b.id.as_str()));
        assert_eq!(denial.details["resource"], "file:src/lib.rs");
        assert_eq!(denial.details["mode"], "shared");
        assert!(denial.details["error"].as_str().is_some());

        // Renewal normalizes the resource and audits.
        let renewed = renew_lock(&store, &config, &a.id, "file:src/lib.rs", Some(300)).unwrap();
        assert!(renewed.expires_at >= lock.expires_at);
        let renew_audits = audits_for(&store, "lock.renew");
        assert_eq!(renew_audits.len(), 1);
        assert_eq!(renew_audits[0].details["ttl_seconds"], 300);
        assert!(renew_lock(&store, &config, &b.id, "file:src/lib.rs", None).is_err());

        // Non-holder release does nothing and is not audited.
        assert!(!release_lock(&store, &b.id, "file:./src/lib.rs", false).unwrap());
        assert!(audits_for(&store, "lock.release").is_empty());

        // Holder release succeeds and is audited.
        assert!(release_lock(&store, &a.id, "file:src\\lib.rs", false).unwrap());
        let release_audits = audits_for(&store, "lock.release");
        assert_eq!(release_audits.len(), 1);
        assert_eq!(release_audits[0].actor.as_deref(), Some(a.id.as_str()));
        assert_eq!(release_audits[0].details["session_id"], json!(a.id));
        assert!(!release_lock(&store, &a.id, "file:src/lib.rs", false).unwrap());
        assert_eq!(audits_for(&store, "lock.release").len(), 1);

        // Forced release removes every holder and is always audited.
        acquire_lock(
            &mut store,
            &config,
            &a.id,
            "file:shared.rs",
            LockMode::Shared,
            None,
            None,
        )
        .unwrap();
        acquire_lock(
            &mut store,
            &config,
            &b.id,
            "file:shared.rs",
            LockMode::Shared,
            None,
            None,
        )
        .unwrap();
        assert!(release_lock(&store, &b.id, "file:shared.rs", true).unwrap());
        assert!(store.lock_holders("file:shared.rs").unwrap().is_empty());
        let force_audits = audits_for(&store, "lock.force_release");
        assert_eq!(force_audits.len(), 1);
        assert_eq!(force_audits[0].actor.as_deref(), Some(b.id.as_str()));
        assert_eq!(force_audits[0].details["actor"], json!(b.id));
        assert_eq!(force_audits[0].details["released"], 2);
        // Forced release of nothing still returns false and records the attempt.
        assert!(!release_lock(&store, &b.id, "file:shared.rs", true).unwrap());
        assert_eq!(audits_for(&store, "lock.force_release").len(), 2);

        // Ended sessions may not acquire locks.
        end_session(&store, &b.id).unwrap();
        assert!(matches!(
            acquire_lock(
                &mut store,
                &config,
                &b.id,
                "task:task_1",
                LockMode::Exclusive,
                None,
                None,
            ),
            Err(KernError::Conflict(_))
        ));

        // Empty resource is rejected before touching storage.
        assert!(matches!(
            acquire_lock(
                &mut store,
                &config,
                &a.id,
                "   ",
                LockMode::Exclusive,
                None,
                None,
            ),
            Err(KernError::InvalidInput(_))
        ));
    }

    #[test]
    fn expired_locks_are_reaped_and_audited() {
        let mut store = mem();
        let a = register(&store, "claude-code");
        let config = CoordinationSection::default();
        acquire_lock(
            &mut store,
            &config,
            &a.id,
            "file:src/lib.rs",
            LockMode::Exclusive,
            None,
            Some(1),
        )
        .unwrap();
        // Wait for the one-second TTL to elapse (timestamps have second precision).
        std::thread::sleep(std::time::Duration::from_millis(1200));

        assert_eq!(expire_locks(&store).unwrap(), 1);
        let audits = audits_for(&store, "lock.expire");
        assert_eq!(audits.len(), 1);
        assert_eq!(audits[0].details["expired"], 1);
        assert!(audits[0].actor.is_none());
        assert_eq!(expire_locks(&store).unwrap(), 0);
        assert_eq!(audits_for(&store, "lock.expire").len(), 1);
    }

    #[test]
    fn messages_are_audited_without_body_and_marked_read() {
        let mut store = mem();
        let a = register(&store, "claude-code");
        let b = register(&store, "codex");
        let task = create_task(&mut store, &NewTask::new("Message task"), None, false)
            .unwrap()
            .task;

        let body = "Found a secret=abc123 in the parser";
        let dm = send_message(
            &store,
            &a.id,
            Some(&b.id),
            Some(&task.id),
            MessageKind::Finding,
            body,
        )
        .unwrap();
        assert_eq!(dm.body, body);

        let audits = audits_for(&store, "message.send");
        assert_eq!(audits.len(), 1);
        assert_eq!(audits[0].actor.as_deref(), Some(a.id.as_str()));
        assert_eq!(audits[0].subject.as_deref(), Some(dm.id.as_str()));
        assert_eq!(audits[0].details["from_session"], json!(a.id));
        assert_eq!(audits[0].details["to_session"], json!(b.id));
        assert_eq!(audits[0].details["task_id"], json!(task.id));
        assert_eq!(audits[0].details["kind"], "finding");
        // The body (and any secrets inside it) must never reach the audit log.
        assert!(!audits[0].details.to_string().contains("abc123"));
        assert!(audits[0].details.get("body").is_none());

        assert!(matches!(
            mark_read(&store, &dm.id, "ses_missing"),
            Err(KernError::NotFound(_))
        ));
        assert!(matches!(
            mark_read(&store, &dm.id, &a.id),
            Err(KernError::Conflict(_))
        ));
        assert!(mark_read(&store, &dm.id, &b.id).unwrap());
        assert!(!mark_read(&store, &dm.id, &b.id).unwrap());
        let read_audits = audits_for(&store, "message.read");
        assert_eq!(read_audits.len(), 1);
        assert_eq!(read_audits[0].actor.as_deref(), Some(b.id.as_str()));
        assert_eq!(read_audits[0].details["message_id"], json!(dm.id));
    }

    #[test]
    fn repeated_failures_are_flagged_and_audited() {
        let store = mem();
        let a = register(&store, "claude-code");
        let b = register(&store, "codex");

        assert!(matches!(
            report_failure(&store, "cargo test", "boom", Some("ses_missing")),
            Err(KernError::NotFound(_))
        ));

        let first = report_failure(
            &store,
            "cargo test -p kern-core",
            "error at line 10\nassertion failed at line 10",
            Some(&a.id),
        )
        .unwrap();
        assert_eq!(first.record.count, 1);
        assert!(!first.repeated);

        let second = report_failure(
            &store,
            "cargo   test -p kern-core",
            "error at line 22\nassertion failed at line 47",
            Some(&b.id),
        )
        .unwrap();
        assert_eq!(second.record.signature, first.record.signature);
        assert_eq!(second.record.count, 2);
        assert!(second.repeated);

        let audits = audits_for(&store, "failure.detected");
        assert_eq!(audits.len(), 2);
        assert!(audits
            .iter()
            .all(|audit| audit.outcome == AuditOutcome::Info));
        let latest = &audits[0];
        assert_eq!(latest.actor.as_deref(), Some(b.id.as_str()));
        assert_eq!(
            latest.subject.as_deref(),
            Some(second.record.signature.as_str())
        );
        assert_eq!(latest.details["signature"], json!(second.record.signature));
        assert_eq!(latest.details["count"], 2);
        assert_eq!(latest.details["repeated"], true);

        let earliest = &audits[1];
        assert_eq!(earliest.details["count"], 1);
        assert_eq!(earliest.details["repeated"], false);
    }

    #[test]
    fn task_conflict_detection_is_deterministic_and_owner_aware() {
        let mut store = mem();
        let a = register(&store, "claude-code");
        let b = register(&store, "codex");

        let t1 = create_task(
            &mut store,
            &task_with_files("T1", &["src/x.rs", "src/y.rs"]),
            None,
            false,
        )
        .unwrap()
        .task;
        let t2 = create_task(
            &mut store,
            &task_with_files("T2", &["src/y.rs"]),
            None,
            false,
        )
        .unwrap()
        .task;
        let t3 = create_task(
            &mut store,
            &task_with_files("T3", &["src/x.rs", "src/shared.rs"]),
            None,
            false,
        )
        .unwrap()
        .task;
        let t4 = create_task(
            &mut store,
            &task_with_files("T4", &["src/x.rs", "src/shared.rs"]),
            None,
            false,
        )
        .unwrap()
        .task;
        let t_same_owner = create_task(
            &mut store,
            &task_with_files("T5", &["src/x.rs"]),
            None,
            false,
        )
        .unwrap()
        .task;
        let t_unowned_a = create_task(
            &mut store,
            &task_with_files("T6", &["src/u.rs"]),
            None,
            false,
        )
        .unwrap()
        .task;
        let t_unowned_b = create_task(
            &mut store,
            &task_with_files("T7", &["src/u.rs"]),
            None,
            false,
        )
        .unwrap()
        .task;
        let t_terminal = create_task(
            &mut store,
            &task_with_files("T8", &["src/x.rs"]),
            None,
            false,
        )
        .unwrap()
        .task;

        claim_task(&store, &t1.id, &a.id).unwrap(); // owner a
        claim_task(&store, &t2.id, &b.id).unwrap(); // owner b
        claim_task(&store, &t3.id, &b.id).unwrap(); // owner b
        claim_task(&store, &t_same_owner.id, &a.id).unwrap(); // owner a
        complete_task(&store, &t_terminal.id, None, "done").unwrap();
        // t4, t_unowned_a, t_unowned_b stay unowned (open, non-terminal).
        // Give the two unowned tasks distinct shared files so they never
        // conflict with each other, only with owned tasks.
        assert!(t_unowned_a.owner_session.is_none());
        assert!(t_unowned_b.owner_session.is_none());

        let conflicts = detect_task_conflicts(&store).unwrap();
        // Sorted canonical pairs.
        let pairs: Vec<(String, String)> = conflicts
            .iter()
            .map(|c| (c.task_a.clone(), c.task_b.clone()))
            .collect();
        let mut sorted = pairs.clone();
        sorted.sort();
        assert_eq!(pairs, sorted);
        for c in &conflicts {
            assert!(c.task_a < c.task_b);
            assert_ne!(c.owner_a, c.owner_b);
            assert!(!c.shared_files.is_empty());
            let mut files = c.shared_files.clone();
            files.sort();
            assert_eq!(files, c.shared_files);
        }

        let pair_set: BTreeSet<(String, String)> = pairs.into_iter().collect();
        let expected = |x: &Task, y: &Task| {
            if x.id <= y.id {
                (x.id.clone(), y.id.clone())
            } else {
                (y.id.clone(), x.id.clone())
            }
        };
        let mut expected_pairs = BTreeSet::new();
        // t1(a) with t2(b): y; t1(a) with t3(b): x; t1(a) with t4(None): x;
        // t1(a) with t_unowned? none (no shared file); t3(b) with t4(None): x+shared.
        expected_pairs.insert(expected(&t1, &t2));
        expected_pairs.insert(expected(&t1, &t3));
        expected_pairs.insert(expected(&t1, &t4));
        expected_pairs.insert(expected(&t3, &t4));
        // t3 is owner b, t2 owner b: same owner -> no conflict even sharing?
        // t2 declares only y while t3 declares x+shared, so they share nothing.
        // t_same_owner(a) vs t1(a) same owner; vs t4(None) shares x -> conflict!
        expected_pairs.insert(expected(&t_same_owner, &t4));
        // t_same_owner(a) vs t2(b): no shared file; vs t3(b): x -> conflict.
        expected_pairs.insert(expected(&t_same_owner, &t3));
        // t_same_owner(a) with t1(a): same owner, skipped.
        // Unowned tasks share u.rs only with each other -> both None, skipped.
        // Terminal t_terminal is excluded entirely.
        assert_eq!(pair_set, expected_pairs);

        let t1_t2 = conflicts
            .iter()
            .find(|c| expected(&t1, &t2) == (c.task_a.clone(), c.task_b.clone()))
            .unwrap();
        assert_eq!(t1_t2.shared_files, vec!["src/y.rs".to_string()]);
        let t1_t4 = conflicts
            .iter()
            .find(|c| expected(&t1, &t4) == (c.task_a.clone(), c.task_b.clone()))
            .unwrap();
        assert_eq!(t1_t4.shared_files, vec!["src/x.rs".to_string()]);
        let t_same_owner_t4 = conflicts
            .iter()
            .find(|c| expected(&t_same_owner, &t4) == (c.task_a.clone(), c.task_b.clone()))
            .unwrap();
        assert_eq!(t_same_owner_t4.shared_files, vec!["src/x.rs".to_string()]);
        // Unowned tasks never conflict with each other.
        let unowned_pair = expected(&t_unowned_a, &t_unowned_b);
        assert!(!pair_set.contains(&unowned_pair));
        // Terminal task never appears.
        assert!(conflicts
            .iter()
            .all(|c| c.task_a != t_terminal.id && c.task_b != t_terminal.id));
        // Owner None pair is reported with None on the correct side.
        let t3_t4 = conflicts
            .iter()
            .find(|c| expected(&t3, &t4) == (c.task_a.clone(), c.task_b.clone()))
            .unwrap();
        if t3_t4.task_a == t4.id {
            assert!(t3_t4.owner_a.is_none());
            assert_eq!(t3_t4.owner_b.as_deref(), Some(b.id.as_str()));
            assert_eq!(
                t3_t4.shared_files,
                vec!["src/shared.rs".to_string(), "src/x.rs".to_string()]
            );
        } else {
            assert_eq!(t3_t4.owner_a.as_deref(), Some(b.id.as_str()));
            assert!(t3_t4.owner_b.is_none());
        }
    }

    #[test]
    fn health_reports_stale_sessions_expired_locks_inactive_holders_and_conflicts() {
        let mut store = mem();
        let health = coordination_health(&store, &CoordinationSection::default()).unwrap();
        assert_eq!(health.active_sessions, 0);
        assert!(health.stale_sessions.is_empty());
        assert!(health.expired_locks.is_empty());
        assert!(health.locks_held_by_inactive_sessions.is_empty());
        assert!(health.task_conflicts.is_empty());
        assert!(health.unowned_in_progress_tasks.is_empty());

        let a = register(&store, "claude-code");
        let b = register(&store, "codex");
        let stale = register(&store, "opencode");
        let ended = register(&store, "cursor");
        store
            .set_session_last_seen(&stale.id, "2020-01-01T00:00:00Z")
            .unwrap();

        let config = CoordinationSection {
            lock_ttl_seconds: 1800,
            session_stale_seconds: 300,
        };

        // Lock held by a session that will end.
        acquire_lock(
            &mut store,
            &config,
            &ended.id,
            "file:ended.rs",
            LockMode::Exclusive,
            None,
            None,
        )
        .unwrap();
        end_session(&store, &ended.id).unwrap();
        // Expired lock (1 second TTL).
        acquire_lock(
            &mut store,
            &config,
            &a.id,
            "file:expired.rs",
            LockMode::Exclusive,
            None,
            Some(1),
        )
        .unwrap();
        // Healthy active lock.
        acquire_lock(
            &mut store,
            &config,
            &b.id,
            "file:active.rs",
            LockMode::Exclusive,
            None,
            None,
        )
        .unwrap();

        // Owned tasks with overlapping files.
        let t1 = create_task(
            &mut store,
            &task_with_files("Owned by a", &["src/x.rs", "src/y.rs"]),
            None,
            false,
        )
        .unwrap()
        .task;
        claim_task(&store, &t1.id, &a.id).unwrap();
        let t2 = create_task(
            &mut store,
            &task_with_files("Owned by b", &["src/y.rs"]),
            None,
            false,
        )
        .unwrap()
        .task;
        claim_task(&store, &t2.id, &b.id).unwrap();

        // In-progress task without an owner.
        let unowned = create_task(&mut store, &NewTask::new("Unowned work"), None, false)
            .unwrap()
            .task;
        set_task_status(&store, &unowned.id, TaskStatus::InProgress, None, None).unwrap();

        // Other unowned in-progress task with files is still unowned.
        let unowned_overlap = create_task(
            &mut store,
            &task_with_files("Unowned overlapping", &["src/x.rs"]),
            None,
            false,
        )
        .unwrap()
        .task;
        set_task_status(
            &store,
            &unowned_overlap.id,
            TaskStatus::InProgress,
            None,
            None,
        )
        .unwrap();

        // Wait for the 1-second lock to expire.
        std::thread::sleep(std::time::Duration::from_millis(1200));

        let health = coordination_health(&store, &config).unwrap();
        // a, b and stale are active; ended is not.
        assert_eq!(health.active_sessions, 3);
        let stale_ids: Vec<&str> = health
            .stale_sessions
            .iter()
            .map(|s| s.id.as_str())
            .collect();
        assert_eq!(stale_ids, vec![stale.id.as_str()]);

        let expired: Vec<&str> = health
            .expired_locks
            .iter()
            .map(|l| l.resource.as_str())
            .collect();
        assert_eq!(expired, vec!["file:expired.rs"]);

        let inactive: Vec<(&str, &str)> = health
            .locks_held_by_inactive_sessions
            .iter()
            .map(|l| (l.resource.as_str(), l.session_id.as_str()))
            .collect();
        assert_eq!(inactive, vec![("file:ended.rs", ended.id.as_str())]);

        // t1(a) conflicts with t2(b) on y and with unowned_overlap(None) on x.
        // unowned has no declared files, so it conflicts with nothing.
        assert_eq!(health.task_conflicts.len(), 2);
        assert!(health
            .task_conflicts
            .iter()
            .any(
                |c| (c.task_a.as_str(), c.task_b.as_str()) == expected_pair(&t1.id, &t2.id)
                    && c.shared_files == vec!["src/y.rs".to_string()]
            ));
        assert!(health
            .task_conflicts
            .iter()
            .any(|c| (c.task_a.as_str(), c.task_b.as_str())
                == expected_pair(&t1.id, &unowned_overlap.id)
                && c.shared_files == vec!["src/x.rs".to_string()]));

        let unowned_ids: BTreeSet<&str> = health
            .unowned_in_progress_tasks
            .iter()
            .map(|t| t.id.as_str())
            .collect();
        let mut expected_unowned = BTreeSet::new();
        expected_unowned.insert(unowned.id.as_str());
        expected_unowned.insert(unowned_overlap.id.as_str());
        assert_eq!(unowned_ids, expected_unowned);
    }

    fn expected_pair<'a>(x: &'a str, y: &'a str) -> (&'a str, &'a str) {
        if x <= y {
            (x, y)
        } else {
            (y, x)
        }
    }
}
