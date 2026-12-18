# KERNEL Roadmap

KERNEL is built in phases. Each phase ships working, tested functionality; no
placeholder module is presented as complete. Detailed backlog items with
status live in [docs/backlog.md](docs/backlog.md).

## Phase 0 — Research and Architecture (complete)

- Verified harness mechanism research (14 targets, official docs, 2026-12-18).
- Architecture proposal, harness compatibility matrix, dependency evaluation,
  security and privacy model, repository plan, ADRs 0001–0006.
- Prioritized backlog and initial milestone acceptance criteria.

## Phase 1 — Functional Foundation (complete in v0.1.0)

- Rust workspace and `kernel` CLI with human + JSON output.
- Local-first project initialization for existing projects (with or without Git).
- Verified baseline reconstruction with provenance and explicit unknowns.
- SQLite + FTS5 authoritative storage, incremental indexing, Markdown exports.
- Universal Hook Protocol v1 and adapter capability registry.
- Claude Code hook adapter (payload normalization and response builders).
- Dual-era MCP stdio server exposing knowledge, context, tasks and policies.
- Read-only Agent Doctor.
- Deterministic policies, cooperative locks, sessions, tasks, messages, audit,
  usage accounting, repeated-failure signatures, checkpoints and restore.
- Cross-platform CI, integration tests, install scripts, VitePress docs.

## Phase 2 — Project Intelligence

- Knowledge import/export round-trip with untrusted provenance review.
- Optional Git history indexing via `gix` (no fabricated history).
- AST-aware symbol indexing with tree-sitter after benchmarking build cost.
- Richer language ecosystem manifest parsers.

## Phase 3 — Protection and Coordination

- Hook enforcement integrations for more harnesses with per-harness caveats.
- Worktree-aware conflict detection and explicit prune command.
- Enforced integration setup (`kernel integrate`) with doctor verification.

## Phase 4 — Efficiency and Continuity

- Session recovery packs (handoffs, owned tasks, recent failures).
- Quality gates with recorded execution evidence.
- Measured token/overhead reporting and benchmarks with published methodology.
- Checkpoint retention and diff views.

## Phase 5 — Ecosystem

- Broad verified adapter coverage and contract tests.
- Streamable HTTP MCP transport and OAuth (evaluate `rmcp` + `tokio`).
- Plugin runtime with explicit permissions after security review.
- Distribution packages, release automation, community workflows.

The objective is not another AI assistant. It is infrastructure developers can
depend on regardless of which AI coding agent, harness or model they use.
