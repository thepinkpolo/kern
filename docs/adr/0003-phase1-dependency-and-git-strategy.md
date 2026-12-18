# ADR-0003: Phase 1 dependency policy and Git metadata without `gix`

- Status: Accepted
- Date: 2026-12-18
- Phase: 0/1

## Context

The brief prefers Rust, Clap, Tokio, SQLite/rusqlite, SQLite FTS5, Tree-sitter,
Notify, Serde, TOML, Gix, Rust MCP SDK, Tracing, Cargo Test, Insta, GitHub
Actions and VitePress, and requires verifying maintenance, licensing,
compatibility and necessity before adoption. Some preferred crates pull heavy
builds, raise MSRV or solve problems Phase 1 does not have.

## Decision

- Adopt `rusqlite` bundled (FTS5 included), `clap`, `serde`, `serde_json`,
  `toml`, `thiserror`, `chrono`, `uuid`, `globset`, `regex`, `sha2`, `hex`,
  `walkdir`; dev `tempfile`, `insta`.
- Defer `gix` (MSRV 1.95, large API/build surface). Phase 1 needs only a
  truthful Git baseline for reconstruction: detect `.git` (directory or
  worktree file), branch from `HEAD`, HEAD hash from loose ref or `packed-refs`,
  worktree flag via `commondir`. This is read-only direct file parsing, never
  spawns `git`, and never summarizes commit history.
- Defer `tree-sitter` (C toolchain and grammar ABI coupling) and `notify`
  (no watcher/daemon in Phase 1). Defer `tokio` and `rmcp`; see ADR-0004.
- Pin workspace MSRV to `1.89` (highest direct dependency MSRV). CI uses stable;
  MSRV is declared, not yet matrix-tested.
- Documentation site uses VitePress 1.6.4 (stable v1 line).

## Consequences

- Positive: faster builds, fewer transitive dependencies, no background
  processes, smaller attack surface, minimal MSRV pressure.
- Negative: no commit-history analysis, AST parsing or file watching yet;
  these are explicit roadmap items with revisit triggers documented in
  `docs/dependency-evaluation.md`.
- Neutral: git metadata parser handles simple branch/detached/worktree layouts;
  corrupt metadata degrades to "Git unavailable" gap instead of fabricating.
