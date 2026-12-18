# Prioritized Implementation Backlog

> Living backlog. Priorities: **P0** blocks the first functional milestone,
> **P1** completes the Phase 1–2 foundation, **P2** Phase 3 protection and
> coordination depth, **P3** Phase 4–5 ecosystem and efficiency. Items are
> small enough to map to atomic commits. `[x]` means implemented and tested in
> this repository; `[ ]` means not yet implemented.
>
> **Testing constraint (2026-12-18, applies to all future work):** no real AI
> model/API requests, no subscription/credit/token consumption, no automatic
> model sessions. Automated and agent-run verification must use mocks,
> fixtures, simulations and local deterministic checks. Live model-session
> checks are explicitly *pending* and performed only by the maintainer during
> normal use. See [testing-policy.md](testing-policy.md).

## Product principles (recorded 2026-12-18)

1. **One integrated product.** Kern stays a single coherent product; its
   features are not split into independently toggled sub-products. Do not add
   internal module enable/disable matrices, capability-profile combinatorics or
   decomposition that makes features feel disconnected.
2. **Coexistence through low-complexity integration.** Play well with existing
   memory, hook and coordination systems by detecting, preserving and
   namespacing safely — not by creating configuration complexity or rewriting
   other systems' data.
3. **One-time setup, then automatic operation.** After installing and
   configuring Kern once, developers should not have to keep running manual
   `kern` commands during normal development. Kern should work as invisibly as
   possible inside the normal harness/dev flow; manual CLI remains for explicit
   control, auditing and troubleshooting, not as the everyday path.
4. **Priority order:** automation, reliability, harness compatibility and
   seamless coexistence with existing systems. When trade-offs appear:
   invisible reliable automation > manual CLI rituals; integrated behavior >
   optional module matrices; proven compatibility > speculative flexibility.
5. **Honest, non-destructive engineering.** No fabricated capabilities or
   results, no overwriting user configs/source, no interference without consent.
   Simplicity is preferred over unnecessary engineering complexity.

## Next priorities (updated 2026-12-18)

### 1. Seamless coexistence as one integrated product — P0

> Explicitly rejected: internal module enable/disable registry, module
> toggle/config matrix and profile presets. Keep Kern one integrated product.

- [ ] P0 **Coexistence detection:** read-only detection of existing memory
  systems, instruction files, MCP servers, hooks and lock/coordination
  conventions (Claude Code/Codex/OpenCode/T3 configs, project files, other
  memory stores) and report overlaps/conflicts in `kern doctor`.
- [ ] P0 **Non-colliding namespacing:** ensure Kern's MCP server key, tool and
  resource names, session ids and lock resources do not collide with existing
  memory/hook MCP servers or coordination conventions; detect duplicate
  tool/server names before integration writes.
- [ ] P0 **Coexistence-safe integration:** `kern integrate` detects and
  preserves existing hooks/MCP entries, merges atomically with backups and
  rollback, never overrides another memory system's data, and supports a
  read-only conflict report plus opt-in import/export bridge without writing
  third-party stores.
- [ ] P0 **Conflict/degraded-mode handling:** when another system already owns a
  hook, MCP server name or project convention, Kern reports the conflict and
  degrades gracefully instead of overwriting or fighting it.
- [ ] P1 **Tests (no real harness/model calls):** local fixture/simulator tests
  with existing memory/hook/MCP configurations proving configs are preserved
  byte-for-byte where required, merges are idempotent/reversible and conflicts
  are reported before any write.

### 2. One-time configuration and automatic daily operation — P0

- [ ] P0 **Install/configure once:** a guided one-time setup wires the
  supported harness integration (hooks/MCP/instruction wiring where supported)
  so normal work automatically gets relevant context, policy checks, failure
  feedback and session/task tracking without routine manual `kern` invocations.
- [ ] P0 **Automatic incremental refresh:** project knowledge/index/exports stay
  current through automatic triggers (hook events, session lifecycle,
  lightweight watcher/WAL-safe refresh or scheduled-on-demand refresh) without
  requiring the user to run `kern index` manually.
- [ ] P0 **Automatic continuity:** context is injected on session/prompt events
  via configured hooks where supported; MCP-only harnesses get a clear
  automatic-use instruction so agents use Kern without user reminders; handoff,
  failure and audit capture happen from normal events automatically.
- [ ] P0 **Self-maintaining health:** `kern doctor` detects missing/broken/
  inactive automation (uninstalled hook, stale config, disabled integration,
  unresolved binary path) and proposes a safe, previewable one-step repair.
- [ ] P0 **Invisible by default, explicit when needed:** no mandatory background
  daemon where avoidable; any background/watcher helper is opt-in or lifecycle-
  scoped, low-overhead and concurrency-safe. Manual commands remain available
  for control/debugging but are not the primary workflow.
- [ ] P1 **Tests:** deterministic integration tests simulate harness sessions,
  file changes and repair flows locally (no model calls) and assert zero manual
  `kern` commands are needed after one-time setup for context retrieval,
  refresh, policy evaluation, failure tracking and audit.

### 3. Harness integration reliability — P0/P1

- [ ] P0 **Harness contract fixture corpus:** collect documented payload
  fixtures for Claude Code/Codex/Gemini/OpenCode/Cursor/Windsurf/Copilot/
  Cline/Kilo/Antigravity/T3 shapes with version metadata and provenance; no
  real model sessions required.
- [ ] P0 **Local harness simulators (mock drivers):** deterministic scripts
  that emulate hook stdin/stdout, exit codes, MCP handshake/tool calls, config
  loading and failure modes for each adapter; used by CI instead of live
  models.
- [ ] P0 **Hook schema drift detection:** unknown events/fields degrade safely
  and are recorded/doctor-reported; fixture compatibility matrix per harness
  version; snapshot tests for response shapes.
- [ ] P0 **Failure-semantics test matrix:** verify blocking/ask/pass-through and
  fail-open vs fail-closed behavior per harness docs (timeouts, invalid JSON,
  non-zero exits, trust gates, Windows shell differences).
- [ ] P0 **Config merge reliability:** atomic merge/rollback, strict type/shape
  validation, backups, idempotent re-run, repair command and doctor diagnostics
  for partially merged or conflicting hook/MCP configs.
- [ ] P1 **Integration verification states:** separate
  `doc_verified` / `fixture_tested` / `simulated` / `live_verified` (with
  maintainer sign-off and date) in capability manifests; registry
  `runtime_tested` only set from explicit live evidence provided by the
  maintainer.
- [ ] P1 **Preflight & self-check:** `kern doctor` validates installed harness
  binary availability, config paths, merge health, MCP config shape, hook
  command resolution and advice for degraded modes.
- [ ] P1 **Adapter SDK/test kit:** reusable contract-test harness and fixture
  format so new harness adapters must pass the same reliability suite.
- [ ] P1 **Pending live verification (maintainer-performed only):** Claude Code
  live hook session (deny/ask/allow + context), Codex live MCP tool call,
  OpenCode live MCP call, T3 MCP host injection. Marked pending until the
  maintainer records results during normal use; never automated with model
  calls.

## Phase 0 — Research and architecture

- [x] P0 Research official integration mechanisms for 14 target harnesses
      (2026-12-18) and record verified vs unverified capabilities.
- [x] P0 Produce architecture proposal, security/privacy model and ADRs 0001–0006.
- [x] P0 Evaluate dependencies, licenses, MSRVs and FTS5 bundling behaviour.
- [x] P0 Define initial milestone acceptance criteria and verification plan.
- [x] P0 Repository initialization and governance plan (`docs/repository-plan.md`).
- [ ] P1 Re-verify capability matrix before each release (quarterly or on
      harness major release); update `checked_on`.

## Phase 1 — Functional foundation

- [x] P0 Rust workspace and cross-platform CI workflow (fmt, clippy, tests,
      release build, docs build).
- [x] P0 `kern-core`: config (global/project), paths, registry, domain models.
- [x] P0 `kern-storage`: SQLite schema v2 (v1→v2 derived-owner migration), FTS5,
      repositories, concurrency/migration tests.
- [x] P0 `kern-protocol`: versioned event envelope, capability registry, tool mapping.
- [x] P0 `kern-security`: redaction, sensitive paths, untrusted framing.
- [x] P0 `kern-sdk`: plugin manifest validation and trust evaluation.
- [x] P0 `kern-audit`: record helper, summary, JSONL export, retention pruning.
- [x] P0 `kern-project`: init, scan/index, reconstruction baseline, exports,
      checkpoints and previewable restore.
- [x] P0 `kern-context`: ranked budgeted context pack, critical-rule guarantee,
      usage accounting.
- [x] P0 `kern-coordination`: sessions, tasks, handoffs, locks, messages,
      failure detection, health/conflict detection.
- [x] P0 `kern-adapter-claude-code`: hook schema normalization + output builders.
- [x] P0 `kern-mcp`: dual-era MCP stdio server with tools and resources.
- [x] P0 `kern-doctor`: read-only diagnostics (harnesses, hooks, config,
      stale knowledge, policy enforcement gaps, coordination, plugins, checkpoints).
- [x] P0 `kern-cli`: init, doctor, status, index, export, sessions, tasks,
      context, knowledge, policies, locks, audit, usage, failures, messages,
      checkpoint, restore, plugins, integrate, mcp, hook, uninstall. Human +
      `--json` output; scriptable policy exit codes.
- [x] P0 Initialize an existing project without Git without modifying source;
      local knowledge persists across processes; projects stay isolated.
- [x] P0 Reversible uninstall (preview + `--yes`, optional `--purge-home`).
- [x] P0 18 CLI integration tests covering the initial acceptance criteria and
      audit hardening (redaction, custom patterns, config safety, purge safety).
- [x] P1 First integration path: Claude Code hooks + MCP config generation/merge
      with backups; hook payload/runner tests; generated config includes
      `PostToolUseFailure`.
- [x] P1 Live MCP connection verified against Claude Code 2.1.352 in an isolated
      config (`claude mcp list` → `kern ... Connected`, 2026-12-18).
- [x] P1 Config parsing verified for Codex 0.179.0 (`codex mcp list`) and
      OpenCode 2.6.3 (`opencode debug config`); live tool invocation not done.
- [x] P1 Prebuilt install scripts (no Rust required; checksum verification,
      tamper rejection, uninstall, `--from-source`) and install documentation;
      local download-flow verified against a packaged Windows release asset.
- [ ] P1 Live end-to-end hook execution smoke test inside a real Claude Code
      session; then mark `runtime_tested: true` for the hook adapter and record
      the environment/version. (Acceptance criterion 6 currently partially verified.)
- [ ] P1 Add adapter for Codex hooks (normalize `PreToolUse`/`PostToolUse`/
      `SessionStart`/`UserPromptSubmit`/`Stop`; trust caveats in docs).
- [ ] P1 Add dedicated adapters for Gemini CLI, OpenCode, Cursor, Windsurf,
      Antigravity, Cline, Kilo Code from verified payload shapes, each with
      contract tests and honest capability flags.
- [x] P1 `kern integrate claude-code --yes` merges `.claude/settings.json`
      and `.mcp.json` safely with backups and idempotency; `--print` for manual
      setup.
- [x] P1 Release workflow (`.github/workflows/release.yml`) and packaging
      scripts for Linux x86_64/aarch64, macOS x86_64/arm64 and Windows x86_64
      with per-asset checksums and combined `SHA256SUMS.txt`.
- [x] P1 Publish `v0.1.0` tagged GitHub Release with Linux x86_64/aarch64,
      macOS x86_64/arm64 and Windows x86_64 assets + checksums (run
      50281089908); verified public Windows installer and CI Linux prebuilt
      installer smoke against packaged assets.
- [ ] P2 Manually run the public prebuilt installer on real macOS/Linux
      machines (CI covers Linux download/verify/install; macOS assets are
      published but not executed in these local checks).

## 2026-12-18 audit hardening (completed)

- [x] Rebrand to Kern / `kern` / `.kern` / `KERN_HOME` / `kern://` across code,
      crates, docs, scripts, snapshots and tests.
- [x] Redact secrets in audit subjects/details, failure commands, policy check
      audits, task text/evidence, messages, knowledge source/tags, MCP
      outputs and exports; honor custom redaction patterns everywhere.
- [x] Protect absolute paths against policy bypass; harden command
      normalization (wrappers, quotes, substitutions, git options, rm flags).
- [x] Atomic conditional task transitions, transactional handoff, atomic
      session registration, registry lock, transactional refresh, atomic
      exports and checkpoint restore with stale/missing/symlink checks and
      rollback; scan refuses symlink escapes.
- [x] Explicit derived-knowledge ownership (`owner = 'kern'`) with schema v2
      migration so manual verified/inferred knowledge survives indexing.
- [x] Structured Claude Code PreToolUse hook detection in doctor.
- [x] Budget closing-tag reservation and signed net token-savings accounting
      (no overhead double-count) with measured benchmark harness and results.
- [x] Safe `--purge-home` (known files only, unrelated files preserved); init no
      longer creates machine-level config.toml; integrate validates shapes
      before writing with atomic writes and collision-proof backups.

## Phase 2 — Project intelligence

- [x] P0 Incremental file indexing by SHA-256; stale marking/removal handling.
- [x] P0 Manifest parsing (Cargo, npm, pyproject, go.mod, requirements).
- [x] P0 Provenance + source + freshness fields on every knowledge entry.
- [x] P0 Human-readable Markdown exports + portable `knowledge.json`.
- [x] P0 FTS5 knowledge retrieval with safe query escaping.
- [x] P0 MCP resources (7) exposing overview/architecture/decisions/status/
      policies/knowledge/tasks.
- [ ] P1 `kern knowledge import FILE` for `knowledge.json` with untrusted
      provenance review and dry-run diff.
- [ ] P2 Optional transcript/session-history import with explicit user
      permission, stored as `imported_untrusted` data with secret redaction and
      never used as policy input.
- [ ] P1 Optional Git history indexing via `gix` (commit summaries, then/why
      provenance, never invented) behind a feature/flag.
- [ ] P1 Tree-sitter symbol index (functions, types, modules) for source-aware
      retrieval; benchmark build cost first.
- [ ] P1 Docs/knowledge gap suggestions (`kern knowledge gaps`).
- [ ] P2 Knowledge conflict detection (verified fact vs inferred contradiction).
- [ ] P2 Richer manifest parsers (Gradle, Maven, .NET, Ruby, PHP, Swift,
      Elixir, Dart) beyond presence facts.

## Phase 3 — Protection and coordination

- [x] P0 Policy engine with protected paths, restricted/approval commands,
      dependency restrictions, explicit rules, deterministic precedence.
- [x] P0 Policy config validation and rule explanations.
- [x] P1 Policy hardening: project-root relativization for absolute paths,
      hardened command normalization heuristics, structured hook detection in
      doctor, audit redaction (guardrail, not a complete shell sandbox).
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
- [ ] P2 Unified `kern prune` combining audit/usage/session retention,
      expired locks and checkpoint retention (currently `kern audit prune`
      covers audit, usage and ended sessions; `kern locks expire` covers locks).

## Phase 4 — Efficiency and continuity

- [x] P0 Context budget with critical rules never omitted.
- [x] P0 Relevance ranking + freshness + max items + omitted reasons.
- [x] P0 Usage accounting separating measured tokens, estimates and overhead.
- [x] P0 Repeated failure signatures with counts and resolution.
- [x] P0 Hook repeated-failure feedback on `PostToolUseFailure`.
- [x] P0 Checkpoints create/list/preview/restore with hash verification,
      traversal/symlink protection, stale-preview and missing-blob refusal,
      atomic writes and rollback.
- [x] P1 Signed context savings estimate net of framing overhead, closing-tag
      budget reservation, corrected usage summary (no double deduction).
- [x] P1 Reproducible benchmark harness (`benchmarks/benchmark.py`) and measured
      results/methodology (`docs/benchmarks.md`, `docs/benchmarks-results.json`).
- [ ] P1 Session recovery context (`kern context --recover --session <id>`)
      combining handoff messages, owned tasks, recent failures and context pack.
- [ ] P1 Quality gates config + `kern check run` with real execution evidence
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
- [ ] P2 Expanded benchmarks (concurrent sessions, lock contention, large
      repositories, cross-platform comparison, storage growth over time); the
      basic harness and first measured results are complete.
- [x] P2 VitePress docs site with navigation for guide, architecture,
      compatibility, security, acceptance, backlog, roadmap and ADRs; CI docs build.
- [ ] P2 Deploy VitePress docs to GitHub Pages via workflow.
- [x] P3 Issue templates (bug report, adapter/capability request) and pull
      request template.
- [ ] P3 Release checklist, signed release artifacts and community governance
      docs.
