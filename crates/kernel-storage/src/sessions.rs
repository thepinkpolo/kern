use rusqlite::{params, OptionalExtension, Row};

use kernel_core::ids::{new_id, now_rfc3339};
use kernel_core::models::{NewSession, Session};
use kernel_core::{KernelError, Result};

use crate::{map_sqlite, parse_enum, parse_json, Store};

const SESSION_COLUMNS: &str =
    "id, harness, external_id, name, working_dir, worktree, status, metadata, started_at, last_seen_at, ended_at";

fn row_to_session(row: &Row<'_>) -> rusqlite::Result<Session> {
    let metadata: String = row.get(7)?;
    Ok(Session {
        id: row.get(0)?,
        harness: row.get(1)?,
        external_id: row.get(2)?,
        name: row.get(3)?,
        working_dir: row.get(4)?,
        worktree: row.get(5)?,
        status: parse_enum(row.get::<_, String>(6)?, "session status")?,
        metadata: parse_json(metadata)?,
        started_at: row.get(8)?,
        last_seen_at: row.get(9)?,
        ended_at: row.get(10)?,
    })
}

impl Store {
    /// Register an agent session. When `external_id` matches an existing
    /// session for the same harness, that session is resumed and touched.
    pub fn register_session(&self, input: &NewSession) -> Result<Session> {
        let harness = input.harness.trim();
        if harness.is_empty() {
            return Err(KernelError::InvalidInput(
                "session harness must not be empty".into(),
            ));
        }
        let now = now_rfc3339();
        if let Some(external_id) = input
            .external_id
            .as_deref()
            .filter(|v| !v.trim().is_empty())
        {
            if let Some(existing) = self.find_session_by_external(harness, external_id)? {
                self.conn
                    .execute(
                        "UPDATE sessions SET status = 'active', ended_at = NULL, last_seen_at = ?2,
                            name = COALESCE(?3, name),
                            working_dir = COALESCE(?4, working_dir),
                            worktree = COALESCE(?5, worktree),
                            metadata = CASE WHEN ?6 = '{}' THEN metadata ELSE ?6 END
                         WHERE id = ?1",
                        params![
                            existing.id,
                            now,
                            input.name,
                            input.working_dir,
                            input.worktree,
                            serde_json::to_string(&input.metadata)?,
                        ],
                    )
                    .map_err(map_sqlite)?;
                return self
                    .get_session(&existing.id)?
                    .ok_or_else(|| KernelError::Storage("resumed session disappeared".into()));
            }
        }
        let id = new_id("ses");
        let metadata = serde_json::to_string(&input.metadata)?;
        self.conn
            .execute(
                "INSERT INTO sessions (id, harness, external_id, name, working_dir, worktree, status, metadata, started_at, last_seen_at, ended_at)
                 VALUES (?1,?2,?3,?4,?5,?6,'active',?7,?8,?8,NULL)",
                params![
                    id,
                    harness,
                    input.external_id.as_deref().map(str::trim).filter(|v| !v.is_empty()),
                    input.name,
                    input.working_dir,
                    input.worktree,
                    metadata,
                    now,
                ],
            )
            .map_err(map_sqlite)?;
        self.get_session(&id)?
            .ok_or_else(|| KernelError::Storage("inserted session disappeared".into()))
    }

    pub fn get_session(&self, id: &str) -> Result<Option<Session>> {
        self.conn
            .query_row(
                &format!("SELECT {SESSION_COLUMNS} FROM sessions WHERE id = ?1"),
                [id],
                row_to_session,
            )
            .optional()
            .map_err(map_sqlite)
    }

    pub fn find_session_by_external(
        &self,
        harness: &str,
        external_id: &str,
    ) -> Result<Option<Session>> {
        self.conn
            .query_row(
                &format!(
                    "SELECT {SESSION_COLUMNS} FROM sessions
                     WHERE harness = ?1 AND external_id = ?2
                     ORDER BY last_seen_at DESC LIMIT 1"
                ),
                params![harness, external_id],
                row_to_session,
            )
            .optional()
            .map_err(map_sqlite)
    }

    /// Update the heartbeat timestamp of an active session.
    pub fn touch_session(&self, id: &str) -> Result<bool> {
        let changed = self
            .conn
            .execute(
                "UPDATE sessions SET last_seen_at = ?2 WHERE id = ?1 AND status = 'active'",
                params![id, now_rfc3339()],
            )
            .map_err(map_sqlite)?;
        Ok(changed > 0)
    }

    /// Set a custom last-seen timestamp (used for stale-session detection).
    pub fn set_session_last_seen(&self, id: &str, ts: &str) -> Result<bool> {
        let changed = self
            .conn
            .execute(
                "UPDATE sessions SET last_seen_at = ?2 WHERE id = ?1",
                params![id, ts],
            )
            .map_err(map_sqlite)?;
        Ok(changed > 0)
    }

    pub fn end_session(&self, id: &str) -> Result<bool> {
        let now = now_rfc3339();
        let changed = self
            .conn
            .execute(
                "UPDATE sessions SET status = 'ended', ended_at = ?2, last_seen_at = ?2
                 WHERE id = ?1 AND status = 'active'",
                params![id, now],
            )
            .map_err(map_sqlite)?;
        Ok(changed > 0)
    }

    pub fn list_sessions(&self, active_only: bool, limit: usize) -> Result<Vec<Session>> {
        let sql = if active_only {
            format!(
                "SELECT {SESSION_COLUMNS} FROM sessions WHERE status = 'active'
                 ORDER BY last_seen_at DESC LIMIT ?1"
            )
        } else {
            format!("SELECT {SESSION_COLUMNS} FROM sessions ORDER BY last_seen_at DESC LIMIT ?1")
        };
        let mut stmt = self.conn.prepare(&sql).map_err(map_sqlite)?;
        let rows = stmt
            .query_map([limit as i64], row_to_session)
            .map_err(map_sqlite)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(map_sqlite)?);
        }
        Ok(out)
    }

    /// Active sessions whose last heartbeat is older than `cutoff_ts`.
    pub fn stale_sessions(&self, cutoff_ts: &str) -> Result<Vec<Session>> {
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT {SESSION_COLUMNS} FROM sessions
                 WHERE status = 'active' AND last_seen_at < ?1
                 ORDER BY last_seen_at ASC"
            ))
            .map_err(map_sqlite)?;
        let rows = stmt
            .query_map([cutoff_ts], row_to_session)
            .map_err(map_sqlite)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(map_sqlite)?);
        }
        Ok(out)
    }

    /// Delete ended sessions last seen before `cutoff_ts`.
    pub fn prune_ended_sessions(&self, cutoff_ts: &str) -> Result<usize> {
        let changed = self
            .conn
            .execute(
                "DELETE FROM sessions WHERE status = 'ended' AND last_seen_at < ?1",
                [cutoff_ts],
            )
            .map_err(map_sqlite)?;
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::mem;
    use kernel_core::models::SessionStatus;

    #[test]
    fn register_resume_and_end() {
        let store = mem();
        let mut input = NewSession::new("claude-code");
        input.external_id = Some("abc".into());
        input.name = Some("first".into());
        let first = store.register_session(&input).unwrap();
        assert_eq!(first.status, SessionStatus::Active);

        let mut again = NewSession::new("claude-code");
        again.external_id = Some("abc".into());
        let resumed = store.register_session(&again).unwrap();
        assert_eq!(resumed.id, first.id);
        assert_eq!(resumed.name.as_deref(), Some("first"));

        assert!(store.end_session(&first.id).unwrap());
        assert!(!store.end_session(&first.id).unwrap());
        assert!(store.list_sessions(true, 10).unwrap().is_empty());
        assert_eq!(store.list_sessions(false, 10).unwrap().len(), 1);
    }

    #[test]
    fn stale_detection_and_prune() {
        let store = mem();
        let session = store.register_session(&NewSession::new("codex")).unwrap();
        store
            .set_session_last_seen(&session.id, "2020-01-01T00:00:00Z")
            .unwrap();
        let stale = store.stale_sessions("2020-01-02T00:00:00Z").unwrap();
        assert_eq!(stale.len(), 1);
        // Active sessions are never pruned.
        assert_eq!(
            store.prune_ended_sessions("2030-01-01T00:00:00Z").unwrap(),
            0
        );
        store.end_session(&session.id).unwrap();
        assert_eq!(
            store.prune_ended_sessions("2030-01-01T00:00:00Z").unwrap(),
            1
        );
    }
}
