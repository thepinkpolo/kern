# Prioritized Implementation Backlog

> Living backlog. Priorities: **P0** blocks the first functional milestone,
> **P1** completes the Phase 1–2 foundation, **P2** Phase 3 protection and
> coordination depth, **P3** Phase 4–5 ecosystem and efficiency. Items are
> small enough to map to atomic commits. `[x]` means implemented and tested in
> this repository; `[ ]` means not yet implemented.

## Phase 0 — Research and architecture

- [x] P0 Research official integration mechanisms for 14 target harnesses
      (2026-12-18) and record verified vs unverified capabilities.
- [x] P0 Produce architecture proposal, security/privacy model and ADRs 0001–0006.
- [x] P0 Evaluate dependencies, licenses, MSRVs and FTS5 bundling behaviour.
- [x] P0 Define initial milestone acceptance criteria and verification plan.
- [ ] P1 Re-verify capability matrix before each release (quarterly or on
      harness major release); update `checked_on`.

## Phase 1 — Functional foundation

- [x] P0 Rust workspace and cross-platform CI workflow (fmt, clippy, tests,
      release build, docs build).
- [x] P0 `kernel-core`: config (global/project), paths, registry, domain models.
- [x] P0 `kernel-storage`: SQLite schema v1, migrations, FTS5, repositories, tests.
- [x] P0 `kernel-protocol`: versioned event envelope, capability registry, tool mapping.
- [x] P0 `kernel-security`: redaction, sensitive paths, untrusted framing.
- [x] P0 `kernel-sdk`: plugin manifest validation and trust evaluation.
- [x] P0 `kernel-audit`: record helper, summary, JSONL export, retention pruning.
- [x] P0 `kernel-project`: init, scan/index, reconstruction baseline, exports,
      checkpoints and previewable restore.
- [x] P0 `kernel-context`: ranked budgeted context pack, critical-rule guarantee,
      usage accounting.
- [x] P0 `kernel-coordination`: sessions, tasks, handoffs, locks, messages,
      failure detection, health/conflict detection.
- [x] P0 `kernel-adapter-claude-code`: hook schema normalization + output builders.
- [x] P0 `kernel-mcp`: dual-era MCP stdio server with tools and resources.
- [x] P0 `kernel-doctor`: read-only diagnostics (harnesses, hooks, config,
      stale knowledge, policy enforcement gaps, coordination, plugins, checkpoints).
- [x] P0 `kernel-cli`: init, doctor, status, index, export, sessions, tasks,
      context, knowledge, policies, locks, audit, usage, failures, messages,
      checkpoint, restore, plugins, integrate, mcp, hook, uninstall. Human +
      `--json` output; scriptable policy exit codes.
- [x] P0 Initialize an existing project without Git without modifying source;
      local knowledge persists across processes; projects stay isolated.
- [x] P0 Reversible uninstall (preview + `--yes`, optional `--purge-home`).
- [x] P0 13 CLI integration tests covering the initial acceptance criteria.
- [x] P1 First verified integration path: Claude Code hooks + MCP config
      generation/merge with backups (docs-verified mechanism; automated tests
      for payload mapping and hook runner).
- [x] P1 Install scripts (`scripts/install.sh`, `scripts/install.ps1`) and
      installation docs.
- [ ] P1 Live end-to-end hook + MCP smoke test inside a real Claude Code
      session; then mark `runtime_tested: true` for `claude-code` and record the
      environment/version. (Acceptance criterion 6 currently partially verified.)
- [ ] P1 Add adapter for Codex hooks (normalize `PreToolUse`/`PostToolUse`/
      `SessionStart`/`UserPromptSubmit`/`Stop`; trust caveats in docs).
- [ ] P1 Add dedicated adapters for Gemini CLI, OpenCode, Cursor, Windsurf,
      Antigravity, Cline, Kilo Code from verified payload shapes, each with
      contract tests and honest capability flags.
- [x] P1 `kernel integrate claude-code --yes` merges `.claude/settings.json`
      and `.mcp.json` safely with backups and idempotency; `--print` for manual
      setup.
- [ ] P1 Package release binaries (Windows/macOS/Linux) with checksums and
      tags; publish GitHub release workflow.

## Phase 2 — Project intelligence

- [x] P0 Incremental file indexing by SHA-256; stale marking/removal handling.
- [x] P0 Manifest parsing (Cargo, npm, pyproject, go.mod, requirements).
- [x] P0 Provenance + source + freshness fields on every knowledge entry.
- [x] P0 Human-readable Markdown exports + portable `knowledge.json`.
- [x] P0 FTS5 knowledge retrieval with safe query escaping.
- [x] P0 MCP resources exposing overview/architecture/decisions/status/policies.
- [ ] P1 `kernel knowledge import FILE` for `knowledge.json` with untrusted
      provenance review and dry-run diff.
- [ ] P2 Optional transcript/session-history import with explicit user
      permission, stored as `imported_untrusted` data with secret redaction and
      never used as policy input.
- [ ] P1 Optional Git history indexing via `gix` (commit summaries, then/why
      provenance, never invented) behind a feature/flag.
- [ ] P1 Tree-sitter symbol index (functions, types, modules) for source-aware
      retrieval; benchmark build cost first.
- [ ] P1 Docs/knowledge gap suggestions (`kernel knowledge gaps`).
- [ ] P2 Knowledge conflict detection (verified fact vs inferred contradiction).
- [ ] P2 Richer manifest parsers (Gradle, Maven, .NET, Ruby, PHP, Swift,
      Elixir, Dart) beyond presence facts.

## Phase 3 — Protection and coordination

- [x] P0 Policy engine with protected paths, restricted/approval commands,
      dependency restrictions, explicit rules, deterministic precedence.
- [x] P0 Policy config validation and rule explanations.
- [x] P0 Session registration, heartbeat, end, stale detection.
- [x] P0 Tasks with ownership, dependencies, cycle rejection, completion evidence.
- [x] P0 Cooperative shared/exclusive locks with TTL, conflicts, expiry, audit.
- [x] P0 Duplicate task detection + overlapping-file conflict detection.
- [x] P0 Structured project-scoped messaging and handoff messages.
- [x] P0 Structured audit trail with retention pruning and JSONL export.
- [x] P0 Hook runner: Claude Code event handling with policy responses, audit,
      context injection, repeated-failure feedback and session lifecycle
      (fail-open on runtime errors).
- [ ] P1 Optional event ledger for successful tool calls/file-change events
      where adapters emit them (avoid unbounded audit growth; retention aware).
- [ ] P2 Worktree awareness surfaced in `sessions`/`locks` conflict reports.
- [ ] P2 Unified `kernel prune` combining audit/usage/session retention,
      expired locks and checkpoint retention (currently `kernel audit prune`
      covers audit, usage and ended sessions; `kernel locks expire` covers locks).

## Phase 4 — Efficiency and continuity

- [x] P0 Context budget with critical rules never omitted.
- [x] P0 Relevance ranking + freshness + max items + omitted reasons.
- [x] P0 Usage accounting separating measured tokens, estimates and overhead.
- [x] P0 Repeated failure signatures with counts and resolution.
- [x] P0 Hook repeated-failure feedback on `PostToolUseFailure`.
- [x] P0 Checkpoints create/list/preview/restore with hash verification and
      traversal protection.
- [ ] P1 Session recovery context (`kernel context --recover --session <id>`)
      combining handoff messages, owned tasks, recent failures and context pack.
- [ ] P1 Quality gates config + `kernel check run` with real execution evidence
      recorded against task completion.
- [ ] P2 Tool output filtering where adapters support result rewriting
      (`modifiedResult` / `overwriteResult`).
- [ ] P2 Duplicate file-discovery reduction heuristics with measured results.
- [ ] P2 Cache-aware context ordering for providers with prompt caching.
- [ ] P2 Checkpoint retention policy and diff summary view.

## Phase 5 — Ecosystem

- [ ] P2 Streamable HTTP MCP transport + OAuth (evaluate `rmcp`/`tokio`).
- [ ] P2 Plugin runtime with explicit permissions (after security review);
      manifests are already validated and trust-gated.
- [ ] P2 Benchmark harness (CLI startup, hook latency, indexing, retrieval,
      storage growth, concurrent sessions) with reproducible methodology; never
      publish unsupported numbers.
- [x] P2 VitePress docs site with navigation for guide, architecture,
      compatibility, security, acceptance, backlog, roadmap and ADRs; CI docs build.
- [ ] P2 Deploy VitePress docs to GitHub Pages via workflow.
- [x] P3 Issue templates (bug report, adapter/capability request) and pull
      request template.
- [ ] P3 Release checklist, signed release artifacts and community governance
      docs.
