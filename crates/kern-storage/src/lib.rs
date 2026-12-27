//! Authoritative local storage for Kern projects.
//!
//! One SQLite database per project (`.kern/state/kern.db`) in WAL mode,
//! with FTS5 full-text search over project knowledge. Operational data never
//! leaves this file unless explicitly exported or queried.

mod audit;
mod checks;
mod coordination;
mod failures;
mod files;
mod knowledge;
mod schema;
mod session_state;
mod sessions;
mod symbols;
mod usage;

pub use audit::AuditFilter;
pub use checks::check_run_is_current_passing;
pub use coordination::TaskFilter;
pub use failures::{failure_signature, normalize_command, normalize_output};
pub use knowledge::{KnowledgeCounts, KnowledgeFilter};
pub use schema::SCHEMA_VERSION;
pub use symbols::Symbol;

use rusqlite::{Connection, OpenFlags, OptionalExtension};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use kern_core::{KernError, Result};

/// Handle to a project's SQLite database.
pub struct Store {
    conn: Connection,
    path: Option<PathBuf>,
    busy_timeout: Duration,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store").field("path", &self.path).finish()
    }
}

impl Store {
    /// Open (creating if needed) the database at `path` and run migrations.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path).map_err(map_sqlite)?;
        let store = Self {
            conn,
            path: Some(path.to_path_buf()),
            busy_timeout: Duration::from_millis(5000),
        };
        store.configure()?;
        store.migrate()?;
        Ok(store)
    }

    /// Open a private in-memory database (used in tests and ephemeral runs).
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory().map_err(map_sqlite)?;
        let store = Self {
            conn,
            path: None,
            busy_timeout: Duration::from_millis(5000),
        };
        store.configure()?;
        store.migrate()?;
        Ok(store)
    }

    /// Open an existing database strictly read-only, without running
    /// migrations or writing pragmas. Used by read-only diagnostics.
    pub fn open_read_only(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if !path.is_file() {
            return Err(KernError::NotFound(format!(
                "database file {}",
                path.display()
            )));
        }
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(map_sqlite)?;
        conn.busy_timeout(Duration::from_millis(2000))
            .map_err(map_sqlite)?;
        conn.pragma_update(None, "query_only", "ON")
            .map_err(map_sqlite)?;
        Ok(Self {
            conn,
            path: Some(path.to_path_buf()),
            busy_timeout: Duration::from_millis(2000),
        })
    }

    /// Database schema version stored in `PRAGMA user_version`.
    pub fn schema_version(&self) -> Result<i64> {
        self.conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(map_sqlite)
    }

    /// Database file path, or `None` for in-memory stores.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Whether the FTS5 extension is available in this build.
    pub fn has_fts5(&self) -> bool {
        self.conn
            .prepare("SELECT 1 FROM knowledge_fts LIMIT 1")
            .is_ok()
    }

    /// Change how long this connection waits for a locked database.
    pub fn set_busy_timeout(&mut self, timeout: Duration) -> Result<()> {
        self.conn.busy_timeout(timeout).map_err(map_sqlite)?;
        self.busy_timeout = timeout;
        Ok(())
    }

    /// Run `operation` with a different SQLite busy timeout, restoring the
    /// previous timeout afterwards (even when `operation` fails).
    pub fn with_busy_timeout<T>(
        &mut self,
        timeout: Duration,
        operation: impl FnOnce(&mut Store) -> Result<T>,
    ) -> Result<T> {
        let previous = self.busy_timeout;
        self.conn.busy_timeout(timeout).map_err(map_sqlite)?;
        self.busy_timeout = timeout;
        let result = operation(self);
        let restored = self.conn.busy_timeout(previous).map_err(map_sqlite);
        self.busy_timeout = previous;
        match (result, restored) {
            (Ok(value), Ok(())) => Ok(value),
            (Ok(_), Err(err)) => Err(err),
            (Err(err), _) => Err(err),
        }
    }

    fn configure(&self) -> Result<()> {
        // Set the busy timeout before any locking pragma so concurrent first
        // opens wait instead of failing immediately with SQLITE_BUSY.
        self.conn
            .busy_timeout(self.busy_timeout)
            .map_err(map_sqlite)?;
        // WAL allows concurrent CLI invocations to read while one writes.
        // In-memory databases stay in `memory` journal mode; that is fine.
        let mode: String = self
            .conn
            .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
            .map_err(map_sqlite)?;
        if self.path.is_some() && !mode.eq_ignore_ascii_case("wal") {
            return Err(KernError::Storage(format!(
                "could not enable WAL journal mode (got `{mode}`)"
            )));
        }
        self.conn
            .pragma_update(None, "synchronous", "NORMAL")
            .map_err(map_sqlite)?;
        self.conn
            .pragma_update(None, "foreign_keys", "ON")
            .map_err(map_sqlite)?;
        Ok(())
    }

    /// Run `operation` inside `BEGIN IMMEDIATE` … `COMMIT`, rolling back on
    /// error. The operation must not start its own transaction.
    pub fn with_immediate_transaction<T>(
        &mut self,
        operation: impl FnOnce(&mut Store) -> Result<T>,
    ) -> Result<T> {
        self.conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(map_sqlite)?;
        match operation(self) {
            Ok(value) => {
                if let Err(err) = self.conn.execute_batch("COMMIT") {
                    let _ = self.conn.execute_batch("ROLLBACK");
                    return Err(map_sqlite(err));
                }
                Ok(value)
            }
            Err(err) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(err)
            }
        }
    }

    fn migrate(&self) -> Result<()> {
        let version: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(map_sqlite)?;
        if version > SCHEMA_VERSION {
            return Err(KernError::Storage(format!(
                "database schema version {version} is newer than this binary supports ({SCHEMA_VERSION}); upgrade Kern"
            )));
        }
        if version < 1 {
            self.conn
                .execute_batch(&format!(
                    "BEGIN IMMEDIATE;\n{}\nPRAGMA user_version = 1;\nCOMMIT;",
                    schema::SCHEMA_V1
                ))
                .map_err(map_sqlite)?;
        }
        if version < 2 {
            self.conn
                .execute_batch(&format!(
                    "BEGIN IMMEDIATE;\n{}\nPRAGMA user_version = 2;\nCOMMIT;",
                    schema::SCHEMA_V2
                ))
                .map_err(map_sqlite)?;
        }
        if version < 3 {
            self.conn
                .execute_batch(&format!(
                    "BEGIN IMMEDIATE;\n{}\nPRAGMA user_version = 3;\nCOMMIT;",
                    schema::SCHEMA_V3
                ))
                .map_err(map_sqlite)?;
        }
        if version < 4 {
            self.conn
                .execute_batch(&format!(
                    "BEGIN IMMEDIATE;\n{}\nPRAGMA user_version = 4;\nCOMMIT;",
                    schema::SCHEMA_V4
                ))
                .map_err(map_sqlite)?;
        }
        Ok(())
    }

    /// Run `PRAGMA integrity_check` and return all reported problems.
    pub fn integrity_check(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("PRAGMA integrity_check")
            .map_err(map_sqlite)?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(map_sqlite)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(map_sqlite)?);
        }
        Ok(out)
    }

    /// Read a value from the `meta` key/value table.
    pub fn get_meta(&self, key: &str) -> Result<Option<String>> {
        self.conn
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()
            .map_err(map_sqlite)
    }

    /// Set a value in the `meta` table.
    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn
            .prepare_cached(
                "INSERT INTO meta(key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            )
            .map_err(map_sqlite)?
            .execute(rusqlite::params![key, value])
            .map_err(map_sqlite)?;
        Ok(())
    }

    /// Remove a value from the `meta` table, if present.
    pub fn delete_meta(&self, key: &str) -> Result<()> {
        self.conn
            .prepare_cached("DELETE FROM meta WHERE key = ?1")
            .map_err(map_sqlite)?
            .execute([key])
            .map_err(map_sqlite)?;
        Ok(())
    }

    /// Close the handle explicitly (mostly useful for tests on Windows).
    pub fn close(self) -> Result<()> {
        self.conn.close().map_err(|(_, err)| map_sqlite(err))
    }
}

pub(crate) fn map_sqlite(err: rusqlite::Error) -> KernError {
    KernError::Storage(err.to_string())
}

pub(crate) fn parse_enum<T>(value: String, column: &str) -> std::result::Result<T, rusqlite::Error>
where
    T: std::str::FromStr<Err = KernError>,
{
    value.parse::<T>().map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("invalid {column} value `{value}`: {err}"),
            )),
        )
    })
}

pub(crate) fn parse_json(value: String) -> std::result::Result<serde_json::Value, rusqlite::Error> {
    serde_json::from_str(&value).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(err))
    })
}

pub(crate) fn parse_string_vec(value: String) -> std::result::Result<Vec<String>, rusqlite::Error> {
    serde_json::from_str(&value).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(err))
    })
}

#[cfg(test)]
mod test_support {
    use super::Store;

    /// Fresh in-memory store for storage tests.
    pub fn mem() -> Store {
        Store::open_in_memory().expect("open in-memory store")
    }
}

#[cfg(test)]
mod busy_timeout_tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn with_busy_timeout_restores_previous_value_on_success_and_error() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("busy.db");
        let mut holder = Store::open(&path).unwrap();
        let mut contender = Store::open(&path).unwrap();
        let default_timeout = contender.busy_timeout;
        assert_eq!(default_timeout, Duration::from_millis(5000));

        let err = contender
            .with_busy_timeout(Duration::from_millis(1), |_store| {
                Err::<(), _>(KernError::InvalidInput("failed".into()))
            })
            .unwrap_err();
        assert!(err.to_string().contains("failed"));
        assert_eq!(contender.busy_timeout, default_timeout);

        holder
            .with_immediate_transaction(|_| {
                let start = Instant::now();
                let result = contender.with_busy_timeout(Duration::from_millis(25), |store| {
                    store.with_immediate_transaction(|_| Ok(()))
                });
                let elapsed = start.elapsed();
                let err = result.unwrap_err();
                assert!(
                    err.to_string().to_ascii_lowercase().contains("locked"),
                    "{err}"
                );
                assert!(
                    elapsed >= Duration::from_millis(15) && elapsed < Duration::from_secs(1),
                    "busy timeout should be about 25ms, took {elapsed:?}"
                );
                assert_eq!(contender.busy_timeout, default_timeout);
                Ok(())
            })
            .unwrap();
        contender.close().unwrap();
        holder.close().unwrap();
    }
}

#[cfg(test)]
mod migration_tests {
    use super::*;
    use rusqlite::params;

    #[test]
    fn schema_v2_marks_legacy_derived_rows_without_touching_user_rows() {
        let tmp = tempfile::tempdir().unwrap();
        let db_path = tmp.path().join("v1.db");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(&format!(
                "BEGIN;\n{}\nPRAGMA user_version = 1;\nCOMMIT;",
                crate::schema::SCHEMA_V1
            ))
            .unwrap();
            let insert = |id: &str,
                          provenance: &str,
                          source_path: Option<&str>,
                          tags: &str,
                          owner: Option<&str>| {
                conn.execute(
                    "INSERT INTO knowledge
                     (id, kind, title, content, provenance, source, source_path, confidence, critical, tags,
                      observed_at, valid_until, created_at, updated_at, content_hash, stale, owner)
                     VALUES (?1, 'fact', 't', 'c', ?2, 's', ?3, 0.9, 0, ?4,
                             '2026-01-01T00:00:00Z', NULL, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', 'h', 0, ?5)",
                    params![id, provenance, source_path, tags, owner],
                )
                .unwrap();
            };
            insert("kn_global", "verified_fact", None, "[\"global\"]", None);
            insert("kn_file", "inferred", Some("src/lib.rs"), "[]", None);
            insert("kn_user", "user_confirmed", None, "[]", None);
            insert(
                "kn_untrusted",
                "imported_untrusted",
                Some("src/lib.rs"),
                "[]",
                None,
            );
        }
        let store = Store::open(&db_path).unwrap();
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
        assert_eq!(
            store
                .get_knowledge("kn_global")
                .unwrap()
                .unwrap()
                .owner
                .as_deref(),
            Some("kern")
        );
        assert_eq!(
            store
                .get_knowledge("kn_file")
                .unwrap()
                .unwrap()
                .owner
                .as_deref(),
            Some("kern")
        );
        assert_eq!(store.get_knowledge("kn_user").unwrap().unwrap().owner, None);
        assert_eq!(
            store.get_knowledge("kn_untrusted").unwrap().unwrap().owner,
            None
        );
        // Schema v3 table exists and accepts check-run evidence.
        store
            .record_check_run(&kern_core::models::NewCheckRun {
                gate: "smoke".into(),
                command: "echo ok".into(),
                status: kern_core::models::CheckStatus::Passed,
                exit_code: Some(0),
                duration_ms: 1,
                output_digest: None,
                output_summary: None,
                task_id: None,
                session_id: None,
            })
            .unwrap();
    }
}
