use std::collections::HashSet;

use rusqlite::{params, OptionalExtension, Row};

use kernel_core::ids::now_rfc3339;
use kernel_core::models::{FileToIndex, IndexedFile};
use kernel_core::Result;

use crate::{map_sqlite, Store};

const FILE_COLUMNS: &str =
    "path, sha256, size, mtime_ms, language, category, line_count, summary, last_indexed_at";

fn row_to_file(row: &Row<'_>) -> rusqlite::Result<IndexedFile> {
    Ok(IndexedFile {
        path: row.get(0)?,
        sha256: row.get(1)?,
        size: row.get(2)?,
        mtime_ms: row.get(3)?,
        language: row.get(4)?,
        category: row.get(5)?,
        line_count: row.get(6)?,
        summary: row.get(7)?,
        last_indexed_at: row.get(8)?,
    })
}

impl Store {
    /// Insert or update an indexed file record.
    pub fn upsert_indexed_file(&self, file: &FileToIndex) -> Result<IndexedFile> {
        let now = now_rfc3339();
        self.conn
            .execute(
                "INSERT INTO indexed_files (path, sha256, size, mtime_ms, language, category, line_count, summary, last_indexed_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)
                 ON CONFLICT(path) DO UPDATE SET
                    sha256 = excluded.sha256,
                    size = excluded.size,
                    mtime_ms = excluded.mtime_ms,
                    language = excluded.language,
                    category = excluded.category,
                    line_count = excluded.line_count,
                    summary = excluded.summary,
                    last_indexed_at = excluded.last_indexed_at",
                params![
                    file.path,
                    file.sha256,
                    file.size,
                    file.mtime_ms,
                    file.language,
                    file.category,
                    file.line_count,
                    file.summary,
                    now,
                ],
            )
            .map_err(map_sqlite)?;
        Ok(IndexedFile {
            path: file.path.clone(),
            sha256: file.sha256.clone(),
            size: file.size,
            mtime_ms: file.mtime_ms,
            language: file.language.clone(),
            category: file.category.clone(),
            line_count: file.line_count,
            summary: file.summary.clone(),
            last_indexed_at: now,
        })
    }

    pub fn get_indexed_file(&self, path: &str) -> Result<Option<IndexedFile>> {
        self.conn
            .query_row(
                &format!("SELECT {FILE_COLUMNS} FROM indexed_files WHERE path = ?1"),
                [path],
                row_to_file,
            )
            .optional()
            .map_err(map_sqlite)
    }

    pub fn list_indexed_files(&self) -> Result<Vec<IndexedFile>> {
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT {FILE_COLUMNS} FROM indexed_files ORDER BY path ASC"
            ))
            .map_err(map_sqlite)?;
        let rows = stmt
            .query_map([], row_to_file)
            .map_err(map_sqlite)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(map_sqlite)?);
        }
        Ok(out)
    }

    pub fn count_indexed_files(&self) -> Result<i64> {
        self.conn
            .query_row("SELECT COUNT(*) FROM indexed_files", [], |row| row.get(0))
            .map_err(map_sqlite)
    }

    pub fn delete_indexed_file(&self, path: &str) -> Result<bool> {
        let changed = self
            .conn
            .execute("DELETE FROM indexed_files WHERE path = ?1", [path])
            .map_err(map_sqlite)?;
        Ok(changed > 0)
    }

    /// Delete indexed file records whose path is not in `keep`.
    pub fn prune_indexed_files(&mut self, keep: &HashSet<String>) -> Result<Vec<String>> {
        let existing: Vec<String> = {
            let mut stmt = self
                .conn
                .prepare("SELECT path FROM indexed_files")
                .map_err(map_sqlite)?;
            let rows = stmt
                .query_map([], |row| row.get(0))
                .map_err(map_sqlite)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row.map_err(map_sqlite)?);
            }
            out
        };
        let stale: Vec<String> = existing
            .into_iter()
            .filter(|path| !keep.contains(path))
            .collect();
        if stale.is_empty() {
            return Ok(stale);
        }
        let tx = self.conn.transaction().map_err(map_sqlite)?;
        for path in &stale {
            tx.execute("DELETE FROM indexed_files WHERE path = ?1", [path])
                .map_err(map_sqlite)?;
        }
        tx.commit().map_err(map_sqlite)?;
        Ok(stale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::mem;

    fn file(path: &str, hash: &str) -> FileToIndex {
        FileToIndex {
            path: path.into(),
            sha256: hash.into(),
            size: 10,
            mtime_ms: Some(1),
            language: Some("rust".into()),
            category: "source".into(),
            line_count: 1,
            summary: None,
        }
    }

    #[test]
    fn upsert_and_prune() {
        let mut store = mem();
        store.upsert_indexed_file(&file("a.rs", "h1")).unwrap();
        let updated = store.upsert_indexed_file(&file("a.rs", "h2")).unwrap();
        assert_eq!(updated.sha256, "h2");
        assert_eq!(store.count_indexed_files().unwrap(), 1);
        store.upsert_indexed_file(&file("b.rs", "h3")).unwrap();

        let mut keep = HashSet::new();
        keep.insert("a.rs".to_string());
        let removed = store.prune_indexed_files(&keep).unwrap();
        assert_eq!(removed, vec!["b.rs".to_string()]);
        assert_eq!(store.count_indexed_files().unwrap(), 1);
    }
}
