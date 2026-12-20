use rusqlite::{params, OptionalExtension, Row};

use kern_core::ids::now_rfc3339;
use kern_core::models::{NewUsage, UsageEvent, UsageSummary};
use kern_core::{KernError, Result};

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
            return Err(KernError::InvalidInput(
                "usage operation must not be empty".into(),
            ));
        }
        if input.bytes_returned < 0 || input.overhead_bytes < 0 {
            return Err(KernError::InvalidInput(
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

    /// Record measured token usage reported by a harness integration or wrapper.
    ///
    /// At least one of `measured_tokens`, `input_tokens` or `output_tokens` is
    /// required. When `measured_tokens` is omitted it is derived as the checked
    /// sum of input and output tokens. When both are supplied they must agree,
    /// so measured consumption is never silently double-counted or fabricated.
    /// The session, when present, must already be registered. Measured events
    /// never carry estimated savings.
    #[allow(clippy::too_many_arguments)]
    pub fn record_measured_usage(
        &self,
        session_id: Option<&str>,
        operation: &str,
        input_tokens: Option<i64>,
        output_tokens: Option<i64>,
        measured_tokens: Option<i64>,
        details: serde_json::Value,
    ) -> Result<UsageEvent> {
        let operation = operation.trim();
        if operation.is_empty() {
            return Err(KernError::InvalidInput(
                "usage operation must not be empty".into(),
            ));
        }
        if let Some(session_id) = session_id {
            if self.get_session(session_id)?.is_none() {
                return Err(KernError::NotFound(format!(
                    "session `{session_id}` for usage record"
                )));
            }
        }
        for (label, value) in [
            ("input_tokens", input_tokens),
            ("output_tokens", output_tokens),
            ("measured_tokens", measured_tokens),
        ] {
            if value.is_some_and(|tokens| tokens < 0) {
                return Err(KernError::InvalidInput(format!(
                    "{label} must not be negative"
                )));
            }
        }
        if input_tokens.is_none() && output_tokens.is_none() && measured_tokens.is_none() {
            return Err(KernError::InvalidInput(
                "provide at least one of measured_tokens, input_tokens or output_tokens".into(),
            ));
        }
        let split = input_tokens
            .unwrap_or(0)
            .checked_add(output_tokens.unwrap_or(0));
        let Some(split) = split else {
            return Err(KernError::InvalidInput(
                "input_tokens + output_tokens overflow".into(),
            ));
        };
        let effective = match measured_tokens {
            Some(measured) => {
                if (input_tokens.is_some() || output_tokens.is_some()) && measured != split {
                    return Err(KernError::InvalidInput(format!(
                        "measured_tokens ({measured}) must equal input_tokens + output_tokens ({split}) when both are supplied"
                    )));
                }
                measured
            }
            None => split,
        };
        self.record_usage(&NewUsage {
            session_id: session_id.map(str::to_string),
            operation: operation.to_string(),
            measured_tokens: Some(effective),
            estimated_tokens_saved: None,
            bytes_returned: 0,
            overhead_bytes: 0,
            details,
        })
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
    /// estimate net of Kern's own framing overhead (see `kern-context`), so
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

    #[test]
    fn measured_usage_ingestion_validates_and_stays_separate_from_estimates() {
        let store = mem();
        let session = store
            .register_session(&kern_core::models::NewSession::new("claude-code"))
            .unwrap();
        let event = store
            .record_measured_usage(
                Some(&session.id),
                "harness.turn",
                Some(1200),
                Some(300),
                None,
                json!({ "source": "transcript" }),
            )
            .unwrap();
        assert_eq!(event.measured_tokens, Some(1500));
        assert_eq!(event.estimated_tokens_saved, None);
        assert_eq!(event.session_id.as_deref(), Some(session.id.as_str()));

        let measured = store
            .record_measured_usage(None, "harness.session", None, None, Some(42), json!({}))
            .unwrap();
        assert_eq!(measured.measured_tokens, Some(42));

        // Supplying both split and total must agree.
        assert!(store
            .record_measured_usage(None, "x", Some(1), Some(2), Some(4), json!({}))
            .is_err());
        assert!(store
            .record_measured_usage(None, "x", None, None, None, json!({}))
            .is_err());
        assert!(store
            .record_measured_usage(None, "x", Some(-1), None, None, json!({}))
            .is_err());
        assert!(store
            .record_measured_usage(Some("ses_missing"), "x", None, None, Some(1), json!({}))
            .is_err());

        let summary = store.usage_summary(None).unwrap();
        assert_eq!(summary.events, 2);
        assert_eq!(summary.measured_tokens, 1542);
        assert_eq!(summary.estimated_tokens_saved, 0);
        assert_eq!(summary.net_estimated_tokens_saved, 0);
    }
}
