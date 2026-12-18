use rusqlite::{params, Row};

use kernel_core::ids::now_rfc3339;
use kernel_core::models::{AuditOutcome, AuditRecord, NewAudit};
use kernel_core::Result;

use crate::{map_sqlite, parse_enum, parse_json, Store};

const AUDIT_COLUMNS: &str = "id, ts, actor, action, subject, outcome, details, policy_rule";

/// Filter for querying the audit trail.
#[derive(Debug, Clone)]
pub struct AuditFilter {
    pub outcome: Option<AuditOutcome>,
    pub action: Option<String>,
    pub subject: Option<String>,
    pub since: Option<String>,
    pub limit: usize,
}

impl Default for AuditFilter {
    fn default() -> Self {
        Self {
            outcome: None,
            action: None,
            subject: None,
            since: None,
            limit: 100,
        }
    }
}

fn row_to_audit(row: &Row<'_>) -> rusqlite::Result<AuditRecord> {
    let details: String = row.get(6)?;
    Ok(AuditRecord {
        id: row.get(0)?,
        ts: row.get(1)?,
        actor: row.get(2)?,
        action: row.get(3)?,
        subject: row.get(4)?,
        outcome: parse_enum(row.get::<_, String>(5)?, "audit outcome")?,
        details: parse_json(details)?,
        policy_rule: row.get(7)?,
    })
}

impl Store {
    /// Append an audit record.
    pub fn append_audit(&self, input: &NewAudit) -> Result<AuditRecord> {
        if input.action.trim().is_empty() {
            return Err(kernel_core::KernelError::InvalidInput(
                "audit action must not be empty".into(),
            ));
        }
        let ts = now_rfc3339();
        let details = serde_json::to_string(&input.details)?;
        self.conn
            .execute(
                "INSERT INTO audit (ts, actor, action, subject, outcome, details, policy_rule)
                 VALUES (?1,?2,?3,?4,?5,?6,?7)",
                params![
                    ts,
                    input.actor,
                    input.action,
                    input.subject,
                    input.outcome.as_str(),
                    details,
                    input.policy_rule
                ],
            )
            .map_err(map_sqlite)?;
        let id = self.conn.last_insert_rowid();
        self.conn
            .query_row(
                &format!("SELECT {AUDIT_COLUMNS} FROM audit WHERE id = ?1"),
                [id],
                row_to_audit,
            )
            .map_err(map_sqlite)
    }

    /// List audit records, newest first.
    pub fn list_audit(&self, filter: &AuditFilter) -> Result<Vec<AuditRecord>> {
        let mut sql = format!("SELECT {AUDIT_COLUMNS} FROM audit WHERE 1=1");
        let mut values: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(outcome) = filter.outcome {
            values.push(outcome.as_str().to_string().into());
            sql.push_str(&format!(" AND outcome = ?{}", values.len()));
        }
        if let Some(action) = &filter.action {
            values.push(action.clone().into());
            sql.push_str(&format!(" AND action = ?{}", values.len()));
        }
        if let Some(subject) = &filter.subject {
            values.push(subject.clone().into());
            sql.push_str(&format!(" AND subject = ?{}", values.len()));
        }
        if let Some(since) = &filter.since {
            values.push(since.clone().into());
            sql.push_str(&format!(" AND ts >= ?{}", values.len()));
        }
        sql.push_str(&format!(" ORDER BY id DESC LIMIT {}", filter.limit.max(1)));
        let mut stmt = self.conn.prepare(&sql).map_err(map_sqlite)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(values), row_to_audit)
            .map_err(map_sqlite)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(map_sqlite)?);
        }
        Ok(out)
    }

    pub fn count_audit(&self) -> Result<i64> {
        self.conn
            .query_row("SELECT COUNT(*) FROM audit", [], |row| row.get(0))
            .map_err(map_sqlite)
    }

    /// Delete audit records older than `cutoff_ts`.
    pub fn prune_audit_before(&self, cutoff_ts: &str) -> Result<usize> {
        let changed = self
            .conn
            .execute("DELETE FROM audit WHERE ts < ?1", [cutoff_ts])
            .map_err(map_sqlite)?;
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::mem;
    use serde_json::json;

    #[test]
    fn append_filter_and_prune() {
        let store = mem();
        let mut denied = NewAudit::info("command", json!({"command": "git push"}));
        denied.actor = Some("ses_a".into());
        denied.subject = Some("git push origin main".into());
        denied.outcome = AuditOutcome::RequireApproval;
        denied.policy_rule = Some("approval_commands".into());
        store.append_audit(&denied).unwrap();

        let info = NewAudit::info("session.register", json!({}));
        let rec = store.append_audit(&info).unwrap();
        assert!(rec.id > 0);
        assert_eq!(store.count_audit().unwrap(), 2);

        let filter = AuditFilter {
            outcome: Some(AuditOutcome::RequireApproval),
            ..AuditFilter::default()
        };
        let rows = store.list_audit(&filter).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].action, "command");
        assert_eq!(rows[0].details["command"], "git push");

        store
            .conn
            .execute("UPDATE audit SET ts = '2000-01-01T00:00:00Z'", [])
            .unwrap();
        assert_eq!(store.prune_audit_before("2001-01-01T00:00:00Z").unwrap(), 2);
        assert_eq!(store.count_audit().unwrap(), 0);
    }
}
