use rusqlite::{params, OptionalExtension, Row};

use kern_core::ids::now_rfc3339;
use kern_core::models::{CheckRun, CheckStatus, NewCheckRun};
use kern_core::{KernError, Result};

use crate::{map_sqlite, parse_enum, Store};

const CHECK_RUN_COLUMNS: &str = "id, ts, gate, command, status, exit_code, duration_ms, output_digest, output_summary, task_id, session_id";

fn row_to_check_run(row: &Row<'_>) -> rusqlite::Result<CheckRun> {
    Ok(CheckRun {
        id: row.get(0)?,
        ts: row.get(1)?,
        gate: row.get(2)?,
        command: row.get(3)?,
        status: parse_enum(row.get::<_, String>(4)?, "check status")?,
        exit_code: row.get(5)?,
        duration_ms: row.get(6)?,
        output_digest: row.get(7)?,
        output_summary: row.get(8)?,
        task_id: row.get(9)?,
        session_id: row.get(10)?,
    })
}

impl Store {
    /// Record one local quality-gate execution as durable evidence.
    pub fn record_check_run(&self, input: &NewCheckRun) -> Result<CheckRun> {
        let gate = input.gate.trim();
        if gate.is_empty() {
            return Err(KernError::InvalidInput(
                "check run gate must not be empty".into(),
            ));
        }
        if input.command.trim().is_empty() {
            return Err(KernError::InvalidInput(
                "check run command must not be empty".into(),
            ));
        }
        if input.duration_ms < 0 {
            return Err(KernError::InvalidInput(
                "check run duration must not be negative".into(),
            ));
        }
        let ts = now_rfc3339();
        self.conn
            .execute(
                "INSERT INTO check_runs
                 (ts, gate, command, status, exit_code, duration_ms, output_digest, output_summary, task_id, session_id)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                params![
                    ts,
                    gate,
                    input.command.trim(),
                    input.status.as_str(),
                    input.exit_code,
                    input.duration_ms,
                    input.output_digest,
                    input.output_summary,
                    input.task_id,
                    input.session_id,
                ],
            )
            .map_err(map_sqlite)?;
        let id = self.conn.last_insert_rowid();
        self.conn
            .query_row(
                &format!("SELECT {CHECK_RUN_COLUMNS} FROM check_runs WHERE id = ?1"),
                [id],
                row_to_check_run,
            )
            .map_err(map_sqlite)
    }

    /// List recorded check runs newest first, optionally filtered by gate
    /// and/or task.
    pub fn list_check_runs(
        &self,
        gate: Option<&str>,
        task_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<CheckRun>> {
        let mut sql = format!("SELECT {CHECK_RUN_COLUMNS} FROM check_runs WHERE 1=1");
        let mut values: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(gate) = gate.map(str::trim).filter(|value| !value.is_empty()) {
            values.push(gate.to_string().into());
            sql.push_str(&format!(" AND gate = ?{}", values.len()));
        }
        if let Some(task_id) = task_id.map(str::trim).filter(|value| !value.is_empty()) {
            values.push(task_id.to_string().into());
            sql.push_str(&format!(" AND task_id = ?{}", values.len()));
        }
        values.push((limit as i64).into());
        sql.push_str(&format!(" ORDER BY id DESC LIMIT ?{}", values.len()));
        let mut stmt = self.conn.prepare(&sql).map_err(map_sqlite)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(values), row_to_check_run)
            .map_err(map_sqlite)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(map_sqlite)?);
        }
        Ok(out)
    }

    /// Latest recorded run for a task and gate, used by the optional
    /// task-completion quality gate.
    pub fn latest_check_run_for_task(&self, task_id: &str, gate: &str) -> Result<Option<CheckRun>> {
        self.conn
            .query_row(
                &format!(
                    "SELECT {CHECK_RUN_COLUMNS} FROM check_runs
                     WHERE task_id = ?1 AND gate = ?2
                     ORDER BY id DESC LIMIT 1"
                ),
                params![task_id, gate],
                row_to_check_run,
            )
            .optional()
            .map_err(map_sqlite)
    }
}

/// Whether a recorded run is acceptable evidence for a task's last update.
pub fn check_run_is_current_passing(run: &CheckRun, task_updated_at: &str) -> bool {
    run.status == CheckStatus::Passed && run.ts.as_str() >= task_updated_at
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::mem;

    fn run(gate: &str, task: Option<&str>, status: CheckStatus) -> NewCheckRun {
        NewCheckRun {
            gate: gate.into(),
            command: "cargo test".into(),
            status,
            exit_code: if status == CheckStatus::Passed {
                Some(0)
            } else {
                Some(1)
            },
            duration_ms: 12,
            output_digest: Some("abc".into()),
            output_summary: Some("ok".into()),
            task_id: task.map(str::to_string),
            session_id: None,
        }
    }

    #[test]
    fn records_lists_and_finds_latest_task_check() {
        let store = mem();
        let first = store
            .record_check_run(&run("fmt", None, CheckStatus::Failed))
            .unwrap();
        let second = store
            .record_check_run(&run("test", Some("task_a"), CheckStatus::Passed))
            .unwrap();
        assert_eq!(first.status, CheckStatus::Failed);
        assert_eq!(second.task_id.as_deref(), Some("task_a"));

        let all = store.list_check_runs(None, None, 10).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].id, second.id, "newest first");
        let task_runs = store.list_check_runs(None, Some("task_a"), 10).unwrap();
        assert_eq!(task_runs.len(), 1);
        let latest = store
            .latest_check_run_for_task("task_a", "test")
            .unwrap()
            .unwrap();
        assert_eq!(latest.id, second.id);
        assert!(store
            .latest_check_run_for_task("task_a", "fmt")
            .unwrap()
            .is_none());
        assert!(check_run_is_current_passing(
            &latest,
            "2000-01-01T00:00:00Z"
        ));
        assert!(!check_run_is_current_passing(
            &latest,
            "2999-01-01T00:00:00Z"
        ));
    }

    #[test]
    fn invalid_check_runs_are_rejected() {
        let store = mem();
        let mut bad = run(" ", None, CheckStatus::Passed);
        assert!(store.record_check_run(&bad).is_err());
        bad.gate = "fmt".into();
        bad.command = " ".into();
        assert!(store.record_check_run(&bad).is_err());
        bad.command = "cargo test".into();
        bad.duration_ms = -1;
        assert!(store.record_check_run(&bad).is_err());
    }
}
