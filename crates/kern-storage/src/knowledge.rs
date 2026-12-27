use std::collections::BTreeMap;

use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use kern_core::ids::{new_id, now_rfc3339, sha256_hex};
use kern_core::models::{KnowledgeEntry, NewKnowledge};
use kern_core::provenance::{KnowledgeKind, Provenance};
use kern_core::{KernError, Result};

use crate::{map_sqlite, parse_enum, parse_string_vec, Store};

const KNOWLEDGE_COLUMNS: &str = "id, kind, title, content, provenance, source, source_path, confidence, critical, tags, observed_at, valid_until, created_at, updated_at, content_hash, stale, owner";

/// Filter accepted by [`Store::list_knowledge`].
#[derive(Debug, Clone, Default)]
pub struct KnowledgeFilter {
    pub kind: Option<KnowledgeKind>,
    pub provenance: Option<Provenance>,
    /// Include entries marked stale. Defaults to `true` for management views.
    pub include_stale: bool,
    pub critical_only: bool,
    pub source_path: Option<String>,
    pub owner: Option<String>,
    pub tag: Option<String>,
    pub limit: Option<usize>,
}

impl KnowledgeFilter {
    pub fn fresh() -> Self {
        Self {
            include_stale: false,
            ..Self::default()
        }
    }

    pub fn for_kind(kind: KnowledgeKind) -> Self {
        Self {
            kind: Some(kind),
            include_stale: true,
            ..Self::default()
        }
    }
}

/// Aggregate knowledge counts used by `kern status` and exports.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct KnowledgeCounts {
    pub total: i64,
    pub stale: i64,
    pub critical: i64,
    pub by_kind: BTreeMap<String, i64>,
    pub by_provenance: BTreeMap<String, i64>,
}

fn row_to_entry(row: &Row<'_>) -> rusqlite::Result<KnowledgeEntry> {
    let tags: String = row.get(9)?;
    Ok(KnowledgeEntry {
        id: row.get(0)?,
        kind: parse_enum(row.get::<_, String>(1)?, "kind")?,
        title: row.get(2)?,
        content: row.get(3)?,
        provenance: parse_enum(row.get::<_, String>(4)?, "provenance")?,
        source: row.get(5)?,
        source_path: row.get(6)?,
        confidence: row.get(7)?,
        critical: row.get::<_, i64>(8)? != 0,
        tags: parse_string_vec(tags)?,
        observed_at: row.get(10)?,
        valid_until: row.get(11)?,
        created_at: row.get(12)?,
        updated_at: row.get(13)?,
        content_hash: row.get(14)?,
        stale: row.get::<_, i64>(15)? != 0,
        owner: row.get(16)?,
    })
}

fn content_hash(title: &str, content: &str) -> String {
    sha256_hex(format!("{title}\n{content}"))
}

fn validate_entry_fields(
    title: &str,
    content: &str,
    provenance: Provenance,
    critical: bool,
    confidence: f64,
) -> Result<()> {
    if title.trim().is_empty() {
        return Err(KernError::InvalidInput(
            "knowledge title must not be empty".into(),
        ));
    }
    if content.trim().is_empty() {
        return Err(KernError::InvalidInput(
            "knowledge content must not be empty".into(),
        ));
    }
    if !confidence.is_finite() || !(0.0..=1.0).contains(&confidence) {
        return Err(KernError::InvalidInput(format!(
            "confidence must be between 0 and 1, got {confidence}"
        )));
    }
    if critical
        && !matches!(
            provenance,
            Provenance::VerifiedFact | Provenance::UserConfirmed
        )
    {
        return Err(KernError::InvalidInput(format!(
            "only verified facts or user-confirmed knowledge may be critical (got provenance `{provenance}`)"
        )));
    }
    Ok(())
}

/// Escape user input into a safe FTS5 MATCH expression composed of quoted,
/// prefix-matched tokens joined by `operator` ("AND" or "OR").
fn fts_query(input: &str, operator: &str) -> Option<String> {
    let tokens: Vec<String> = input
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|token| !token.is_empty())
        .map(|token| format!("\"{}\"*", token.replace('"', "\"\"")))
        .collect();
    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(&format!(" {operator} ")))
    }
}

impl Store {
    /// Insert a knowledge entry, filling id, timestamps and content hash.
    pub fn insert_knowledge(&self, input: &NewKnowledge) -> Result<KnowledgeEntry> {
        let confidence = input
            .confidence
            .unwrap_or_else(|| input.provenance.default_confidence());
        let confidence = if input.provenance == Provenance::ImportedUntrusted {
            confidence.min(0.5)
        } else if input.provenance == Provenance::Inferred {
            confidence.min(0.9)
        } else {
            confidence
        };
        validate_entry_fields(
            &input.title,
            &input.content,
            input.provenance,
            input.critical,
            confidence,
        )?;
        let now = now_rfc3339();
        let observed_at = input.observed_at.clone().unwrap_or_else(|| now.clone());
        let id = new_id("kn");
        let hash = content_hash(&input.title, &input.content);
        let tags = serde_json::to_string(&input.tags)?;

        self.conn
            .prepare_cached(&format!(
                "INSERT INTO knowledge ({KNOWLEDGE_COLUMNS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)"
            ))
            .map_err(map_sqlite)?
            .execute(params![
                id,
                input.kind.as_str(),
                input.title,
                input.content,
                input.provenance.as_str(),
                input.source,
                input.source_path,
                confidence,
                if input.critical { 1 } else { 0 },
                tags,
                observed_at,
                input.valid_until,
                now,
                now,
                hash,
                0,
                input.owner,
            ])
            .map_err(map_sqlite)?;

        self.get_knowledge(&id)?
            .ok_or_else(|| KernError::Storage("inserted knowledge disappeared".into()))
    }

    pub fn get_knowledge(&self, id: &str) -> Result<Option<KnowledgeEntry>> {
        self.conn
            .query_row(
                &format!("SELECT {KNOWLEDGE_COLUMNS} FROM knowledge WHERE id = ?1"),
                [id],
                row_to_entry,
            )
            .optional()
            .map_err(map_sqlite)
    }

    /// Replace mutable fields of an existing knowledge entry.
    pub fn replace_knowledge(&self, entry: &KnowledgeEntry) -> Result<KnowledgeEntry> {
        validate_entry_fields(
            &entry.title,
            &entry.content,
            entry.provenance,
            entry.critical,
            entry.confidence,
        )?;
        let now = now_rfc3339();
        let hash = content_hash(&entry.title, &entry.content);
        let tags = serde_json::to_string(&entry.tags)?;
        let changed = self
            .conn
            .execute(
                "UPDATE knowledge SET kind=?2, title=?3, content=?4, provenance=?5, source=?6,
                    source_path=?7, confidence=?8, critical=?9, tags=?10, observed_at=?11,
                    valid_until=?12, updated_at=?13, content_hash=?14, stale=?15, owner=?16
                 WHERE id=?1",
                params![
                    entry.id,
                    entry.kind.as_str(),
                    entry.title,
                    entry.content,
                    entry.provenance.as_str(),
                    entry.source,
                    entry.source_path,
                    entry.confidence,
                    if entry.critical { 1 } else { 0 },
                    tags,
                    entry.observed_at,
                    entry.valid_until,
                    now,
                    hash,
                    if entry.stale { 1 } else { 0 },
                    entry.owner,
                ],
            )
            .map_err(map_sqlite)?;
        if changed == 0 {
            return Err(KernError::NotFound(format!(
                "knowledge entry `{}`",
                entry.id
            )));
        }
        self.get_knowledge(&entry.id)?
            .ok_or_else(|| KernError::Storage("updated knowledge disappeared".into()))
    }

    pub fn delete_knowledge(&self, id: &str) -> Result<bool> {
        let changed = self
            .conn
            .execute("DELETE FROM knowledge WHERE id = ?1", [id])
            .map_err(map_sqlite)?;
        Ok(changed > 0)
    }

    pub fn list_knowledge(&self, filter: &KnowledgeFilter) -> Result<Vec<KnowledgeEntry>> {
        let mut sql = format!("SELECT {KNOWLEDGE_COLUMNS} FROM knowledge WHERE 1=1");
        let mut values: Vec<rusqlite::types::Value> = Vec::new();
        let mut add_param = |sql: &mut String, column: &str, value: rusqlite::types::Value| {
            values.push(value);
            sql.push_str(&format!(" AND {column} = ?{}", values.len()));
        };
        if let Some(kind) = filter.kind {
            add_param(&mut sql, "kind", kind.as_str().to_string().into());
        }
        if let Some(provenance) = filter.provenance {
            add_param(
                &mut sql,
                "provenance",
                provenance.as_str().to_string().into(),
            );
        }
        if !filter.include_stale {
            sql.push_str(" AND stale = 0");
        }
        if filter.critical_only {
            sql.push_str(" AND critical = 1");
        }
        if let Some(source_path) = &filter.source_path {
            add_param(&mut sql, "source_path", source_path.clone().into());
        }
        if let Some(owner) = &filter.owner {
            add_param(&mut sql, "owner", owner.clone().into());
        }
        sql.push_str(" ORDER BY updated_at DESC, id ASC");
        if let Some(limit) = filter.limit {
            sql.push_str(&format!(" LIMIT {limit}"));
        }
        let mut stmt = self.conn.prepare(&sql).map_err(map_sqlite)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(values), row_to_entry)
            .map_err(map_sqlite)?;
        let mut entries = Vec::new();
        for row in rows {
            let entry = row.map_err(map_sqlite)?;
            if let Some(tag) = &filter.tag {
                if !entry.tags.iter().any(|t| t == tag) {
                    continue;
                }
            }
            entries.push(entry);
        }
        Ok(entries)
    }

    /// Full-text search over title, content and tags with prefix matching and
    /// safe escaping. Returns entries ordered by relevance (best first).
    pub fn search_knowledge(
        &self,
        query: &str,
        limit: usize,
        include_stale: bool,
    ) -> Result<Vec<KnowledgeEntry>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let stale_clause = if include_stale {
            ""
        } else {
            " AND k.stale = 0"
        };
        for operator in ["AND", "OR"] {
            let Some(match_expr) = fts_query(query, operator) else {
                return Ok(Vec::new());
            };
            let sql = format!(
                "SELECT k.id FROM knowledge_fts f JOIN knowledge k ON k.id = f.id
                 WHERE knowledge_fts MATCH ?1{stale_clause}
                 ORDER BY bm25(knowledge_fts) ASC, k.id ASC LIMIT ?2"
            );
            let mut stmt = self.conn.prepare(&sql).map_err(map_sqlite)?;
            let ids: Vec<String> = stmt
                .query_map(params![match_expr, limit as i64], |row| row.get(0))
                .map_err(map_sqlite)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(map_sqlite)?;
            if !ids.is_empty() {
                let mut entries = Vec::with_capacity(ids.len());
                for id in ids {
                    if let Some(entry) = self.get_knowledge(&id)? {
                        entries.push(entry);
                    }
                }
                return Ok(entries);
            }
        }
        Ok(Vec::new())
    }

    /// Mark knowledge derived from `source_path` as stale (user-confirmed
    /// entries are never invalidated automatically).
    pub fn mark_stale_by_source_path(&self, source_path: &str, now: &str) -> Result<usize> {
        let changed = self
            .conn
            .execute(
                "UPDATE knowledge SET stale = 1, updated_at = ?2
                 WHERE source_path = ?1 AND stale = 0 AND provenance != 'user_confirmed'",
                params![source_path, now],
            )
            .map_err(map_sqlite)?;
        Ok(changed)
    }

    /// Remove previously derived knowledge for a path before re-deriving it,
    /// including previously derived `unknown` gaps. User-owned and critical
    /// entries are preserved.
    pub fn delete_derived_for_path(&self, source_path: &str) -> Result<usize> {
        let changed = self
            .conn
            .prepare_cached(
                "DELETE FROM knowledge
                 WHERE source_path = ?1 AND owner = 'kern' AND critical = 0
                   AND provenance IN ('verified_fact', 'inferred', 'unknown')",
            )
            .map_err(map_sqlite)?
            .execute([source_path])
            .map_err(map_sqlite)?;
        Ok(changed)
    }

    pub fn knowledge_counts(&self) -> Result<KnowledgeCounts> {
        let mut counts = KnowledgeCounts {
            total: self
                .conn
                .query_row("SELECT COUNT(*) FROM knowledge", [], |r| r.get(0))
                .map_err(map_sqlite)?,
            stale: self
                .conn
                .query_row("SELECT COUNT(*) FROM knowledge WHERE stale = 1", [], |r| {
                    r.get(0)
                })
                .map_err(map_sqlite)?,
            critical: self
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM knowledge WHERE critical = 1",
                    [],
                    |r| r.get(0),
                )
                .map_err(map_sqlite)?,
            ..Default::default()
        };
        for (key, count) in
            self.group_counts("SELECT kind, COUNT(*) FROM knowledge GROUP BY kind")?
        {
            counts.by_kind.insert(key, count);
        }
        for (key, count) in
            self.group_counts("SELECT provenance, COUNT(*) FROM knowledge GROUP BY provenance")?
        {
            counts.by_provenance.insert(key, count);
        }
        Ok(counts)
    }

    fn group_counts(&self, sql: &str) -> Result<Vec<(String, i64)>> {
        let mut stmt = self.conn.prepare(sql).map_err(map_sqlite)?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(map_sqlite)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(map_sqlite)?);
        }
        Ok(out)
    }

    /// Rebuild the FTS index from the authoritative `knowledge` table.
    pub fn rebuild_knowledge_fts(&self) -> Result<()> {
        self.conn
            .execute_batch(
                "BEGIN IMMEDIATE;
                 DELETE FROM knowledge_fts;
                 INSERT INTO knowledge_fts(id, title, content, tags)
                    SELECT id, title, content, tags FROM knowledge;
                 COMMIT;",
            )
            .map_err(map_sqlite)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::mem;

    fn sample(kind: KnowledgeKind, title: &str, content: &str) -> NewKnowledge {
        NewKnowledge::verified(kind, title, content, "test")
    }

    #[test]
    fn insert_get_round_trip_and_hash() {
        let store = mem();
        let entry = store
            .insert_knowledge(&sample(
                KnowledgeKind::Architecture,
                "Layout",
                "Workspace with crates",
            ))
            .unwrap();
        assert!(entry.id.starts_with("kn_"));
        assert_eq!(entry.provenance, Provenance::VerifiedFact);
        assert_eq!(
            entry.content_hash,
            content_hash("Layout", "Workspace with crates")
        );
        assert!(!entry.stale);
        let loaded = store.get_knowledge(&entry.id).unwrap().unwrap();
        assert_eq!(loaded, entry);
    }

    #[test]
    fn empty_title_or_content_is_rejected() {
        let store = mem();
        assert!(store
            .insert_knowledge(&sample(KnowledgeKind::Fact, "  ", "x"))
            .is_err());
        assert!(store
            .insert_knowledge(&sample(KnowledgeKind::Fact, "t", " "))
            .is_err());
    }

    #[test]
    fn critical_requires_trusted_provenance() {
        let store = mem();
        let mut imported = NewKnowledge::verified(KnowledgeKind::Constraint, "x", "y", "z");
        imported.provenance = Provenance::ImportedUntrusted;
        imported.critical = true;
        assert!(store.insert_knowledge(&imported).is_err());

        let mut inferred = NewKnowledge::inferred(KnowledgeKind::Constraint, "x", "y", None, 0.5);
        inferred.critical = true;
        assert!(store.insert_knowledge(&inferred).is_err());

        let confirmed =
            NewKnowledge::user_confirmed(KnowledgeKind::Constraint, "Rule", "Always A", None)
                .critical(true);
        assert!(store.insert_knowledge(&confirmed).unwrap().critical);
    }

    #[test]
    fn fts_search_finds_prefix_and_ranks() {
        let store = mem();
        store
            .insert_knowledge(&sample(
                KnowledgeKind::Architecture,
                "Storage layout",
                "SQLite database with FTS5 search and WAL mode",
            ))
            .unwrap();
        store
            .insert_knowledge(&sample(
                KnowledgeKind::Feature,
                "Doctor diagnostics",
                "Read-only checks for hooks, stale knowledge and locks",
            ))
            .unwrap();

        let hits = store.search_knowledge("sqlite", 10, false).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "Storage layout");

        // Prefix matching works.
        let hits = store.search_knowledge("diag", 10, false).unwrap();
        assert_eq!(hits.len(), 1);

        // Special characters do not break FTS syntax.
        let hits = store
            .search_knowledge("storage \"unterminated ( AND OR", 10, false)
            .unwrap();
        assert!(!hits.is_empty());
    }

    #[test]
    fn stale_entries_are_excluded_from_fresh_search() {
        let store = mem();
        let entry = store
            .insert_knowledge(
                &sample(KnowledgeKind::Fact, "Manifest", "Uses serde").with_source_path("test"),
            )
            .unwrap();
        store
            .mark_stale_by_source_path("test", "2026-01-01T00:00:00Z")
            .unwrap();
        let hits = store.search_knowledge("serde", 10, false).unwrap();
        assert!(hits.is_empty());
        let hits = store.search_knowledge("serde", 10, true).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(store.get_knowledge(&entry.id).unwrap().unwrap().stale);
    }

    #[test]
    fn derived_entries_are_replaced_but_user_entries_survive() {
        let store = mem();
        let mut derived = sample(KnowledgeKind::Fact, "Derived", "derived content")
            .with_source_path("src/lib.rs");
        derived.owner = Some("kern".to_string());
        store.insert_knowledge(&derived).unwrap();
        // An entry without the explicit derived owner survives cleanup even if
        // it has a source_path and non-user provenance.
        store
            .insert_knowledge(
                &sample(KnowledgeKind::Fact, "Not marked derived", "keep me too")
                    .with_source_path("src/lib.rs"),
            )
            .unwrap();
        let user =
            NewKnowledge::user_confirmed(KnowledgeKind::Convention, "User rule", "keep me", None)
                .with_source_path("src/lib.rs");
        store.insert_knowledge(&user).unwrap();
        let removed = store.delete_derived_for_path("src/lib.rs").unwrap();
        assert_eq!(removed, 1);
        let remaining = store
            .list_knowledge(&KnowledgeFilter::for_kind(KnowledgeKind::Convention))
            .unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].title, "User rule");
        let facts = store
            .list_knowledge(&KnowledgeFilter::for_kind(KnowledgeKind::Fact))
            .unwrap();
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].title, "Not marked derived");
    }

    #[test]
    fn filters_and_counts_work() {
        let store = mem();
        store
            .insert_knowledge(&sample(KnowledgeKind::Decision, "D1", "Use SQLite"))
            .unwrap();
        store
            .insert_knowledge(&sample(KnowledgeKind::Decision, "D2", "Use clap"))
            .unwrap();
        store
            .insert_knowledge(&sample(KnowledgeKind::Feature, "F1", "Doctor"))
            .unwrap();

        let decisions = store
            .list_knowledge(&KnowledgeFilter::for_kind(KnowledgeKind::Decision))
            .unwrap();
        assert_eq!(decisions.len(), 2);

        let counts = store.knowledge_counts().unwrap();
        assert_eq!(counts.total, 3);
        assert_eq!(counts.by_kind.get("decision"), Some(&2));
        assert_eq!(counts.by_provenance.get("verified_fact"), Some(&3));
    }

    #[test]
    fn fts_rebuild_restores_index() {
        let store = mem();
        store
            .insert_knowledge(&sample(KnowledgeKind::Fact, "Alpha", "beta gamma"))
            .unwrap();
        store.conn.execute("DELETE FROM knowledge_fts", []).unwrap();
        assert!(store
            .search_knowledge("gamma", 5, false)
            .unwrap()
            .is_empty());
        store.rebuild_knowledge_fts().unwrap();
        assert_eq!(store.search_knowledge("gamma", 5, false).unwrap().len(), 1);
    }
}
