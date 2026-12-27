# Kern Architecture

> Status: Phase 0 proposal, revised with Phase 1 implementation evidence (2026-12-18).
> This document describes how Kern is put together, why the boundaries exist,
> and which guarantees each layer actually provides.

## 1. Vision in one paragraph

Kern is the infrastructure layer between AI coding agents and a software
project. Models, harnesses and providers change; a project's verified knowledge,
rules, operational history and working continuity should not. Kern stores that
state locally, exposes it through portable interfaces (CLI, hooks, MCP), and
coordinates multiple agents without depending on any single vendor.

Core philosophy: **Any project. Any agent. Any harness. Any development stage.**
Remember. Protect. Coordinate. Optimize.

## 2. Design principles that shaped the implementation

| Principle | Architectural consequence |
| --- | --- |
| Local-first, no mandatory cloud | Everything works against a per-project SQLite file; no network calls are made by Kern itself. |
| Harness-agnostic | A normalized event protocol and a capability registry sit between harness adapters and Kern modules. Nothing in core knows about a specific vendor. |
| Honest capabilities | Adapters declare `Supported` / `Partial` / `Unsupported` / `Unknown`. Policies are enforced only where a blocking mechanism exists; elsewhere they are explicitly advisory. |
| Provenance is first-class | Every knowledge item carries how it was obtained (`verified_fact`, `inferred`, `user_confirmed`, `unknown`, `imported_untrusted`), its source, observation timestamp and optional confidence. |
| Never fabricate | Reconstruction derives facts only from observable project sources. Missing history is recorded as `unknown`, not reconstructed. |
| Untrusted content stays data | Imported transcripts, external documents and agent-submitted notes cannot modify policies or become critical rules. |
| Reversible by default | `kern init` only creates files under `.kern/`; `kern uninstall` removes them and the registry entry without touching application source. |
| One small native binary | Synchronous Rust, no background daemon or file watcher; automatic refresh is lifecycle/hook/MCP-invocation scoped. |

## 3. Workspace layout

Kern is a Cargo workspace. Crates exist only where a real boundary exists.

```
kern/
├── crates/
│   ├── kern-core        # identity, config, paths, models, registry
│   ├── kern-storage     # SQLite + FTS5 schema and repositories
│   ├── kern-protocol    # versioned events, capability registry, tool mapping
│   ├── kern-security    # redaction, path classification, untrusted framing
│   ├── kern-policy      # deterministic rule evaluation
│   ├── kern-sdk         # declarative plugin manifests + trust evaluation
│   ├── kern-audit       # audit summaries, retention, JSONL export
│   ├── kern-project     # init, reconstruction, indexing, exports, checkpoints
│   ├── kern-context     # budgeted, ranked context packs + usage accounting
│   ├── kern-coordination# sessions, tasks, handoffs, locks, messaging, health
│   ├── kern-doctor      # read-only diagnostics
│   ├── kern-mcp         # dual-era MCP stdio server
│   ├── kern-cli         # the `kern` binary
│   └── adapters/
│       └── kern-adapter-claude-code  # Claude Code hook schema + outputs
├── docs/                  # architecture, ADRs, compatibility, VitePress site
├── .github/workflows/     # cross-platform CI, docs build
├── tests/                 # workspace-level fixtures (if needed)
└── benchmarks/            # benchmark harnesses (added when measured)
```

Dependency direction is strictly acyclic:

```
kern-core
  ├─ kern-storage
  │    ├─ kern-project ── kern-security
  │    ├─ kern-context ── kern-security
  │    ├─ kern-coordination
  │    ├─ kern-audit
  │    └─ kern-doctor
  ├─ kern-security
  ├─ kern-policy
  ├─ kern-protocol ── kern-adapter-claude-code
  └─ kern-sdk
kern-mcp ── project, context, coordination, policy, security, protocol
kern-cli ── everything
```

### Why these boundaries

- **core vs storage**: domain types and configuration do not depend on SQLite, so
  policy, protocol and security can be tested without a database.
- **security before policy**: redaction and untrusted framing are reusable
  primitives; the policy engine only evaluates trusted configuration.
- **protocol only depends on core**: adapters can normalize events without
  pulling in storage or policy. Mapping a normalized `PreToolUse` event to a
  policy `Action` is a small explicit step in the hook runner.
- **project owns analysis**: scanning, manifest parsing, reconstruction, exports
  and checkpoints are one cohesive concern; MCP and CLI reuse its renderers
  instead of duplicating knowledge logic.
- **doctor is read-only**: it opens the database read-only, never migrates, and
  reports what it finds without repairing silently. Repairs are explicit CLI
  commands.

## 4. On-disk data model

### Project level (`<project>/.kern/`)

```
.kern/
├── config.toml          # developer-owned settings, automation, policies & checks (safe to commit)
├── .gitignore           # generated; excludes state/, checkpoints/, backups/, *.db etc. by default
├── state/
│   └── kern.db          # authoritative SQLite database (WAL); private operational data
├── exports/             # generated Markdown + knowledge.json (portable, may be committed by choice)
├── backups/             # harness config backups created by integrate (private, protected by default)
├── checkpoints/<id>/    # optional snapshots: manifest.json + files/
└── plugins/<name>/      # declarative plugin manifests (kern-plugin.toml)
```

Rules:

1. **Authoritative data is SQLite**; Markdown exports are derived and say so in
   their header.
2. **Portable vs private**: `config.toml` and generated exports are designed to
   be shareable. The database contains sessions, tasks, locks, messages, audit
   records and transcripts-like operational history, so `.kern/.gitignore`
   excludes `state/` and `checkpoints/` by default. Kern never edits the
   project's root `.gitignore`.
3. **Machine level** (`~/.kern`, override `KERN_HOME`) holds only
   `config.toml` (redaction and plugin trust defaults) and `registry.json`
   (convenience index of initialized projects). Losing the registry never loses
   project data; project knowledge always lives with the project.

### SQLite schema (version 3)

- `knowledge` — id, kind, title, content, provenance, source, source_path,
  confidence, critical, tags, observed_at, valid_until, created_at, updated_at,
  content_hash, stale, owner.
- `knowledge_fts` — FTS5 virtual table (`unicode61 remove_diacritics 2`,
  prefix-indexed per query token) kept in sync by triggers. Search escapes every
  token, so arbitrary user text cannot inject FTS syntax.
- `indexed_files` — incremental index: path, SHA-256, size, mtime, language,
  category, line count, summary, last_indexed_at.
- `sessions`, `tasks`, `task_dependencies`, `locks` (composite key
  `(resource, session_id)` supporting shared holders), `messages`.
- `audit` — append-only structured records with outcome and matched policy rule.
- `usage_events` — measured tokens, estimated tokens saved, bytes returned and
  Kern overhead kept in separate columns.
- `failures` — normalized failure signatures with repeat counts and resolution.
- `check_runs` (v3) — local quality-gate evidence: gate, redacted command,
  status (`passed`/`failed`/`timed_out`), exit code, duration, output digest,
  redacted summary, optional task/session ids. `meta` stores project identity
  and the throttled automatic-refresh timestamp.

Migrations use `PRAGMA user_version` (v2 marks legacy reconstruction-derived
knowledge with an explicit `owner = 'kern'`; v3 adds `check_runs`; v4 adds `symbols`,
`session_injections` and `session_state`). A database
newer than the binary is rejected with a clear error instead of being modified.
WAL mode is configured after the 5-second busy timeout so concurrent processes
wait instead of failing; multi-step writes use immediate transactions or
conditional single-statement updates.

## 5. Universal Hook Protocol

`kern-protocol` defines a versioned (`1.0`) event envelope:

- `schema_version`, `id`, `ts`, `harness`, optional harness `session_id`, `event`.
- Event types: `session_start`, `session_end`, `user_prompt_submit`,
  `pre_tool_use`, `post_tool_use`, `pre_compact`, `stop`, `notification`,
  `error`, `task_update`, `file_changed`.
- `tool_action(tool, input)` maps common tool names (across harnesses) to
  policy actions: shell tools → `command`, write/edit tools → `file_write`,
  delete tools → `file_delete`, deploy tools → `deploy`. Unknown/read-only/MCP
  tools return `None` and are not guessed.

Adapters translate harness-specific JSON into this envelope and translate
Kern decisions back into harness-specific output. The first implemented
adapter is Claude Code (`kern-adapter-claude-code`), covering its hook input
and `PreToolUse` JSON output shape. Other harness manifests exist in the
capability registry with their actual verified mechanisms and caveats.

The hook runtime (`kern hook <adapter>`) is a pure pipeline:

```
stdin JSON → adapter normalize → policy evaluate (if tool action)
          → audit/usage/failure recording → adapter response JSON → exit
```

Blocking happens only when the harness is documented to block. On events the
harness cannot block (e.g. `PostToolUse`), Kern records feedback and returns
context, never claiming prevention.

## 6. Project intelligence and reconstruction

Initialization of an existing project (with or without Git) produces a verified
baseline from observable sources only:

- Project identity from directory/config/manifests.
- Language counts from the indexed file set.
- Manifest facts parsed from `Cargo.toml`, `package.json`, `pyproject.toml`,
  `go.mod`, `requirements*.txt`, etc. (names, versions, declared dependencies).
- Test signals (test files and lightweight test markers), documentation files,
  agent configuration presence, CI/deployment/schema files.
- Git metadata read directly from `.git` without spawning git or pulling a
  heavy Git library: branch, HEAD hash and worktree flag only. Commit history
  is not summarized or invented in Phase 1.
- Inferred layout map and primary language with confidence ≤ 0.9 and
  `inferred` provenance.
- Explicit `unknown` entries for every material gap (no Git history, no docs,
  no tests, no manifest, unreadable manifest).

Staleness: each file-derived entry carries `source_path`. When a file changes,
its derived entries are replaced; when a file disappears, entries become
`stale` rather than silently vanishing. User-confirmed entries are never
invalidated automatically. Derived global entries (identity, language summary,
gaps) are rebuilt idempotently so refreshes do not duplicate them.

Automatic refresh (`[automation] auto_refresh`, default on) uses the same
incremental path without a daemon: Claude Code `SessionStart`/`SessionEnd`
force refresh, `UserPromptSubmit`/`Stop` refresh when
`refresh_interval_seconds` elapsed, and MCP refreshes on server open and
throttled `kern_context` calls. A refresh failure is fail-open for hook/MCP
callers and logged to stderr.

Secret and binary files are skipped by the indexer; sensitive paths
(`.env`, keys, credentials) never have their contents read for indexing.
Generated text passes through the redactor as defense in depth.

## 7. Context intelligence and token accounting

`kern-context` builds a context pack under a token budget:

1. **Critical rules are loaded first from trusted entries and never dropped**,
   even when they alone exceed the budget. Only verified facts or
   user-confirmed knowledge can be critical (enforced in storage).
2. Candidates are fresh (non-stale) entries. When a query is provided, FTS5
   relevance orders them; otherwise kind weights apply. Scores combine
   relevance, kind retrieval weight, provenance factor and a freshness penalty.
3. Imported untrusted entries are only considered when they match the query,
   are capped, and are always wrapped by `<untrusted>` framing. They can never
   appear in the critical section.
4. Items are added greedily while the rendered pack stays within
   `context.max_tokens` (and `context.max_items`); items that do not fit are
   reported as omitted with a reason. Smaller later items may still fit.
5. Kern's own framing/header bytes are counted as overhead and included in
   the estimated token total; budget checks reserve the closing tag so
   non-critical packs stay within budget. `estimated_tokens_saved` is the
   **signed** difference between a compact baseline dump and the rendered pack
   (net of framing and metadata) and can be negative when a generous budget
   includes verbose attribution lines for a small knowledge base. Inefficiency
   is reported rather than clamped. `measured_tokens` is only populated when a
   harness integration or wrapper reports real usage via `kern usage record` or
   MCP `kern_record_usage`; `kern usage sessions` reads local Claude Code transcripts on request.

Session recovery (`build_recovery_pack`) combines redacted session metadata,
recent handoff messages, owned open tasks, unresolved failure signatures and a
normal context pack in a framing-safe `<kern-recovery>` envelope. Missing
sessions and missing CLI `--session` are errors.

## 8. Policy, security and enforcement boundaries

The policy engine is pure and deterministic over trusted TOML configuration:

- Built-in lists: protected paths (writes/deletes denied), restricted commands
  (denied), approval commands (require approval), restricted dependencies.
- Explicit rules: action kind or `*`, optional glob target, effect `deny` /
  `require_approval` / `allow` / `audit`.
- File targets are normalized and relativized against the project root so
  absolute paths cannot bypass protected-path globs.
- Commands are matched against quote-aware segments (`&&`, `||`, `;`, `|`,
  background `&`, newlines), extracted `$(...)`/backtick substitutions, wrapper
  prefixes (`sudo`, `env`, `timeout`, `xargs`, shells `-c`, ...), executable
  basenames, normalized `git` global options and canonical destructive `rm`
  flag/target combinations. This is a hardened heuristic, not a full shell
  parser; obfuscated commands remain a documented limitation.
- Precedence: **deny > require_approval > allow**; audit-only matches leave the
  action allowed but flagged. Reasons list every matched rule. Policy targets
  and decision details are redacted before audit storage.

Enforcement is a separate, adapter-declared property. The doctor reports when
policies exist without a blocking-capable hook configuration; it only counts a
valid Claude Code settings file containing a `PreToolUse` command handler that
invokes `kern hook claude-code` (token-based command detection, the one blocking
adapter implemented), not config substrings. It also reports lifecycle hook
completeness, PATH resolution for `kern`, index freshness, automation wiring,
coexisting instruction/hook/MCP systems and an unrelated `kern` MCP name
collision. Cooperative locks are explicitly advisory and expire by TTL; they
are not OS security boundaries.

Config coexistence is deliberately simple: fixed namespaces (`kern` MCP key,
`kern_*` tools, `kern://` resources, project-local `.kern/`), read-only
detection, and conflict-safe integration that preserves existing entries,
backs up, writes atomically and rolls back partial cross-file writes. There is
no internal module-toggle matrix or per-surface gating.

Trust boundaries:

- Trusted: Kern binary, developer-written config files, explicit CLI actions.
- Semi-trusted: harness hook payloads (treated as event data, not policy).
- Untrusted: transcripts, external documents, repository content, agent-added
  notes; rendered as data, redacted, never used to alter policies.

See [security-model.md](security-model.md).

## 9. Coordination

- Sessions register with harness, optional external id, cwd and worktree.
  Re-registering the same external id resumes the session. Heartbeats drive
  stale-session diagnostics.
- Tasks carry owner, status, priority, declared files, dependencies and
  completion evidence. Completion requires non-empty evidence and no unfinished
  dependencies. Cycles are rejected. Exact-title duplicates among non-terminal
  tasks are refused unless explicitly allowed; overlapping declared files are
  reported and recorded in audit.
- Task state transitions are atomic conditional updates; handoff transfers
  ownership and writes the structured handoff message in one transaction.
- Session registration is insert-if-absent for `(harness, external_id)` so
  concurrent hooks for a new harness session do not create duplicates.
- Locks support shared/exclusive modes, conflict messages naming holder and
  expiry, renewal, forced release and automatic expiry reaping.
- Messages are project-scoped, support direct and broadcast delivery, and direct
  messages can only be marked read by the recipient.
- Repeated failures are normalized (digits collapsed) into signatures with
  counts, so agents can see "this failed 4 times before".
- Usage is project-scoped and retained by configurable retention. Audit records
  are append-only within the project database and exported as JSONL on demand.
- Local quality gates execute developer-configured commands under a bounded
  timeout, persist `check_runs` evidence and optionally require current passing
  runs before task completion (`verify_task_completion_gate`). Measured usage
  ingestion is validated and kept separate from estimates.

## 10. MCP server

`kern mcp` exposes Kern over stdio using newline-delimited JSON-RPC 2.0.
The MCP ecosystem is mid-transition, so the server is **dual-era**:

- Modern stateless era `2026-07-28`: `server/discover`, per-request `_meta`
  version/capabilities, `resultType: "complete"`, server info in result `_meta`,
  unsupported version error `-32022`.
- Legacy handshake era `2025-11-25`: `initialize`, `notifications/initialized`,
  `ping`.

16 tools (`kern_context`, `kern_recover_session`, `kern_search_knowledge`,
`kern_add_knowledge`, `kern_status`, task/message tools, `kern_check_policy`,
`kern_report_failure`, `kern_record_usage`) and 7 resources
(`kern://project/...`) cover context packs, recovery, knowledge, tasks,
messages, policies, failures and measured usage ingestion. Knowledge added via
MCP is always stored as `imported_untrusted` data, redacted and never critical;
search hits for untrusted entries are wrapped in `<untrusted>` framing. Results
are data; instructions point agents at context, recovery, policies and
untrusted framing. The server refreshes automatically on open and throttled
context calls. It was live-connected to Claude Code 2.1.352 in an isolated
config on 2026-12-18; other clients are not yet live-verified (see
compatibility matrix).

## 11. Crash safety, reversibility and failure behaviour

- SQLite transactions and conditional updates protect multi-step mutations
  (task+dependencies, lock acquisition, task claim/release/complete/handoff,
  session registration, index refresh). Ledger failures roll back.
- Registry writes use a home-directory lock plus collision-proof temp file +
  rename, so concurrent `kern init` runs do not lose entries.
- Index refresh writes exports atomically after the database commit.
- Project scans refuse symlink/reparse escapes; checkpoint restore verifies
  current hashes before writing, writes per-file atomically and rolls back
  partial writes on failure.
- Restore requires a preview and explicit confirmation; paths in manifests are
  validated against traversal and verified by SHA-256 before writing. Extra
  files created after a snapshot are never deleted by restore.
- Uninstall removes only `.kern/` inside the project and the registry entry
  (and optionally machine-level files with an explicit flag). Application
  source is never touched.
- Errors are surfaced with context; there are no silent fallbacks in library
  code. Hooks treat unknown events as recoverable notifications so an agent is
  never broken by Kern, while still recording the anomaly.

## 12. Performance approach

Kern deliberately avoids background daemons and filesystem watchers.
Incremental indexing compares SHA-256 values from `indexed_files`; automatic
refresh is triggered only by configured hook lifecycle/prompt events or MCP
open/context calls and is throttled by `automation.refresh_interval_seconds`.
Context packs read only SQLite and run deterministic ranking. Quality-gate
commands run only on explicit `kern check run` with bounded timeout and
concurrent output draining. Benchmark harnesses for startup, hook latency,
indexing, retrieval and storage growth are maintained in `benchmarks/` and only
publish measured numbers. `gix`, `tree-sitter`, `notify`, `tokio` and `rmcp`
were evaluated and deferred; see [dependency-evaluation.md](dependency-evaluation.md).

## 13. Known limitations (Phase 1)

- Hook enforcement is fully tested for the Claude Code adapter's JSON mapping
  and documented fixtures; a live model-driven session smoke test remains
  pending maintainer verification.
- Only the Claude Code hook adapter translates events in v0.3.0; other harness
  manifests document verified capabilities and configuration paths for upcoming
  adapters.
- No watcher daemon: refresh is automatic only when configured hooks or the MCP
  server invoke Kern; standalone CLI use still refreshes explicitly.
- No tree-sitter AST analysis; language detection and manifest parsing are
  enough for a truthful baseline.
- Plugins are declarative manifests validated and trust-checked only; no plugin
  code is executed.
- Provider-side conversation state is never restored. Session recovery
  (`kern context --recover --session <id>` / `kern_recover_session`) assembles
  local handoff messages, owned tasks, failures and context; it does not read
  or resume model transcripts.
