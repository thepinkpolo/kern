use rusqlite::params;
use serde::{Deserialize, Serialize};

use kern_core::Result;

use crate::{map_sqlite, Store};

/// A named source definition used to point agents at `path:line`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Symbol {
    pub path: String,
    pub name: String,
    /// `function`, `type`, `module`, `constant`, `heading`, ...
    pub kind: String,
    /// 1-based line of the definition.
    pub line: i64,
    /// Lowercase space-separated search terms derived from name and path.
    pub terms: String,
}

impl Store {
    /// Replace every symbol recorded for `path`. An empty slice removes them.
    pub fn replace_symbols(&self, path: &str, symbols: &[Symbol]) -> Result<()> {
        self.conn
            .prepare_cached("DELETE FROM symbols WHERE path = ?1")
            .map_err(map_sqlite)?
            .execute([path])
            .map_err(map_sqlite)?;
        let mut stmt = self
            .conn
            .prepare_cached(
                "INSERT INTO symbols (path, name, kind, line, terms) VALUES (?1,?2,?3,?4,?5)",
            )
            .map_err(map_sqlite)?;
        for symbol in symbols {
            stmt.execute(params![
                path,
                symbol.name,
                symbol.kind,
                symbol.line,
                symbol.terms
            ])
            .map_err(map_sqlite)?;
        }
        Ok(())
    }

    pub fn list_symbols(&self) -> Result<Vec<Symbol>> {
        let mut stmt = self
            .conn
            .prepare("SELECT path, name, kind, line, terms FROM symbols ORDER BY path, line, id")
            .map_err(map_sqlite)?;
        let rows = stmt
            .query_map([], |row| {
                Ok(Symbol {
                    path: row.get(0)?,
                    name: row.get(1)?,
                    kind: row.get(2)?,
                    line: row.get(3)?,
                    terms: row.get(4)?,
                })
            })
            .map_err(map_sqlite)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(map_sqlite)
    }

    pub fn count_symbols(&self) -> Result<i64> {
        self.conn
            .query_row("SELECT COUNT(*) FROM symbols", [], |row| row.get(0))
            .map_err(map_sqlite)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbols_are_replaced_per_path() {
        let store = Store::open_in_memory().unwrap();
        let symbol = |path: &str, name: &str| Symbol {
            path: path.into(),
            name: name.into(),
            kind: "function".into(),
            line: 1,
            terms: name.into(),
        };
        store
            .replace_symbols("a.rs", &[symbol("a.rs", "one"), symbol("a.rs", "two")])
            .unwrap();
        store
            .replace_symbols("b.rs", &[symbol("b.rs", "three")])
            .unwrap();
        store
            .replace_symbols("a.rs", &[symbol("a.rs", "four")])
            .unwrap();
        let names: Vec<_> = store
            .list_symbols()
            .unwrap()
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert_eq!(names, ["four", "three"]);
        store.replace_symbols("a.rs", &[]).unwrap();
        assert_eq!(store.count_symbols().unwrap(), 1);
    }
}
