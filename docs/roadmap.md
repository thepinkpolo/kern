# Roadmap

Kern is built in phases. Each phase ships working, tested functionality; no
placeholder module is presented as complete. Detailed backlog items with status
live in [Backlog](/backlog).

## Phase 0 — Research and Architecture (complete)

- Verified harness mechanism research (14 targets, official docs, 2026-12-18).
- Architecture proposal, harness compatibility matrix, dependency evaluation,
  security and privacy model, repository plan (`repository-plan.md`),
  ADRs 0001–0006.
- Prioritized backlog and initial milestone acceptance criteria.

## Phase 1 — Functional Foundation (complete as v0.1.0 foundation; follow-ups tracked in backlog)

- Rust workspace and `kern` CLI with human + JSON output.
- Local-first project initialization for existing projects (with or without Git).
- Verified baseline reconstruction with provenance and explicit unknowns.
- SQLite + FTS5 authoritative storage, incremental indexing, Markdown exports.
- Universal Hook Protocol v1 and adapter capability registry.
- Claude Code hook adapter (payload normalization and response builders).
- Dual-era MCP stdio server exposing knowledge, context, tasks and policies.
- Read-only Agent Doctor.
- Deterministic policies, cooperative locks, sessions, tasks, messages, audit,
  usage accounting, repeated-failure signatures, checkpoints and restore.
- Cross-platform CI, integration tests, prebuilt release workflow + install
  scripts (no Rust required), VitePress docs, reproducible benchmark harness.
- Security/state hardening after audit: consistent redaction, hardened command
  and path policies, atomic task/session/refresh/restore with rollback, schema
  v2 derived ownership, structured hook enforcement detection, signed token
  accounting; standardized naming as Kern / `kern`.
- Known follow-ups tracked in the backlog: live Claude Code hook-session test,
  native adapters beyond Claude Code, automatic transcript-based usage readers
  and additional benchmarks.

## v0.3.0 — Fewer tokens in real sessions (2026-12-27, complete)

- Hints instead of padded prompts, session handoff, condensed logs, measured
  usage per session, reversible integration and an A/B benchmark. See the
  [benchmarks](benchmarks.md) for what was measured and what was not.

## v0.2.0 — Production-readiness pass (2026-12-20, complete)

- Automatic incremental refresh from hooks/MCP (no daemon) with configurable
  interval and fail-open behavior.
- Coexistence detection in doctor, fixed namespaces, conflict-safe atomic
  integration with backups and rollback.
- Self-maintaining doctor checks: lifecycle hooks, PATH resolution, index
  freshness, automation wiring, coexistence collisions.
- Session recovery packs (CLI + MCP), measured usage ingestion (CLI + MCP),
  schema v3 recorded local quality gates with optional task-completion gate.
- Claude Code fixture contract corpus, CLI/MCP failure-semantics tests,
  dogfooding in this repository; 278 automated tests.

## Phase 2 — Project Intelligence

- Knowledge import/export round-trip with untrusted provenance review.
- Optional Git history indexing via `gix` (no fabricated history).
- AST-aware symbol indexing with tree-sitter after benchmarking build cost.
- Richer language ecosystem manifest parsers.

## Phase 3 — Protection and Coordination

- Hook enforcement integrations for more harnesses with per-harness caveats.
- Worktree-aware conflict detection and explicit prune command.

## Phase 4 — Efficiency and Continuity

- Transcript token readers for harnesses other than Claude Code.
- Overhead reporting and broader multi-platform/multi-harness benchmarks with
  published methodology.
- Checkpoint retention and diff views.

## Phase 5 — Ecosystem

- Broad verified adapter coverage and contract tests.
- Streamable HTTP MCP transport and OAuth (evaluate `rmcp` + `tokio`).
- Plugin runtime with explicit permissions after security review.
- Distribution packages, release automation, community workflows.

The objective is not another AI assistant. It is infrastructure developers can
depend on regardless of which AI coding agent, harness or model they use.
