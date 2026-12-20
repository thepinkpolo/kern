//! Domain models persisted by `kern-storage`.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

use crate::error::{KernError, Result};
use crate::provenance::{KnowledgeKind, Provenance};

/// A single piece of persistent project knowledge.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct KnowledgeEntry {
    pub id: String,
    pub kind: KnowledgeKind,
    pub title: String,
    pub content: String,
    pub provenance: Provenance,
    /// Human-readable origin, e.g. `Cargo.toml`, `git:HEAD`, `user`, `session:...`.
    pub source: Option<String>,
    /// Project-relative path this entry was derived from, used for staleness.
    pub source_path: Option<String>,
    pub confidence: f64,
    /// Critical entries are always included in context packs and never dropped
    /// by budget optimization.
    pub critical: bool,
    pub tags: Vec<String>,
    pub observed_at: String,
    pub valid_until: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub content_hash: String,
    pub stale: bool,
    pub owner: Option<String>,
}

/// Input for creating a knowledge entry. The store fills id, timestamps and hash.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NewKnowledge {
    pub kind: KnowledgeKind,
    pub title: String,
    pub content: String,
    pub provenance: Provenance,
    pub source: Option<String>,
    pub source_path: Option<String>,
    pub confidence: Option<f64>,
    pub critical: bool,
    pub tags: Vec<String>,
    pub observed_at: Option<String>,
    pub valid_until: Option<String>,
    pub owner: Option<String>,
}

impl NewKnowledge {
    /// A verified fact directly observed in a project file.
    pub fn verified(
        kind: KnowledgeKind,
        title: impl Into<String>,
        content: impl Into<String>,
        source: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            title: title.into(),
            content: content.into(),
            provenance: Provenance::VerifiedFact,
            source: Some(source.into()),
            source_path: None,
            confidence: None,
            critical: false,
            tags: Vec::new(),
            observed_at: None,
            valid_until: None,
            owner: None,
        }
    }

    /// An inference produced by analysis. Confidence is capped at 0.9 because
    /// inferred content must never masquerade as a verified fact.
    pub fn inferred(
        kind: KnowledgeKind,
        title: impl Into<String>,
        content: impl Into<String>,
        source: Option<String>,
        confidence: f64,
    ) -> Self {
        Self {
            kind,
            title: title.into(),
            content: content.into(),
            provenance: Provenance::Inferred,
            source,
            source_path: None,
            confidence: Some(confidence.clamp(0.0, 0.9)),
            critical: false,
            tags: Vec::new(),
            observed_at: None,
            valid_until: None,
            owner: None,
        }
    }

    pub fn user_confirmed(
        kind: KnowledgeKind,
        title: impl Into<String>,
        content: impl Into<String>,
        owner: Option<String>,
    ) -> Self {
        Self {
            kind,
            title: title.into(),
            content: content.into(),
            provenance: Provenance::UserConfirmed,
            source: Some(owner.clone().unwrap_or_else(|| "user".to_string())),
            source_path: None,
            confidence: None,
            critical: false,
            tags: Vec::new(),
            observed_at: None,
            valid_until: None,
            owner,
        }
    }

    pub fn with_source_path(mut self, path: impl Into<String>) -> Self {
        self.source_path = Some(path.into());
        self
    }

    pub fn with_tags(mut self, tags: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.tags = tags.into_iter().map(Into::into).collect();
        self
    }

    pub fn critical(mut self, critical: bool) -> Self {
        self.critical = critical;
        self
    }

    pub fn with_confidence(mut self, confidence: f64) -> Self {
        self.confidence = Some(confidence.clamp(0.0, 0.9));
        self
    }
}

/// A file tracked by the incremental project index.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct IndexedFile {
    pub path: String,
    pub sha256: String,
    pub size: i64,
    pub mtime_ms: Option<i64>,
    pub language: Option<String>,
    pub category: String,
    pub line_count: i64,
    pub summary: Option<String>,
    pub last_indexed_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FileToIndex {
    pub path: String,
    pub sha256: String,
    pub size: i64,
    pub mtime_ms: Option<i64>,
    pub language: Option<String>,
    pub category: String,
    pub line_count: i64,
    pub summary: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Active,
    Ended,
}

impl SessionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            SessionStatus::Active => "active",
            SessionStatus::Ended => "ended",
        }
    }
}

impl fmt::Display for SessionStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for SessionStatus {
    type Err = KernError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "active" => Ok(SessionStatus::Active),
            "ended" => Ok(SessionStatus::Ended),
            other => Err(KernError::InvalidInput(format!(
                "unknown session status `{other}`"
            ))),
        }
    }
}

/// A registered agent session working in the project.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Session {
    pub id: String,
    pub harness: String,
    pub external_id: Option<String>,
    pub name: Option<String>,
    pub working_dir: Option<String>,
    pub worktree: Option<String>,
    pub status: SessionStatus,
    pub metadata: serde_json::Value,
    pub started_at: String,
    pub last_seen_at: String,
    pub ended_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NewSession {
    pub harness: String,
    pub external_id: Option<String>,
    pub name: Option<String>,
    pub working_dir: Option<String>,
    pub worktree: Option<String>,
    pub metadata: serde_json::Value,
}

impl NewSession {
    pub fn new(harness: impl Into<String>) -> Self {
        Self {
            harness: harness.into(),
            external_id: None,
            name: None,
            working_dir: None,
            worktree: None,
            metadata: serde_json::Value::Object(Default::default()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Open,
    InProgress,
    Blocked,
    Done,
    Abandoned,
}

impl TaskStatus {
    pub const ALL: [TaskStatus; 5] = [
        TaskStatus::Open,
        TaskStatus::InProgress,
        TaskStatus::Blocked,
        TaskStatus::Done,
        TaskStatus::Abandoned,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            TaskStatus::Open => "open",
            TaskStatus::InProgress => "in_progress",
            TaskStatus::Blocked => "blocked",
            TaskStatus::Done => "done",
            TaskStatus::Abandoned => "abandoned",
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, TaskStatus::Done | TaskStatus::Abandoned)
    }
}

impl fmt::Display for TaskStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for TaskStatus {
    type Err = KernError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "open" | "todo" => Ok(TaskStatus::Open),
            "in_progress" | "inprogress" | "active" => Ok(TaskStatus::InProgress),
            "blocked" => Ok(TaskStatus::Blocked),
            "done" | "completed" => Ok(TaskStatus::Done),
            "abandoned" | "cancelled" | "canceled" => Ok(TaskStatus::Abandoned),
            other => Err(KernError::InvalidInput(format!(
                "unknown task status `{other}`"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskPriority {
    Low,
    Normal,
    High,
    Urgent,
}

impl TaskPriority {
    pub fn as_str(self) -> &'static str {
        match self {
            TaskPriority::Low => "low",
            TaskPriority::Normal => "normal",
            TaskPriority::High => "high",
            TaskPriority::Urgent => "urgent",
        }
    }
}

impl fmt::Display for TaskPriority {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for TaskPriority {
    type Err = KernError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "low" => Ok(TaskPriority::Low),
            "normal" | "medium" => Ok(TaskPriority::Normal),
            "high" => Ok(TaskPriority::High),
            "urgent" | "critical" => Ok(TaskPriority::Urgent),
            other => Err(KernError::InvalidInput(format!(
                "unknown task priority `{other}`"
            ))),
        }
    }
}

/// A tracked unit of work with ownership and completion evidence.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub description: String,
    pub status: TaskStatus,
    pub priority: TaskPriority,
    pub owner_session: Option<String>,
    pub created_by: Option<String>,
    /// Project-relative files this task expects to touch, used for conflict detection.
    pub files: Vec<String>,
    pub evidence: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub completed_at: Option<String>,
    #[serde(default)]
    pub dependencies: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NewTask {
    pub title: String,
    pub description: String,
    pub priority: TaskPriority,
    pub created_by: Option<String>,
    pub files: Vec<String>,
    pub dependencies: Vec<String>,
}

impl NewTask {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            description: String::new(),
            priority: TaskPriority::Normal,
            created_by: None,
            files: Vec::new(),
            dependencies: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LockMode {
    Shared,
    Exclusive,
}

impl LockMode {
    pub fn as_str(self) -> &'static str {
        match self {
            LockMode::Shared => "shared",
            LockMode::Exclusive => "exclusive",
        }
    }
}

impl fmt::Display for LockMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for LockMode {
    type Err = KernError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "shared" | "read" => Ok(LockMode::Shared),
            "exclusive" | "write" => Ok(LockMode::Exclusive),
            other => Err(KernError::InvalidInput(format!(
                "unknown lock mode `{other}`"
            ))),
        }
    }
}

/// A cooperative, expiring lock. This is advisory coordination, not an
/// operating-system security boundary.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Lock {
    pub resource: String,
    pub session_id: String,
    pub mode: LockMode,
    pub reason: Option<String>,
    pub acquired_at: String,
    pub expires_at: String,
    pub heartbeat_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageKind {
    Finding,
    Update,
    Handoff,
    Status,
    Question,
}

impl MessageKind {
    pub fn as_str(self) -> &'static str {
        match self {
            MessageKind::Finding => "finding",
            MessageKind::Update => "update",
            MessageKind::Handoff => "handoff",
            MessageKind::Status => "status",
            MessageKind::Question => "question",
        }
    }
}

impl fmt::Display for MessageKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for MessageKind {
    type Err = KernError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "finding" => Ok(MessageKind::Finding),
            "update" => Ok(MessageKind::Update),
            "handoff" => Ok(MessageKind::Handoff),
            "status" => Ok(MessageKind::Status),
            "question" => Ok(MessageKind::Question),
            other => Err(KernError::InvalidInput(format!(
                "unknown message kind `{other}`"
            ))),
        }
    }
}

/// A structured project-scoped message between sessions.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Message {
    pub id: String,
    pub from_session: String,
    pub to_session: Option<String>,
    pub task_id: Option<String>,
    pub kind: MessageKind,
    pub body: String,
    pub created_at: String,
    pub read_at: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditOutcome {
    Allow,
    Deny,
    RequireApproval,
    Info,
    Error,
}

impl AuditOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            AuditOutcome::Allow => "allow",
            AuditOutcome::Deny => "deny",
            AuditOutcome::RequireApproval => "require_approval",
            AuditOutcome::Info => "info",
            AuditOutcome::Error => "error",
        }
    }
}

impl fmt::Display for AuditOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for AuditOutcome {
    type Err = KernError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "allow" => Ok(AuditOutcome::Allow),
            "deny" => Ok(AuditOutcome::Deny),
            "require_approval" | "approval" => Ok(AuditOutcome::RequireApproval),
            "info" => Ok(AuditOutcome::Info),
            "error" => Ok(AuditOutcome::Error),
            other => Err(KernError::InvalidInput(format!(
                "unknown audit outcome `{other}`"
            ))),
        }
    }
}

/// A structured audit record of an observable operation or policy decision.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AuditRecord {
    pub id: i64,
    pub ts: String,
    pub actor: Option<String>,
    pub action: String,
    pub subject: Option<String>,
    pub outcome: AuditOutcome,
    pub details: serde_json::Value,
    pub policy_rule: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NewAudit {
    pub actor: Option<String>,
    pub action: String,
    pub subject: Option<String>,
    pub outcome: AuditOutcome,
    pub details: serde_json::Value,
    pub policy_rule: Option<String>,
}

impl NewAudit {
    pub fn info(action: impl Into<String>, details: serde_json::Value) -> Self {
        Self {
            actor: None,
            action: action.into(),
            subject: None,
            outcome: AuditOutcome::Info,
            details,
            policy_rule: None,
        }
    }
}

/// Usage accounting event. Measured values and estimates are kept separate.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UsageEvent {
    pub id: i64,
    pub ts: String,
    pub session_id: Option<String>,
    pub operation: String,
    /// Tokens actually reported/measured by a harness, when available.
    pub measured_tokens: Option<i64>,
    /// Estimated tokens avoided by retrieval/optimization. Always an estimate.
    pub estimated_tokens_saved: Option<i64>,
    pub bytes_returned: i64,
    /// Kern's own overhead (context header, instructions) in bytes.
    pub overhead_bytes: i64,
    pub details: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NewUsage {
    pub session_id: Option<String>,
    pub operation: String,
    pub measured_tokens: Option<i64>,
    pub estimated_tokens_saved: Option<i64>,
    pub bytes_returned: i64,
    pub overhead_bytes: i64,
    pub details: serde_json::Value,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct UsageSummary {
    pub events: i64,
    pub measured_tokens: i64,
    pub estimated_tokens_saved: i64,
    pub bytes_returned: i64,
    pub overhead_bytes: i64,
    /// Sum of per-event estimated savings, where each estimate is already net
    /// of Kern's framing overhead (see `ContextPack::estimated_tokens_saved`).
    /// Overhead is reported separately in `overhead_bytes`. Never includes
    /// measured tokens, which are consumption rather than savings.
    pub net_estimated_tokens_saved: i64,
}

/// Outcome of one local quality-gate execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Passed,
    Failed,
    TimedOut,
}

impl CheckStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            CheckStatus::Passed => "passed",
            CheckStatus::Failed => "failed",
            CheckStatus::TimedOut => "timed_out",
        }
    }
}

impl fmt::Display for CheckStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for CheckStatus {
    type Err = KernError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "passed" | "pass" | "ok" => Ok(CheckStatus::Passed),
            "failed" | "fail" => Ok(CheckStatus::Failed),
            "timed_out" | "timeout" | "timedout" => Ok(CheckStatus::TimedOut),
            other => Err(KernError::InvalidInput(format!(
                "unknown check status `{other}`"
            ))),
        }
    }
}

/// Input for recording one quality-gate execution.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NewCheckRun {
    pub gate: String,
    pub command: String,
    pub status: CheckStatus,
    pub exit_code: Option<i32>,
    pub duration_ms: i64,
    pub output_digest: Option<String>,
    pub output_summary: Option<String>,
    pub task_id: Option<String>,
    pub session_id: Option<String>,
}

/// A recorded local quality-gate execution (evidence, not a model claim).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CheckRun {
    pub id: i64,
    pub ts: String,
    pub gate: String,
    pub command: String,
    pub status: CheckStatus,
    pub exit_code: Option<i32>,
    pub duration_ms: i64,
    pub output_digest: Option<String>,
    pub output_summary: Option<String>,
    pub task_id: Option<String>,
    pub session_id: Option<String>,
}

/// A repeated failure signature tracked across sessions.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FailureRecord {
    pub signature: String,
    pub command: String,
    pub sample_output: Option<String>,
    pub count: i64,
    pub first_seen: String,
    pub last_seen: String,
    pub last_session: Option<String>,
    pub resolved: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provenance_confidences_are_sane_for_builders() {
        let inferred = NewKnowledge::inferred(KnowledgeKind::Architecture, "t", "c", None, 0.99);
        assert_eq!(inferred.confidence, Some(0.9));
        assert_eq!(inferred.provenance, Provenance::Inferred);
    }

    #[test]
    fn task_status_round_trips() {
        for s in TaskStatus::ALL {
            assert_eq!(s.as_str().parse::<TaskStatus>().unwrap(), s);
        }
    }
}
