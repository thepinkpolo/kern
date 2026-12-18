# Changelog

All notable changes to KERNEL are documented in this file. The project follows
a phase-based roadmap; versions are pre-1.0.

## [0.1.0] — Phase 1 Foundation (2026-12-18)

### Added

- **Phase 0 research & architecture**: verified harness compatibility matrix
  for 14 targets (official docs, 2026-12-18), architecture proposal, dependency
  evaluation, security & privacy model, ADRs 0001–0006, backlog and acceptance
  criteria.
- **Core & storage**: `kernel-core` (config, paths, registry, models,
  provenance) and `kernel-storage` (SQLite schema v1, WAL, FTS5 triggers,
  migrations, read-only open path) covering knowledge, indexed files, sessions,
  tasks, dependencies, locks, messages, audit, usage and failures.
- **Protocol & adapter**: versioned Universal Hook Protocol v1, adapter
  capability registry with honest capability flags, tool-to-action mapping, and
  the Claude Code hook adapter with payload normalization, `PreToolUse`
  decisions, context outputs and config snippets.
- **Security, policy, SDK, audit**: secret redaction, sensitive path
  classification, untrusted framing; deterministic policy engine (protected
  paths, restricted/approval commands, restricted dependencies, explicit rules;
  deny > require_approval > allow); declarative plugin manifests and trust
  evaluation; audit summaries, JSONL export and retention pruning.
- **Project intelligence**: initialization without modifying source; verified
  reconstruction from manifests/files/tests/docs/Git metadata (no invented
  history); inferred layout/language facts; explicit unknown gaps; incremental
  SHA-256 indexing; Markdown + `knowledge.json` exports; checkpoints with
  previewable, hash-verified restore.
- **Context & coordination**: budgeted ranked context packs with immutable
  critical rules, untrusted framing and measured-vs-estimated usage accounting
  including overhead; sessions, tasks with evidence and dependencies, duplicate
  and overlap detection, handoffs, messaging, shared/exclusive expiring locks,
  repeated failure signatures and conflict/health detection.
- **Doctor**: read-only diagnostics for environment, harnesses, config syntax,
  hooks, policies enforcement gaps, knowledge freshness/staleness, coordination
  state, plugins, checkpoints and retention.
- **MCP server**: dual-era stdio server supporting stateless `2026-07-28`
  (`server/discover`, `_meta`, `resultType`, `-32022`) and legacy `2025-11-25`
  (`initialize`, notifications, `ping`), with 14 tools and 7 resources.
- **CLI**: init, doctor, status, index, export, sessions, tasks, context,
  knowledge, policies, locks, audit, usage, failures, messages, checkpoint,
  restore, plugins, integrate, mcp, hook and uninstall with human and JSON
  output, scriptable policy exit codes and install scripts.
- **Docs & CI**: VitePress documentation site, README, CHANGELOG, ROADMAP,
  CONTRIBUTING, SECURITY, cross-platform GitHub Actions CI, 238 automated tests,
  14 CLI integration tests.

### Known follow-ups

- Live end-to-end Claude Code session smoke test (adapter is unit/CLI tested but
  `runtime_tested` is still `false`).
- Additional native adapters beyond Claude Code; MCP covers other harnesses
  today.
- Git history/AST indexing, knowledge import, session recovery packs, quality
  gates, HTTP MCP transport, plugin runtime and benchmarks are tracked in the
  backlog.
