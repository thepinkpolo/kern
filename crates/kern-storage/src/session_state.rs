use std::collections::HashSet;

use rusqlite::{params, OptionalExtension};
use serde_json::Value;

use kern_core::ids::now_rfc3339;
use kern_core::Result;

use crate::{map_sqlite, Store};

impl Store {
    /// Keys already injected into this session's context.
    pub fn injected_keys(&self, session_id: &str) -> Result<HashSet<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT item_key FROM session_injections WHERE session_id = ?1")
            .map_err(map_sqlite)?;
        let rows = stmt
            .query_map([session_id], |row| row.get(0))
            .map_err(map_sqlite)?;
        rows.collect::<rusqlite::Result<HashSet<_>>>()
            .map_err(map_sqlite)
    }

    pub fn mark_injected(&self, session_id: &str, keys: &[String]) -> Result<()> {
        for key in keys {
            self.conn
                .execute(
                    "INSERT OR IGNORE INTO session_injections (session_id, item_key) VALUES (?1,?2)",
                    params![session_id, key],
                )
                .map_err(map_sqlite)?;
        }
        Ok(())
    }

    /// Forget injected keys after the harness dropped them (clear/compact).
    pub fn clear_injected(&self, session_id: &str) -> Result<()> {
        self.conn
            .execute(
                "DELETE FROM session_injections WHERE session_id = ?1",
                [session_id],
            )
            .map_err(map_sqlite)?;
        Ok(())
    }

    /// JSON state kept by a harness adapter for one session.
    pub fn get_session_state(&self, session_id: &str) -> Result<Option<Value>> {
        let text: Option<String> = self
            .conn
            .query_row(
                "SELECT state FROM session_state WHERE session_id = ?1",
                [session_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(map_sqlite)?;
        Ok(match text {
            Some(text) => Some(serde_json::from_str(&text)?),
            None => None,
        })
    }

    pub fn set_session_state(&self, session_id: &str, state: &Value) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO session_state (session_id, state, updated_at) VALUES (?1,?2,?3)
                 ON CONFLICT(session_id) DO UPDATE SET
                    state = excluded.state, updated_at = excluded.updated_at",
                params![session_id, serde_json::to_string(state)?, now_rfc3339()],
            )
            .map_err(map_sqlite)?;
        Ok(())
    }

    /// `(session_id, state, updated_at)` rows, most recent first.
    pub fn recent_session_states(&self, limit: usize) -> Result<Vec<(String, Value, String)>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT session_id, state, updated_at FROM session_state
                 ORDER BY updated_at DESC, rowid DESC LIMIT ?1",
            )
            .map_err(map_sqlite)?;
        let rows = stmt
            .query_map([limit as i64], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(map_sqlite)?;
        let mut out = Vec::new();
        for row in rows {
            let (id, state, ts) = row.map_err(map_sqlite)?;
            out.push((id, serde_json::from_str(&state)?, ts));
        }
        Ok(out)
    }

    pub(crate) fn prune_orphan_session_state(&self) -> Result<()> {
        self.conn
            .execute_batch(
                "DELETE FROM session_injections WHERE session_id NOT IN (SELECT id FROM sessions);
                 DELETE FROM session_state WHERE session_id NOT IN (SELECT id FROM sessions);",
            )
            .map_err(map_sqlite)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn injections_and_state_are_scoped_and_pruned() {
        let store = Store::open_in_memory().unwrap();
        store
            .mark_injected("a", &["k1".into(), "k2".into(), "k1".into()])
            .unwrap();
        store.mark_injected("b", &["k1".into()]).unwrap();
        assert_eq!(store.injected_keys("a").unwrap().len(), 2);
        store.clear_injected("a").unwrap();
        assert!(store.injected_keys("a").unwrap().is_empty());
        assert_eq!(store.injected_keys("b").unwrap().len(), 1);

        store.set_session_state("a", &json!({"n": 1})).unwrap();
        store.set_session_state("a", &json!({"n": 2})).unwrap();
        assert_eq!(store.get_session_state("a").unwrap().unwrap()["n"], 2);
        assert_eq!(store.recent_session_states(5).unwrap().len(), 1);

        store.prune_orphan_session_state().unwrap();
        assert!(store.get_session_state("a").unwrap().is_none());
        assert!(store.injected_keys("b").unwrap().is_empty());
    }
}
