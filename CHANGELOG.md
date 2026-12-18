# Changelog

All notable changes to Kern are documented in this file. The project follows a
phase-based roadmap; versions are pre-1.0.

## [0.1.0] — Phase 1 Foundation (2026-12-18)

### Added

- **Phase 0 research & architecture**: verified harness compatibility matrix
  for 14 registry ids / 15 documented surfaces (official docs, 2026-12-18),
  architecture proposal, dependency evaluation, security & privacy model,
  repository plan, ADRs 0001–0006, backlog and acceptance criteria.
- **Core & storage**: `kern-core` (config, paths, registry, models, provenance)
  and `kern-storage` (SQLite schema v2 with v1→v2 migration, WAL, FTS5
  triggers, read-only open path) covering knowledge, indexed files, sessions,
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
  previewable restore.
- **Context & coordination**: budgeted ranked context packs with immutable
  critical rules, untrusted framing and usage accounting; sessions, tasks with
  evidence and dependencies, duplicate and overlap detection, handoffs,
  messaging, shared/exclusive expiring locks, repeated failure signatures and
  conflict/health detection.
- **Doctor**: read-only diagnostics for environment, harnesses, config syntax,
  hooks, policy enforcement gaps, knowledge freshness/staleness, coordination
  state, plugins, checkpoints and retention.
- **MCP server**: dual-era stdio server supporting stateless `2026-07-28`
  (`server/discover`, `_meta`, `resultType`, `-32022`) and legacy `2025-11-25`
  (`initialize`, notifications, `ping`), with 14 tools and 7 resources.
- **CLI**: init, doctor, status, index, export, sessions, tasks, context,
  knowledge, policies, locks, audit, usage, failures, messages, checkpoint,
  restore, plugins, integrate, mcp, hook and uninstall with human and JSON
  output, scriptable policy exit codes and install scripts.
- **Docs & CI**: VitePress documentation site, README, CHANGELOG, ROADMAP,
  CONTRIBUTING, SECURITY, repository plan, benchmarks documentation,
  cross-platform GitHub Actions CI, 256 automated tests (including 18 CLI
  integration tests).

### Audit hardening, rebrand and distribution (2026-12-18)

- **Standardized naming:** product, binary, crates, data directory and env vars
  are now Kern / `kern` / `kern-*` / `.kern` / `KERN_HOME` / `kern://` /
  `kern_*` MCP tools. This is a pre-release breaking rename from the working
  name used in the original `BRIEF.md` (retained verbatim).
- **Secret handling:** redaction now covers hook audit targets/details/decision
  copies, failure commands, policy-check audits, task text/evidence, messages,
  knowledge source/tags, MCP outputs and exports; machine-level custom redaction
  patterns apply everywhere; sensitive-path coverage extended; untrusted MCP
  search hits are framed.
- **Policy hardening:** absolute file targets are relativized to the project
  root; command matching handles quotes, substitutions, wrappers, executable
  basenames, `git` global options and destructive `rm` variants; doctor counts
  only a structured Claude Code `PreToolUse` command hook; hooks fail open on
  runtime errors.
- **Concurrency & data safety:** atomic conditional task transitions and
  transactional handoff; insert-if-absent session registration; registry lock
  and collision-proof temp files; immediate transaction for index refresh;
  atomic exports; schema v2 explicit derived ownership so manual knowledge
  survives indexing; scanner and checkpoint restore refuse symlink escapes;
  restore refuses stale previews/missing blobs and rolls back partial writes.
- **Reversibility:** init no longer creates machine-level `config.toml`;
  `--purge-home` removes only recognized Kern files and preserves unrelated
  entries; `integrate` validates both configs and shapes before writing.
- **Token accounting:** context budget reserves the closing tag; savings
  estimate is signed and net of framing overhead; usage summary no longer
  deducts overhead twice; reproducible benchmark harness and measured results.
- **Distribution:** prebuilt-binary installers (`scripts/install.sh`,
  `scripts/install.ps1`) with SHA-256 verification (no Rust required),
  packaging scripts and `.github/workflows/release.yml` for Linux x86_64/aarch64,
  macOS x86_64/arm64 and Windows x86_64. Local prebuilt download, tamper
  rejection, uninstall and from-source flows verified.
- **Live harness check:** MCP server live-connected to Claude Code 2.1.352 in an
  isolated config (`claude mcp list` → `kern ... Connected`); Codex 0.179.0 and
  OpenCode 2.6.3 config parsing verified.
- **Release published:** [Kern v0.1.0](https://github.com/thepinkpolo/kern/releases/tag/v0.1.0)
  with five target archives, per-asset `.sha256` and `SHA256SUMS.txt`; public
  Windows installer verified against the release and Linux prebuilt-installer
  smoke added to CI.

### Known follow-ups

- Live hook-execution smoke test inside a real Claude Code session (hook
  adapter unit/CLI tested; registry `runtime_tested` remains `false`).
- Native adapters for harnesses beyond Claude Code; other harnesses use MCP.
- First tagged GitHub Release verification against public installers.
- Git history/AST indexing, knowledge/transcript import, session recovery
  packs, quality gates, HTTP MCP transport, plugin runtime, automatic measured
  token ingestion and broader benchmarks are tracked in the backlog.
