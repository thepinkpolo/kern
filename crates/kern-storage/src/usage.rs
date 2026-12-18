use rusqlite::{params, OptionalExtension, Row};

use kernel_core::ids::now_rfc3339;
use kernel_core::models::{NewUsage, UsageEvent, UsageSummary};
use kernel_core::{KernelError, Result};

use crate::{map_sqlite, parse_json, Store};

const USAGE_COLUMNS: &str = "id, ts, session_id, operation, measured_tokens, estimated_tokens_saved, bytes_returned, overhead_bytes, details";

fn row_to_usage(row: &Row<'_>) -> rusqlite::Result<UsageEvent> {
    let details: String = row.get(8)?;
    Ok(UsageEvent {
        id: row.get(0)?,
        ts: row.get(1)?,
        session_id: row.get(2)?,
        operation: row.get(3)?,
        measured_tokens: row.get(4)?,
        estimated_tokens_saved: row.get(5)?,
        bytes_returned: row.get(6)?,
        overhead_bytes: row.get(7)?,
        details: parse_json(details)?,
    })
}

impl Store {
    /// Record a usage event. Measured consumption and estimated savings stay
    /// in separate columns; they are never merged into a single claim.
    pub fn record_usage(&self, input: &NewUsage) -> Result<UsageEvent> {
        if input.operation.trim().is_empty() {
            return Err(KernelError::InvalidInput(
                "usage operation must not be empty".into(),
            ));
        }
        if input.bytes_returned < 0 || input.overhead_bytes < 0 {
            return Err(KernelError::InvalidInput(
                "byte counts must not be negative".into(),
            ));
        }
        let ts = now_rfc3339();
        let details = serde_json::to_string(&input.details)?;
        self.conn
            .execute(
                "INSERT INTO usage_events (ts, session_id, operation, measured_tokens, estimated_tokens_saved, bytes_returned, overhead_bytes, details)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                params![
                    ts,
                    input.session_id,
                    input.operation,
                    input.measured_tokens,
                    input.estimated_tokens_saved,
                    input.bytes_returned,
                    input.overhead_bytes,
                    details
                ],
            )
            .map_err(map_sqlite)?;
        let id = self.conn.last_insert_rowid();
        self.conn
            .query_row(
                &format!("SELECT {USAGE_COLUMNS} FROM usage_events WHERE id = ?1"),
                [id],
                row_to_usage,
            )
            .map_err(map_sqlite)
    }

    pub fn list_usage(&self, since: Option<&str>, limit: usize) -> Result<Vec<UsageEvent>> {
        let sql = if since.is_some() {
            format!(
                "SELECT {USAGE_COLUMNS} FROM usage_events WHERE ts >= ?1 ORDER BY id DESC LIMIT ?2"
            )
        } else {
            format!("SELECT {USAGE_COLUMNS} FROM usage_events ORDER BY id DESC LIMIT ?1")
        };
        let mut stmt = self.conn.prepare(&sql).map_err(map_sqlite)?;
        let mut out = Vec::new();
        if let Some(since) = since {
            let rows = stmt
                .query_map(params![since, limit as i64], row_to_usage)
                .map_err(map_sqlite)?;
            for row in rows {
                out.push(row.map_err(map_sqlite)?);
            }
        } else {
            let rows = stmt
                .query_map([limit as i64], row_to_usage)
                .map_err(map_sqlite)?;
            for row in rows {
                out.push(row.map_err(map_sqlite)?);
            }
        }
        Ok(out)
    }

    /// Aggregate usage. Each event's `estimated_tokens_saved` is already an
    /// estimate net of KERNEL's own framing overhead (see `kernel-context`), so
    /// `net_estimated_tokens_saved` sums those net estimates without deducting
    /// overhead a second time. `overhead_bytes` is reported separately for
    /// transparency.
    pub fn usage_summary(&self, since: Option<&str>) -> Result<UsageSummary> {
        let mut summary = UsageSummary::default();
        let row = if let Some(since) = since {
            self.conn
                .query_row(
                    "SELECT COUNT(*), COALESCE(SUM(measured_tokens),0), COALESCE(SUM(estimated_tokens_saved),0),
                            COALESCE(SUM(bytes_returned),0), COALESCE(SUM(overhead_bytes),0)
                     FROM usage_events WHERE ts >= ?1",
                    [since],
                    |row| {
                        Ok(UsageSummary {
                            events: row.get(0)?,
                            measured_tokens: row.get(1)?,
                            estimated_tokens_saved: row.get(2)?,
                            bytes_returned: row.get(3)?,
                            overhead_bytes: row.get(4)?,
                            net_estimated_tokens_saved: 0,
                        })
                    },
                )
                .optional()
                .map_err(map_sqlite)?
        } else {
            self.conn
                .query_row(
                    "SELECT COUNT(*), COALESCE(SUM(measured_tokens),0), COALESCE(SUM(estimated_tokens_saved),0),
                            COALESCE(SUM(bytes_returned),0), COALESCE(SUM(overhead_bytes),0)
                     FROM usage_events",
                    [],
                    |row| {
                        Ok(UsageSummary {
                            events: row.get(0)?,
                            measured_tokens: row.get(1)?,
                            estimated_tokens_saved: row.get(2)?,
                            bytes_returned: row.get(3)?,
                            overhead_bytes: row.get(4)?,
                            net_estimated_tokens_saved: 0,
                        })
                    },
                )
                .optional()
                .map_err(map_sqlite)?
        };
        if let Some(row) = row {
            summary = row;
        }
        summary.net_estimated_tokens_saved = summary.estimated_tokens_saved;
        Ok(summary)
    }

    pub fn prune_usage_before(&self, cutoff_ts: &str) -> Result<usize> {
        let changed = self
            .conn
            .execute("DELETE FROM usage_events WHERE ts < ?1", [cutoff_ts])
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
    fn measured_and_estimated_are_kept_separate() {
        let store = mem();
        store
            .record_usage(&NewUsage {
                session_id: Some("ses_a".into()),
                operation: "context.pack".into(),
                measured_tokens: Some(1200),
                estimated_tokens_saved: Some(800),
                bytes_returned: 4000,
                overhead_bytes: 400,
                details: json!({"items": 5}),
            })
            .unwrap();
        store
            .record_usage(&NewUsage {
                session_id: None,
                operation: "hook.pre_tool_use".into(),
                measured_tokens: None,
                estimated_tokens_saved: None,
                bytes_returned: 200,
                overhead_bytes: 50,
                details: json!({}),
            })
            .unwrap();
        let summary = store.usage_summary(None).unwrap();
        assert_eq!(summary.events, 2);
        assert_eq!(summary.measured_tokens, 1200);
        assert_eq!(summary.estimated_tokens_saved, 800);
        assert_eq!(summary.bytes_returned, 4200);
        assert_eq!(summary.overhead_bytes, 450);
        // Per-event saved estimates are already net of overhead; summing must
        // not subtract overhead a second time.
        assert_eq!(summary.net_estimated_tokens_saved, 800);
        let events = store.list_usage(None, 10).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].operation, "hook.pre_tool_use");
    }

    #[test]
    fn invalid_usage_is_rejected() {
        let store = mem();
        let bad = NewUsage {
            session_id: None,
            operation: "x".into(),
            measured_tokens: None,
            estimated_tokens_saved: None,
            bytes_returned: -1,
            overhead_bytes: 0,
            details: json!({}),
        };
        assert!(store.record_usage(&bad).is_err());
    }
}
