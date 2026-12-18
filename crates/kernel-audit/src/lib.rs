//! Audit trail helpers for KERNEL: recording, summaries, JSONL export and
//! retention pruning.
//!
//! Audit records live in the project's authoritative SQLite store through
//! `kernel-storage`. This crate only adds the higher-level operations used by
//! the CLI and adapters; it never exposes secret redaction itself, so callers
//! must redact sensitive values in `details`, `subject` and `actor` before
//! recording them.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use kernel_core::config::RetentionSection;
use kernel_core::ids::timestamp_days_ago;
use kernel_core::models::{AuditOutcome, AuditRecord, NewAudit};
use kernel_core::Result;
use kernel_storage::{AuditFilter, Store};

/// Upper bound on rows retrieved for a summary. Large enough that a local
/// project audit trail is summarized completely in practice.
const SUMMARY_LIMIT: usize = 1_000_000;

/// Append an audit record and return the stored row.
#[allow(clippy::too_many_arguments)]
pub fn record(
    store: &Store,
    actor: Option<&str>,
    action: &str,
    subject: Option<&str>,
    outcome: AuditOutcome,
    details: serde_json::Value,
    policy_rule: Option<&str>,
) -> Result<AuditRecord> {
    let input = NewAudit {
        actor: actor.map(str::to_string),
        action: action.to_string(),
        subject: subject.map(str::to_string),
        outcome,
        details,
        policy_rule: policy_rule.map(str::to_string),
    };
    store.append_audit(&input)
}

/// Aggregate counts over matching audit records.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditSummary {
    pub total: i64,
    /// Counts keyed by the canonical outcome name, in sorted order.
    pub by_outcome: BTreeMap<String, i64>,
}

/// Summarize audit records, optionally restricted to timestamps at or after
/// `since` (RFC 3339, UTC).
pub fn summary(store: &Store, since: Option<&str>) -> Result<AuditSummary> {
    let records = store.list_audit(&AuditFilter {
        since: since.map(str::to_string),
        limit: SUMMARY_LIMIT,
        ..AuditFilter::default()
    })?;
    let mut summary = AuditSummary::default();
    for record in records {
        summary.total += 1;
        *summary
            .by_outcome
            .entry(record.outcome.as_str().to_string())
            .or_insert(0) += 1;
    }
    Ok(summary)
}

/// Export matching audit records as JSON Lines, newest first.
///
/// Each line is one serialized [`AuditRecord`]. A non-empty export ends with a
/// trailing newline; an empty match set yields an empty string.
pub fn export_jsonl(store: &Store, filter: &AuditFilter) -> Result<String> {
    let records = store.list_audit(filter)?;
    let mut out = String::new();
    for record in &records {
        out.push_str(&serde_json::to_string(record)?);
        out.push('\n');
    }
    Ok(out)
}

/// Counts of rows removed by a retention prune.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PruneReport {
    pub audit_deleted: usize,
    pub usage_deleted: usize,
    pub sessions_deleted: usize,
}

/// Delete audit records, usage events and ended sessions older than the given
/// RFC 3339 cutoffs. Active sessions are never removed.
pub fn prune_before(
    store: &Store,
    audit_cutoff: &str,
    usage_cutoff: &str,
    session_cutoff: &str,
) -> Result<PruneReport> {
    Ok(PruneReport {
        audit_deleted: store.prune_audit_before(audit_cutoff)?,
        usage_deleted: store.prune_usage_before(usage_cutoff)?,
        sessions_deleted: store.prune_ended_sessions(session_cutoff)?,
    })
}

/// Apply the project's retention configuration, computing one cutoff per data
/// class from the current time.
pub fn prune_by_retention(store: &Store, config: &RetentionSection) -> Result<PruneReport> {
    let audit_cutoff = timestamp_days_ago(config.audit_days);
    let usage_cutoff = timestamp_days_ago(config.usage_days);
    let session_cutoff = timestamp_days_ago(config.ended_sessions_days);
    prune_before(store, &audit_cutoff, &usage_cutoff, &session_cutoff)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kernel_core::models::{NewSession, NewUsage};
    use serde_json::json;

    fn mem_store() -> Store {
        Store::open_in_memory().expect("open in-memory store")
    }

    fn record_usage(store: &Store, operation: &str) {
        store
            .record_usage(&NewUsage {
                session_id: None,
                operation: operation.to_string(),
                measured_tokens: Some(100),
                estimated_tokens_saved: Some(40),
                bytes_returned: 512,
                overhead_bytes: 64,
                details: json!({}),
            })
            .unwrap();
    }

    fn ended_session(store: &Store) -> String {
        let session = store
            .register_session(&NewSession::new("claude-code"))
            .unwrap();
        assert!(store.end_session(&session.id).unwrap());
        session.id
    }

    fn active_session(store: &Store) -> String {
        store
            .register_session(&NewSession::new("claude-code"))
            .unwrap()
            .id
    }

    #[test]
    fn record_stores_fields_and_rejects_empty_action() {
        let store = mem_store();
        let stored = record(
            &store,
            Some("ses_1"),
            "file.write",
            Some(".env"),
            AuditOutcome::Deny,
            json!({"path": ".env", "policy": "protected_paths"}),
            Some("protected_paths"),
        )
        .unwrap();
        assert!(stored.id > 0);
        assert_eq!(stored.actor.as_deref(), Some("ses_1"));
        assert_eq!(stored.action, "file.write");
        assert_eq!(stored.subject.as_deref(), Some(".env"));
        assert_eq!(stored.outcome, AuditOutcome::Deny);
        assert_eq!(stored.details["policy"], "protected_paths");
        assert_eq!(stored.policy_rule.as_deref(), Some("protected_paths"));
        assert!(stored.ts.ends_with('Z'));

        let minimal = record(
            &store,
            None,
            "session.prune",
            None,
            AuditOutcome::Info,
            json!({}),
            None,
        )
        .unwrap();
        assert!(minimal.id > stored.id);
        assert!(minimal.actor.is_none());
        assert!(minimal.subject.is_none());
        assert!(minimal.policy_rule.is_none());

        let err = record(
            &store,
            None,
            "   ",
            None,
            AuditOutcome::Info,
            json!({}),
            None,
        );
        assert!(err.is_err());
    }

    #[test]
    fn summary_counts_totals_and_outcomes_with_since_filter() {
        let store = mem_store();
        record(
            &store,
            None,
            "file.write",
            Some("a.rs"),
            AuditOutcome::Allow,
            json!({}),
            None,
        )
        .unwrap();
        record(
            &store,
            None,
            "command",
            Some("git push"),
            AuditOutcome::RequireApproval,
            json!({}),
            Some("approval_commands"),
        )
        .unwrap();
        record(
            &store,
            None,
            "command",
            Some("rm -rf /"),
            AuditOutcome::Deny,
            json!({}),
            Some("restricted_commands"),
        )
        .unwrap();
        record(
            &store,
            None,
            "command",
            Some("rm -rf /"),
            AuditOutcome::Deny,
            json!({}),
            Some("restricted_commands"),
        )
        .unwrap();
        record(
            &store,
            None,
            "export",
            None,
            AuditOutcome::Error,
            json!({"error": "disk"}),
            None,
        )
        .unwrap();

        let full = summary(&store, None).unwrap();
        assert_eq!(full.total, 5);
        assert_eq!(
            full.by_outcome,
            BTreeMap::from([
                ("allow".to_string(), 1),
                ("deny".to_string(), 2),
                ("error".to_string(), 1),
                ("require_approval".to_string(), 1),
            ])
        );

        let future = summary(&store, Some("2999-01-01T00:00:00Z")).unwrap();
        assert_eq!(future.total, 0);
        assert!(future.by_outcome.is_empty());

        let past = summary(&store, Some("2000-01-01T00:00:00Z")).unwrap();
        assert_eq!(past, full);

        // Summary serializes with stable outcome keys.
        let json = serde_json::to_string(&full).unwrap();
        let parsed: AuditSummary = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, full);
    }

    #[test]
    fn export_jsonl_is_newest_first_and_parseable() {
        let store = mem_store();
        let first = record(
            &store,
            Some("ses_a"),
            "session.register",
            None,
            AuditOutcome::Info,
            json!({"n": 1}),
            None,
        )
        .unwrap();
        let second = record(
            &store,
            Some("ses_a"),
            "command",
            Some("git push origin main"),
            AuditOutcome::RequireApproval,
            json!({"n": 2}),
            Some("approval_commands"),
        )
        .unwrap();
        let third = record(
            &store,
            None,
            "file.delete",
            Some(".env"),
            AuditOutcome::Deny,
            json!({"n": 3}),
            Some("protected_paths"),
        )
        .unwrap();

        let all = export_jsonl(&store, &AuditFilter::default()).unwrap();
        assert!(all.ends_with('\n'));
        assert_eq!(all.matches('\n').count(), 3);
        let lines: Vec<&str> = all.lines().collect();
        assert_eq!(lines.len(), 3);
        let parsed: Vec<AuditRecord> = lines
            .iter()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(
            parsed.iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![third.id, second.id, first.id]
        );
        assert_eq!(parsed[0].outcome, AuditOutcome::Deny);
        assert_eq!(parsed[1].policy_rule.as_deref(), Some("approval_commands"));
        assert_eq!(parsed[2].details["n"], 1);
        for line in &lines {
            let value: serde_json::Value = serde_json::from_str(line).unwrap();
            assert!(value.get("id").is_some());
            assert!(value.get("ts").is_some());
            assert!(value.get("outcome").is_some());
        }

        let denied = export_jsonl(
            &store,
            &AuditFilter {
                outcome: Some(AuditOutcome::Deny),
                ..AuditFilter::default()
            },
        )
        .unwrap();
        assert_eq!(denied.lines().count(), 1);
        assert_eq!(
            serde_json::from_str::<AuditRecord>(denied.trim())
                .unwrap()
                .id,
            third.id
        );

        let limited = export_jsonl(
            &store,
            &AuditFilter {
                limit: 2,
                ..AuditFilter::default()
            },
        )
        .unwrap();
        assert_eq!(limited.lines().count(), 2);
        assert!(limited.starts_with(&format!("{{\"id\":{},\"ts\":", third.id)));

        let empty = export_jsonl(
            &store,
            &AuditFilter {
                subject: Some("no-such-subject".into()),
                ..AuditFilter::default()
            },
        )
        .unwrap();
        assert!(empty.is_empty());
    }

    #[test]
    fn prune_before_deletes_old_rows_and_keeps_fresh_and_active_ones() {
        let store = mem_store();
        record(&store, None, "a", None, AuditOutcome::Info, json!({}), None).unwrap();
        record(
            &store,
            None,
            "b",
            None,
            AuditOutcome::Allow,
            json!({}),
            None,
        )
        .unwrap();
        record_usage(&store, "context.pack");
        record_usage(&store, "context.search");
        let ended = ended_session(&store);
        let active = active_session(&store);

        let future = prune_before(
            &store,
            "2999-01-01T00:00:00Z",
            "2999-01-01T00:00:00Z",
            "2999-01-01T00:00:00Z",
        )
        .unwrap();
        assert_eq!(
            future,
            PruneReport {
                audit_deleted: 2,
                usage_deleted: 2,
                sessions_deleted: 1,
            }
        );
        assert_eq!(store.count_audit().unwrap(), 0);
        assert!(store.list_usage(None, 10).unwrap().is_empty());
        assert!(store.get_session(&ended).unwrap().is_none());
        assert!(store.get_session(&active).unwrap().is_some());

        // Fresh rows survive a cutoff in the distant past.
        record(
            &store,
            None,
            "fresh",
            None,
            AuditOutcome::Info,
            json!({}),
            None,
        )
        .unwrap();
        record_usage(&store, "context.pack");
        let fresh_ended = ended_session(&store);
        let past = prune_before(
            &store,
            "2000-01-01T00:00:00Z",
            "2000-01-01T00:00:00Z",
            "2000-01-01T00:00:00Z",
        )
        .unwrap();
        assert_eq!(past, PruneReport::default());
        assert_eq!(store.count_audit().unwrap(), 1);
        assert_eq!(store.list_usage(None, 10).unwrap().len(), 1);
        assert!(store.get_session(&fresh_ended).unwrap().is_some());
        assert!(store.get_session(&active).unwrap().is_some());
    }

    #[test]
    fn prune_by_retention_uses_configured_windows() {
        let store = mem_store();
        record(&store, None, "a", None, AuditOutcome::Info, json!({}), None).unwrap();
        record_usage(&store, "context.pack");
        let fresh_ended = ended_session(&store);
        let active = active_session(&store);

        // Very long retention leaves freshly written data untouched.
        let long = RetentionSection {
            audit_days: 36_500,
            usage_days: 36_500,
            ended_sessions_days: 36_500,
        };
        assert_eq!(
            prune_by_retention(&store, &long).unwrap(),
            PruneReport::default()
        );
        assert_eq!(store.count_audit().unwrap(), 1);
        assert_eq!(store.list_usage(None, 10).unwrap().len(), 1);
        assert!(store.get_session(&fresh_ended).unwrap().is_some());

        // An ended session whose last heartbeat predates the window is pruned
        // while fresh ended sessions and active sessions remain.
        let stale_ended = ended_session(&store);
        assert!(store
            .set_session_last_seen(&stale_ended, "2000-01-01T00:00:00Z")
            .unwrap());
        let report = prune_by_retention(&store, &RetentionSection::default()).unwrap();
        assert_eq!(
            report,
            PruneReport {
                audit_deleted: 0,
                usage_deleted: 0,
                sessions_deleted: 1,
            }
        );
        assert!(store.get_session(&stale_ended).unwrap().is_none());
        assert!(store.get_session(&fresh_ended).unwrap().is_some());
        assert!(store.get_session(&active).unwrap().is_some());
        assert_eq!(store.count_audit().unwrap(), 1);
        assert_eq!(store.list_usage(None, 10).unwrap().len(), 1);
    }
}
