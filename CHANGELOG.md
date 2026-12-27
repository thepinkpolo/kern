# Changelog

All notable changes to Kern are documented in this file. The project follows a
phase-based roadmap; versions are pre-1.0.

## [0.3.0] — Fewer tokens in real sessions (2026-12-27)

### Changed

- **Prompts are no longer padded.** v0.2.0 added up to 12 KB to every prompt.
  Kern now injects only knowledge someone recorded, once per session, and is
  silent when it has nothing relevant to say. The MCP instructions no longer
  tell the agent to call `kern_context` before every task.
- **Failure feedback** uses `additionalContext`, so the agent sees it
  (`systemMessage` is shown only to the user).
- **Hooks are bounded.** The index refresh works in committed batches inside a
  time budget that includes file reading, and continues at the next event.
  Hooks wait at most about a second for a locked database.
- **Approval by default** for `git clean -f` and `git reset --hard`.

### Added

- **Code hints:** a local symbol index (schema v4) points a prompt at up to
  three likely definitions, or stays silent. `kern locate` runs the same search.
- **Handoff:** after `/clear` or in a new session, the agent gets a short,
  redacted summary of the previous session's requests, answer and files, and
  the user's standing instructions ("from now on ...", "bundan sonra ...").
- **Log condensing:** long successful build, test and install outputs lose only
  recognised routine lines. Every other line is kept and the full log is saved
  under `.kern/state/outputs/`. Outputs that contain a secret are left alone.
- **Explicit capture:** `kern rule: ...`, `kern decision: ...` and
  `kern remember: ...` (also `kural`, `karar`, `hatırla`) store a prompt as
  project knowledge. Nothing is guessed from ordinary prompts.
- **`kern usage sessions`** reads local Claude Code transcripts and reports
  measured tokens per session. Conversation text is not stored by it.
- **Context size notice:** the user, not the agent, is told when a session's
  context passes 150,000 tokens.
- **`kern integrate claude-code --remove`** and `kern uninstall
  --keep-integration`. Uninstall now removes Kern's hooks and MCP entry and
  moves backups to `KERN_HOME/backups` instead of deleting them.
- **Clones work without setup:** a clone whose repository carries `.kern/` is
  adopted at the first session.
- **A/B benchmark** (`benchmarks/ab/`) that runs the same tasks with and without
  Kern, grades them deterministically and reports confidence intervals.

### Fixed

- PowerShell commands were not guarded; shell redirections and copies could
  write to protected files.
- A locked or damaged database could switch the guard off. Policy is now
  evaluated before the database is opened.
- Integration keeps a byte order mark, line endings, indentation, higher
  timeouts and symlinked settings, and never edits a user's composite command.
- `.kern/` no longer shows up in ripgrep-based searches.

## [0.2.0] — Production-readiness: automation, coexistence, recovery and quality gates (2026-12-20)

### Added

- **Automatic operation:** `[automation] auto_refresh` (default on) and
  `refresh_interval_seconds` (default 60). `SessionStart`/`SessionEnd` hooks
  force refresh; `UserPromptSubmit`/`Stop` hooks and MCP `kern_context` refresh
  when the interval elapsed; MCP server open force-refreshes. Uses the same
  transactional incremental index/redacted export path as `kern index`.
  `Stop` is now registered by generated Claude Code hook snippets.
- **Self-maintaining doctor:** structured hook-event coverage (lifecycle
  completeness), SHA-256 index freshness (`index_stale`/`index_fresh`),
  automation wired/not-wired diagnostics, hook binary-on-PATH warning, and
  `kern_binary_not_on_path`.
- **Coexistence:** `DoctorReport.coexistence` with fixed namespaces (`kern` MCP
  key, `kern_*` tools, `kern://` resources) and read-only detection of project/
  home MCP configs, instruction files, existing hook handlers and other
  memory-MCP servers. An unrelated MCP server already named `kern` is reported
  as a conflict without exposing args; doctor reports hidden details.
- **Conflict-safe integration:** `kern integrate claude-code --yes` now uses
  token-based Kern hook detection (quoted paths supported; substring decoys
  rejected), validates both files before writing, backs up changed files,
  prepares both JSON documents in memory, writes atomically and rolls back
  `.mcp.json` if the settings write fails. Existing non-Kern `mcpServers.kern`
  entries are preserved and reported with `conflicts` / `complete: false`.
- **Measured usage ingestion:** `kern usage record --operation ... --input-tokens
  --output-tokens --measured-tokens --session --source --details` and MCP tool
  `kern_record_usage` (16 tools total). Strict validation (non-negative,
  required figure, measured must equal input+output when both supplied,
  registered session); measured tokens never mix with estimated savings;
  source/details redacted and audited.
- **Session recovery:** `kern context --recover --session <ID>` and MCP
  `kern_recover_session` build a redacted `<kern-recovery>` bundle combining
  session identity, recent handoff messages, owned open tasks, unresolved
  failures and a budgeted context pack; framing tags escaped, missing session
  and missing `--session` rejected clearly.
- **Quality gates:** `[checks]` config (`require_for_task_completion`,
  `timeout_seconds`, `[[checks.gates]]` name/command), schema v3 `check_runs`
  migration and storage APIs, `kern check run [--gate] [--task] [--session]`
  and `kern check list`. Gates run locally via the platform shell with bounded
  timeout, concurrent output draining, redacted summary, SHA-256 output digest,
  audit record and exit code 1 on failure. Optional completion gate requires a
  current passing run per configured gate for CLI and MCP task completion.
- **Security hardening:** `.kern/backups/**` is protected by default policy;
  generated `.kern/.gitignore` ignores `backups/`; registry lock retries
  transient Windows sharing errors during concurrent init.
- **Testing:** documented synthetic Claude Code contract fixtures + 4 contract
  integration tests (normalization, response shapes, schema drift tolerant
  degradation, token-based command detection); CLI hook fail-open/auto-refresh
  integration test; CLI quality-gate, usage and recovery integration tests;
  MCP recovery/usage/auto-refresh tests; storage/context/doctor unit tests.
  Total **278 automated tests** (22 CLI integration, 4 adapter contract
  fixtures) with fmt/clippy clean.
- **Dogfooding:** this repository is initialized with `.kern/` (tracked safe
  config with automation, required fmt/clippy/test gates and approval rules for
  harness CLIs), critical project knowledge and a tracked local task; remains
  reversible with `kern uninstall`.
- **Release published:** [Kern v0.2.0](https://github.com/thepinkpolo/kern/releases/tag/v0.2.0)
  with five target archives, per-asset `.sha256` files and `SHA256SUMS.txt` via
  release workflow run [50596449013](https://github.com/thepinkpolo/kern/actions/runs/50596449013)
  (all build jobs and publish succeeded).

### Known follow-ups

- Live Claude Code hook execution, Codex/OpenCode live MCP calls and T3 MCP
  host injection remain pending maintainer live verification; no automated test
  starts a model session or makes model/API requests.
- Automatic harness transcript readers for measured usage, native adapters
  beyond Claude Code, per-adapter verification-state metadata, HTTP MCP
  transport, plugin runtime and broader multi-harness benchmarks remain in the
  backlog.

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
