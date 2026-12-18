# ADR-0001: Local-first SQLite + FTS5 as authoritative store

- Status: Accepted
- Date: 2026-12-18
- Phase: 0/1

## Context

KERNEL needs persistent project intelligence, coordination state, audit and
usage records that work offline, across Windows/macOS/Linux, without mandatory
cloud services or accounts. Knowledge must be structured, queryable by
relevance, and portable via explicit exports.

## Options considered

1. **Markdown files as source of truth** (memory-bank style). Human-editable,
   but weak consistency, difficult concurrency, no transactional coordination
   with locks/tasks/audit, and heavy full-file parsing per query.
2. **Per-project SQLite with FTS5** (chosen). One self-contained file, ACID
   transactions, WAL for concurrent CLI processes, built-in full-text search
   with BM25 ranking, no server process, widely understood tooling.
3. **Embedded KV store / JSON files**. Requires reimplementing indexing,
   transactions and query logic.

## Decision

Use one SQLite database per project at `.kernel/state/kernel.db` via
`rusqlite` (`bundled`, `cache`, default features off). Schema migrations are
tracked with `PRAGMA user_version`; newer databases are rejected rather than
modified. FTS5 indexes knowledge with triggers and safe prefix-token queries.
Markdown and JSON exports are generated, clearly marked as derived, and never
the authoritative source.

`rusqlite 0.44` has no `fts5` feature; FTS5 is compiled in by `bundled` SQLite.
Tests assert the FTS table works and can be rebuilt.

## Consequences

- Positive: transactional multi-step operations (task+dependencies, locks),
  fast local retrieval, concurrency via WAL + busy timeout, straightforward
  backups (copy `.kernel/`).
- Negative: binary files are not reviewable in Git, so derived exports exist
  for human/portable use. Concurrent migration races are avoided by running
  migrations immediately on open inside an immediate transaction.
- Neutral: machine-level state stays in `~/.kernel/` and never holds project
  knowledge.
