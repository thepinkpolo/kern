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
> normal use. See [testing-policy.md](testing-policy.md),
> which was amended on 2026-12-27 to allow small measured runs.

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

### 1. Seamless coexistence as one integrated product — P0 (done in v0.2.0)

> Explicitly rejected: internal module enable/disable registry, module
> toggle/config matrix and profile presets. Keep Kern one integrated product.

- [x] P0 **Coexistence detection:** `kern doctor` + `DoctorReport.coexistence`
  read-only scan of project/home MCP configs (Claude Code, Codex, OpenCode,
  Cursor, Gemini, Cline, Copilot, T3), instruction files, existing hook
  handlers and unrelated memory-MCP names; reports overlaps as info and
  collisions as warnings without exposing server args.
- [x] P0 **Non-colliding namespacing:** fixed `kern` MCP key, `kern_*` tools,
  `kern://` resources, `kern_`/`ses_`/`task_` ids, project-local `.kern/`
  storage and `file:` lock resources; an unrelated server already named `kern`
  is detected before/without overwriting.
- [x] P0 **Coexistence-safe merge:** `kern integrate claude-code --yes`
  validates shapes, preserves unrelated hooks/MCP entries, backs up changed
  files, writes atomically with `.mcp.json` rollback if the settings write
  fails, is idempotent and reports collisions with `complete: false`.
- [x] P0 **Conflict/degraded-mode handling:** unrelated `mcpServers.kern`
  entries are left byte-for-byte untouched, reported in JSON/human output and
  by doctor; token-based hook command detection avoids substring decoys.
- [x] P1 **Tests (no real harness/model calls):** CLI integration tests cover
  preserved unrelated entries, conflict reporting, resolution + idempotent
  merge, invalid-shape refusal, JSON rollback preconditions and doctor
  detection with synthetic configs.
- [ ] P2 Opt-in import/export bridge to/from other memory stores without
  writing third-party stores.

### 2. One-time configuration and automatic daily operation — P0 (done in v0.2.0)

- [x] P0 **One-time setup:** `kern init` + `kern integrate claude-code --yes`
  wires hooks/MCP once (with `--print` preview and optional doctor review);
  manual MCP config for other clients is documented. No module/profile matrix.
- [x] P0 **Automatic incremental refresh:** hooks refresh on `SessionStart`/
  `SessionEnd` (forced) and throttle `UserPromptSubmit`/`Stop`; MCP refreshes
  on open and throttled `kern_context`; configurable `[automation]
  auto_refresh` + `refresh_interval_seconds`; uses the same transaction/export
  path as `kern index`. No watcher daemon.
- [x] P0 **Automatic continuity:** existing hooks inject context/feedback and
  capture failures/audit/session lifecycle; MCP server instructions point
  agents at context, policy checks, recovery and untrusted framing; `Stop`
  lifecycle hook is registered.
- [x] P0 **Self-maintaining health:** `kern doctor` reports stale index counts
  by SHA-256, missing/incomplete lifecycle hooks, integration not wired,
  missing `kern` on PATH for hooks, broken configs, retention/coordination
  drift and conflict/coexistence state with safe remediation text.
- [x] P0 **Invisible by default, explicit when needed:** no background daemon
  or file watcher; automation is lifecycle/hook/MCP invocation scoped,
  fail-open and SQLite-transaction safe. CLI remains for control/audit/debug.
- [x] P1 **Tests:** deterministic hook/MCP/CLI integration tests cover
  SessionStart auto-refresh indexing new files, throttled MCP refresh, fail-open
  malformed input, incomplete/broken config, missing PATH warning and one-time
  merge safety. No real model session required.

### 3. Harness integration reliability — P0/P1 (Claude Code + MCP done; broader adapters pending)

- [x] P0 **Claude Code contract fixture corpus:** documented synthetic payload
  fixtures with provenance notes under
  `crates/adapters/kern-adapter-claude-code/tests/fixtures/` plus contract
  integration tests and response-shape snapshots.
- [ ] P0 **Remaining harness fixtures:** collect documented payload fixtures for
  Codex/Gemini/OpenCode/Cursor/Windsurf/Copilot/Cline/Kilo/Antigravity/T3 with
  version metadata when native adapters land.
- [x] P0 **Deterministic local harness tests:** CLI subprocess tests drive hook
  stdin/stdout/exit codes and MCP legacy+modern stdio handshakes/tool calls;
  adapter contract tests drive documented fixtures. No live model required.
- [ ] P0 **Reusable per-adapter mock drivers:** generalize the Claude Code
  simulator and MCP stdio harness into a new-adapter test kit.
- [x] P0 **Claude Code schema drift detection:** unknown future events normalize
  to recoverable `Error` events, malformed optional fields degrade to defaults,
  unknown fields are ignored, missing discriminants error clearly; doctor
  reports broken JSON/TOML hooks. Per-harness version matrix still pending.
- [x] P0 **Claude Code/MCP failure-semantics tests:** PreToolUse deny/ask/allow,
  payload pass-through, invalid JSON/missing event/unknown event/broken config
  fail open with exit 0/silent stdout, outside-project pass-through, direct
  unknown-adapter error, policy gate timeout/non-zero exit recording, MCP
  invalid params/tool `isError` behavior. Cross-harness/trust-gate matrix
  remains pending with new adapters.
- [x] P0 **Config merge reliability:** strict pre-write validation, backups,
  atomic temp-file/rename writes, cross-file rollback, idempotent re-run,
  conflict reporting and doctor diagnostics for broken/conflicting configs.
  Repair is explicit: re-run integration safely or fix invalid JSON/conflict.
- [ ] P1 **Integration verification states:** separate `doc_verified` /
  `fixture_tested` / `simulated` / `live_verified` metadata in manifests;
  `runtime_tested` remains false until maintainer live evidence exists.
- [x] P1 **Preflight & self-check:** doctor validates PATH executables, config
  syntax, MCP/hook presence, structured hook events, `kern` on PATH for hooks,
  index freshness, automation wiring and coexistence collisions with actionable
  advice.
- [x] P1 **Initial contract fixture format/test kit seed:**
  `tests/fixtures/*.json` + `tests/contract_fixtures.rs` demonstrate the
  contract-test pattern; reusable SDK for future adapters remains to extract.
- [ ] P1 **Pending live verification (maintainer-performed only):** Claude Code
  live hook session (deny/ask/allow + context), Codex live MCP tool call,
  OpenCode live MCP call, T3 MCP host injection. Marked pending until the
  maintainer records results during normal use; never automated with model
  calls.

## v0.3.0 token efficiency work (2026-12-27)

- [x] Silent-by-default hooks, code hints, session handoff, log condensing,
  explicit capture, measured usage per session, reversible integration.
- [x] A/B benchmark with deterministic grading and confidence intervals.
- [ ] P1 Measure with larger models and in interactive sessions; so far only a
  small model at low effort was measured.
- [ ] P2 The MCP server costs about 500 tokens of context per request and the
  measured sessions never used it; consider offering fewer tools.
- [ ] P2 Recognise .NET file writes in PowerShell commands.
- [ ] P2 `git push --help` asks for approval although it is harmless.
- [ ] P2 Native adapters for Codex and OpenCode.

## v0.2.0 production-readiness work (2026-12-20)

- [x] **Measured usage ingestion:** `kern usage record` (input/output/measured
  tokens, source/details redaction, session validation, audit) and MCP
  `kern_record_usage`; measured tokens stay separate from estimated context
  savings; invalid/mismatched totals and negative values are rejected.
- [x] **Session recovery packs:** `kern context --recover --session <id>` and
  MCP `kern_recover_session` combine redacted session identity, handoff
  messages, owned open tasks, unresolved failures and a budgeted context pack
  inside a framing-safe `<kern-recovery>` envelope.
- [x] **Quality gates:** `[checks]` config with `[[checks.gates]]`,
  `kern check run [--gate] [--task] [--session]` with bounded timeout/process
  cleanup, redacted/digested output summary and audit record; `kern check
  list`; schema v3 `check_runs`; optional completion gate requiring current
  passing runs per configured gate for CLI and MCP task completion.
- [x] **Dogfooding:** `.kern/` initialized in this repository with tracked
  safe config (automation + required fmt/clippy/test gates + harness approval
  rules), critical testing/coexistence/product knowledge, and local task
  evidence; reversible with `kern uninstall`; generated state remains ignored.
- [ ] **Automatic transcript parsing:** harness-specific transcript readers to
  populate measured usage without explicit wrapper calls (not implemented; no
  live session format assumptions were tested).
- [ ] **Broader field validation:** long-term multi-project data, real macOS/
  Linux install interactions, additional native hook adapters.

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
- [x] P0 `kern-core`: config (global/project, automation, checks), paths, registry, domain models.
- [x] P0 `kern-storage`: SQLite schema v3 (v1→v2 derived-owner migration,
      v2→v3 `check_runs`), FTS5, repositories, concurrency/migration tests.
- [x] P0 `kern-protocol`: versioned event envelope, capability registry, tool mapping.
- [x] P0 `kern-security`: redaction, sensitive paths, untrusted framing.
- [x] P0 `kern-sdk`: plugin manifest validation and trust evaluation.
- [x] P0 `kern-audit`: record helper, summary, JSONL export, retention pruning.
- [x] P0 `kern-project`: init, scan/index, automatic refresh, reconstruction
      baseline, exports, checkpoints and previewable restore.
- [x] P0 `kern-context`: ranked budgeted context pack, critical-rule guarantee,
      usage accounting.
- [x] P0 `kern-coordination`: sessions, tasks, handoffs, locks, messages,
      failure detection, health/conflict detection.
- [x] P0 `kern-adapter-claude-code`: hook schema normalization + output builders.
- [x] P0 `kern-mcp`: dual-era MCP stdio server with tools and resources.
- [x] P0 `kern-doctor`: read-only diagnostics (harnesses, hooks, hook command
      PATH resolution, config, stale knowledge/index freshness, automation
      wiring, coexistence/MCP conflicts, policy enforcement gaps, coordination,
      plugins, checkpoints).
- [x] P0 `kern-cli`: init, doctor, status, index, export, sessions, tasks,
      context (including `--recover`), knowledge, policies, locks, audit, usage
      (including `record`), check, failures, messages, checkpoint, restore,
      plugins, integrate, mcp, hook, uninstall. Human + `--json` output;
      scriptable policy/check exit codes.
- [x] P0 Initialize an existing project without Git without modifying source;
      local knowledge persists across processes; projects stay isolated.
- [x] P0 Reversible uninstall (preview + `--yes`, optional `--purge-home`).
- [x] P0 22 CLI integration tests covering the initial acceptance criteria,
      audit hardening and v0.2.0 workflows (redaction, config safety, purge
      safety, quality gates, usage/recovery, fail-open hooks/auto-refresh).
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
- [x] P1 Session recovery context (`kern context --recover --session <id>`)
      combining handoff messages, owned tasks, recent failures and context pack,
      plus MCP `kern_recover_session`.
- [x] P1 Quality gates config + `kern check run` with real execution evidence
      recorded against task completion (schema v3 `check_runs`, `check list`,
      optional completion gate.
- [x] P1 Measured usage ingestion (`kern usage record` and MCP
      `kern_record_usage`) separated from context estimates.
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
