use rusqlite::{params, OptionalExtension, Row};

use kernel_core::ids::{now_rfc3339, sha256_hex};
use kernel_core::models::FailureRecord;
use kernel_core::{KernelError, Result};

use crate::{map_sqlite, Store};

const FAILURE_COLUMNS: &str =
    "signature, command, sample_output, count, first_seen, last_seen, last_session, resolved";

/// Normalize a command string for matching repeated failures.
pub fn normalize_command(command: &str) -> String {
    command.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Normalize the last non-empty output line: strip digits (line numbers, ports,
/// timings, addresses) so equivalent failures share a signature.
pub fn normalize_output(output: &str) -> String {
    let line = output
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let mut out = String::new();
    let mut last_was_hash = false;
    for ch in line.chars() {
        if ch.is_ascii_digit() {
            if !last_was_hash {
                out.push('#');
                last_was_hash = true;
            }
        } else {
            out.push(ch);
            last_was_hash = false;
        }
    }
    let collapsed = out.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(300).collect()
}

/// Stable signature for a (command, normalized failure output) pair.
pub fn failure_signature(command: &str, output: &str) -> String {
    let cmd = normalize_command(command);
    let line = normalize_output(output);
    sha256_hex(format!("{cmd}\n{line}"))[..16].to_string()
}

fn row_to_failure(row: &Row<'_>) -> rusqlite::Result<FailureRecord> {
    Ok(FailureRecord {
        signature: row.get(0)?,
        command: row.get(1)?,
        sample_output: row.get(2)?,
        count: row.get(3)?,
        first_seen: row.get(4)?,
        last_seen: row.get(5)?,
        last_session: row.get(6)?,
        resolved: row.get::<_, i64>(7)? != 0,
    })
}

impl Store {
    /// Record a failure, incrementing the count when the same signature has
    /// been seen before. Returns the updated record (including `count`).
    pub fn record_failure(
        &self,
        command: &str,
        output: &str,
        session_id: Option<&str>,
    ) -> Result<FailureRecord> {
        let command = command.trim();
        if command.is_empty() {
            return Err(KernelError::InvalidInput(
                "failure command must not be empty".into(),
            ));
        }
        let signature = failure_signature(command, output);
        let now = now_rfc3339();
        let sample: String = output.chars().take(1000).collect();
        self.conn
            .execute(
                "INSERT INTO failures (signature, command, sample_output, count, first_seen, last_seen, last_session, resolved)
                 VALUES (?1, ?2, ?3, 1, ?4, ?4, ?5, 0)
                 ON CONFLICT(signature) DO UPDATE SET
                    count = failures.count + 1,
                    sample_output = excluded.sample_output,
                    last_seen = excluded.last_seen,
                    last_session = COALESCE(excluded.last_session, failures.last_session),
                    resolved = 0",
                params![signature, command, sample, now, session_id],
            )
            .map_err(map_sqlite)?;
        self.get_failure(&signature)?
            .ok_or_else(|| KernelError::Storage("recorded failure disappeared".into()))
    }

    pub fn get_failure(&self, signature: &str) -> Result<Option<FailureRecord>> {
        self.conn
            .query_row(
                &format!("SELECT {FAILURE_COLUMNS} FROM failures WHERE signature = ?1"),
                [signature],
                row_to_failure,
            )
            .optional()
            .map_err(map_sqlite)
    }

    pub fn list_failures(
        &self,
        include_resolved: bool,
        limit: usize,
    ) -> Result<Vec<FailureRecord>> {
        let sql = if include_resolved {
            format!(
                "SELECT {FAILURE_COLUMNS} FROM failures ORDER BY count DESC, last_seen DESC LIMIT ?1"
            )
        } else {
            format!(
                "SELECT {FAILURE_COLUMNS} FROM failures WHERE resolved = 0 ORDER BY count DESC, last_seen DESC LIMIT ?1"
            )
        };
        let mut stmt = self.conn.prepare(&sql).map_err(map_sqlite)?;
        let rows = stmt
            .query_map([limit as i64], row_to_failure)
            .map_err(map_sqlite)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(map_sqlite)?);
        }
        Ok(out)
    }

    pub fn resolve_failure(&self, signature: &str) -> Result<bool> {
        let changed = self
            .conn
            .execute(
                "UPDATE failures SET resolved = 1 WHERE signature = ?1 AND resolved = 0",
                [signature],
            )
            .map_err(map_sqlite)?;
        if changed == 0 && self.get_failure(signature)?.is_none() {
            return Err(KernelError::NotFound(format!(
                "failure signature `{signature}`"
            )));
        }
        Ok(changed > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::mem;

    #[test]
    fn normalization_ignores_digits_and_whitespace() {
        assert_eq!(
            normalize_command("  cargo   test   -p x "),
            "cargo test -p x"
        );
        assert_eq!(
            normalize_output("error at line 42\n  test failed: expected 3 got 42\n"),
            "test failed: expected # got #"
        );
        assert_eq!(
            failure_signature("cargo test", "failed at 42"),
            failure_signature("cargo   test", "failed at 99")
        );
        assert_ne!(
            failure_signature("cargo test", "failed A"),
            failure_signature("cargo test", "failed B")
        );
    }

    #[test]
    fn repeated_failures_increment_count() {
        let store = mem();
        let first = store
            .record_failure(
                "cargo test",
                "error: assertion failed at line 10",
                Some("ses_a"),
            )
            .unwrap();
        assert_eq!(first.count, 1);
        let second = store
            .record_failure(
                "cargo test",
                "error: assertion failed at line 22",
                Some("ses_b"),
            )
            .unwrap();
        assert_eq!(second.count, 2);
        assert_eq!(second.signature, first.signature);
        assert_eq!(second.last_session.as_deref(), Some("ses_b"));
        assert_eq!(store.list_failures(false, 10).unwrap().len(), 1);

        assert!(store.resolve_failure(&first.signature).unwrap());
        assert!(store.list_failures(false, 10).unwrap().is_empty());
        assert_eq!(store.list_failures(true, 10).unwrap().len(), 1);

        // Recording again reopens the failure.
        let reopened = store
            .record_failure("cargo test", "error: assertion failed at line 30", None)
            .unwrap();
        assert_eq!(reopened.count, 3);
        assert!(!reopened.resolved);
    }
}
