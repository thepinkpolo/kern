# Initial Milestone Acceptance Criteria

This page records the Phase 1 acceptance criteria from the founding brief and
how each one is verified in this repository. Verification is evidence-based: a
checked box points to automated tests or reproducible commands.

Legend: **Met** = implemented and covered by automated tests/reproducible
checks in this repository; **Partially verified** = mechanism implemented and
tested at protocol/CLI level with a named follow-up for live end-to-end
verification.

## Criteria and evidence

| # | Criterion | Status | Evidence |
| --- | --- | --- | --- |
| 1 | Kern can be installed on supported operating systems. | Met | Single Rust workspace (MSRV 1.89). `scripts/install.sh` and `scripts/install.ps1` download checksum-verified prebuilt release binaries by default (no Rust required); `--from-source` builds from a checkout. Release workflow run [50281089908](https://github.com/thepinkpolo/kern/actions/runs/50281089908) built and published [Kern v0.1.0](https://github.com/thepinkpolo/kern/releases/tag/v0.1.0) with five target archives (Linux x86_64/aarch64, macOS x86_64/arm64, Windows x86_64), per-asset `.sha256` files and `SHA256SUMS.txt`. Verification: the public PowerShell one-liner path installed `kern 0.1.0` from the real GitHub release and uninstalled cleanly; a local HTTP mirror run verified SHA-256, installed, rejected a tampered checksum without installing, and `-FromSource -NoBuild` worked; Linux prebuilt-installer smoke (download → verify → install → reject tampered checksum) passed in CI on Ubuntu. |
| 2 | An existing project without Git history can be initialized. | Met | `init_without_git_preserves_source_and_builds_verified_baseline` initializes a non-Git fixture. A realistic non-Git, no-docs legacy JS/Node project (11 files incl. migrations, deploy, `.env`, binary asset) was initialized end-to-end; 11 files indexed, 2 skipped (`.env`, binary), 16 knowledge entries including explicit unknown gaps. `kern-project` has 36 tests. |
| 3 | Initialization does not modify existing application source files. | Met | CLI test snapshots every project file before `init` and asserts byte equality afterwards; `kern-project` tests assert the same; `init` refuses to overwrite `.kern/`; init no longer creates machine-level `config.toml` as a side effect. |
| 4 | A verified project baseline can be created. | Met | Reconstruction emits `verified_fact`, `inferred` (confidence ≤ 0.9) and `unknown` entries with source/observed time/confidence; `user_confirmed` is not fabricated by reconstruction and comes only from human `kern knowledge add` / `kern confirm`. Tests assert manifest facts, language/test/doc/config facts, inferred layout, explicit unknown gaps, stored derived ownership and bounded/redacted manifest fields. |
| 5 | Project knowledge persists between sessions. | Met | `knowledge_persists_between_processes_and_context_keeps_critical_rules` runs separate CLI processes: add → show → FTS search → context pack; manual `verified_fact` knowledge survives `kern index` (schema v2 derived-owner test). SQLite WAL persistence covered by storage tests. |
| 6 | At least one verified agent integration can access project knowledge. | Partially verified | **MCP (live connection verified):** in an isolated `CLAUDE_CONFIG_DIR`/HOME on 2026-12-18, `claude mcp add -s local kern -e KERN_HOME=... -- kern mcp` followed by `claude mcp list` reported `kern ... ✔ Connected` with Claude Code 2.1.352. Codex 0.179.0 parsed an isolated `[mcp_servers.kern]` config (`codex mcp list`) and OpenCode 2.6.3 parsed `mcp.servers` config (`opencode debug config`); no live tool invocation was done for them. **Claude Code hook adapter:** 19 unit tests, 4 documented fixture contract tests and 22 CLI integration tests verify PreToolUse deny/ask/allow, true SessionStart context, repeated-failure feedback, Stop/lifecycle refresh, absolute-path protection, redaction and fail-open behavior; generated config includes `PostToolUseFailure`, `Stop` and `SessionEnd`. **Remaining:** a live hook execution smoke test inside a real Claude Code session (model-driven tool calls) is not yet recorded, so registry `runtime_tested` stays `false`. |
| 7 | Agent Doctor accurately reports available and unavailable capabilities. | Met | `kern-doctor` has 12 tests: healthy/unhealthy project, broken hooks/config, advisory-only warning, lifecycle hook completeness, hook binary PATH resolution, stale knowledge/index freshness, automation wiring, coexistence/MCP name conflicts, stale sessions/locks/tasks, plugins, checkpoints, read-only guarantee, PATH probe, PATH/MCP detection, global config errors and structured-enforcement detection (substring decoys in unrelated config/hook commands are **not** counted; a real Claude `PreToolUse` command handler invoking the Kern hook is). Capability registry tests assert honest negative claims (e.g. Roo Code/Aider cannot block). |
| 8 | Multiple projects remain isolated. | Met | `multiple_projects_remain_isolated` shares one `KERN_HOME` across two projects and asserts project B cannot search project A knowledge while the registry lists both; concurrency tests verify 8 parallel registry registrations keep all entries and 8 concurrent session registrations of one external id produce one row. |
| 9 | Installation can be safely reversed. | Met | `uninstall_preview_and_apply_remove_only_kern_data` and `purge_home_removes_machine_level_files` verify preview makes no changes and `--yes` removes only `.kern/` + registry entry. `purge_home_preserves_unrelated_files_in_custom_home` verifies unrelated files in `KERN_HOME` survive and the directory is kept non-empty. Restore tests cover preview-only, stale-preview refusal, missing-blob refusal, symlink-escape refusal, traversal rejection and user-confirmed preservation by indexing. |
| 10 | Automated tests and cross-platform CI pass. | Met locally; hosted CI verified on prior matrix run | Local Windows 11 (rustc 1.100.0): `cargo test --workspace --all-targets` — **278 passed, 0 failed** (22 CLI integration tests, 4 adapter contract-fixture tests, 1 CLI gate-runner test and unit tests across 14 crates); `cargo clippy --workspace --all-targets -- -D warnings` clean; `cargo fmt --all -- --check` clean; VitePress docs build passes. Hosted CI run [50279176274](https://github.com/thepinkpolo/kern/actions/runs/50279176274) passed the v0.1.0 update; release workflow run [50596449013](https://github.com/thepinkpolo/kern/actions/runs/50596449013) built all five v0.2.0 targets and published the release successfully. |

## v0.2.0 production-readiness evidence (2026-12-20)

- **Automatic operation:** `[automation]` settings, pre-event refresh in
  `SessionStart`/`UserPromptSubmit`/`Stop`/`SessionEnd` hooks and MCP
  open/context; CLI and MCP tests prove new files are indexed without manual
  `kern index`; refresh errors fail open.
- **Coexistence:** doctor `CoexistenceReport` detects instruction files, other
  hooks, home/project MCP servers and `kern` name collisions read-only;
  `integrate --yes` preserves unrelated entries, reports conflict with
  `complete: false`, uses token-based hook detection, backs up and rolls back
  cross-file writes. Tests cover both conflict preservation and resolution.
- **Measured usage:** `kern usage record` and MCP `kern_record_usage` validate
  token figures/session, redact source, audit, and keep measured tokens separate
  from estimated savings. Tests cover valid split sums, totals, mismatches,
  missing/negative values and missing sessions.
- **Session recovery:** `kern context --recover --session <id>` and
  `kern_recover_session` include session, handoffs, owned open tasks,
  unresolved failures and context; tests cover redaction, envelope tag escapes,
  missing session/input errors and usage recording.
- **Quality gates:** schema v3 `check_runs`, `kern check run/list`, bounded
  timeout/process test, redacted summaries/digests and completion gate for CLI
  and MCP; tests cover blocking before evidence, stale evidence refusal after
  task update, passing rerun, failing command exit code and secret redaction.
- **Dogfooding and reversibility:** `.kern/` initialized in this repository
  with committed safe config (automation + required fmt/clippy/test gates),
  critical project rules, local project task and recorded check evidence;
  generated state/exports/backups remain ignored and project data is removable
  with `kern uninstall` without touching source, other projects or harness
  configs.
- **Release published:** [Kern v0.2.0](https://github.com/thepinkpolo/kern/releases/tag/v0.2.0)
  published the five target archives + checksums from workflow run
  [50596449013](https://github.com/thepinkpolo/kern/actions/runs/50596449013);
  all build jobs succeeded. The installed local `kern.exe` was updated to
  0.2.0 (matching the local release build).
- **Still pending (maintainer only):** live Claude Code hook execution, live
  Codex/OpenCode MCP tool calls, T3 host injection, automatic transcript token
  readers, native adapters beyond Claude Code and per-adapter verification-state
  metadata.

## Audit hardening verified in this revision

- **Secret handling:** redaction now covers hook audit subjects/details/decision
  copies/previews, failure commands/signatures, policy-check audit targets and
  details, CLI task titles/descriptions/evidence, CLI messages, knowledge
  source/tags, MCP add/complete/message/failure/task/status inputs and outputs
  and exports; machine-level `redaction.extra_patterns` are honored across CLI,
  hooks, MCP, reconstruction and exports. Sensitive path list extended
  (`.git-credentials`, `auth.json`, `token.json`, service-account JSON, cloud
  config directories, `*.secret`, `.docker/config.json`). Tests assert secrets
  never appear in CLI JSON outputs, audit/failures/tasks/messages/knowledge or
  exports.
- **Policy hardening:** absolute file targets are relativized to the project
  root in CLI, hooks and MCP; command matching handles quote-aware segments,
  single `&`, `$()`/backticks, shell `-c`/`cmd /c`/PowerShell `-Command`,
  wrappers (`sudo`, `env`, `timeout`, `xargs`, ...), executable basenames,
  `git` global options, destructive `rm` flag/target canonicalization and
  prefix aliases; 19 deny variants, 8 approval variants and quoted/harmless
  controls are asserted in policy tests. Doctor no longer counts arbitrary
  substrings as enforcement. This remains a heuristic guardrail, not a shell
  sandbox.
- **State integrity:** task claim/release/update/status/complete use atomic
  conditional SQL with a concurrent claim test (exactly one winner); handoff
  updates ownership and message in one transaction; session registration is
  insert-if-absent with a concurrent test; index refresh runs in one immediate
  transaction; exports are written atomically; schema v2 explicitly marks
  reconstruction-derived knowledge so manual `verified_fact`/`inferred` entries
  survive indexing (migration test covers v1→v2).
- **Data-loss protection:** checkpoint restore refuses missing blobs and stale
  previews, rejects symlink/reparse escapes, writes atomically with rollback;
  scanner refuses symlink escapes even when `follow_symlinks` is enabled;
  `--purge-home` removes only recognized Kern files and preserves unrelated
  ones; `integrate` validates both config files and shapes before writing,
  writes atomically and uses collision-proof backups.
- **Context & accounting:** budget checks reserve the closing tag so
  non-critical packs stay within budget; closing-tag reservation has a
  sweep-budget test; `estimated_tokens_saved` is signed and net of framing
  overhead, and `usage summary` no longer deducts overhead twice. Measured vs.
  estimated separation is covered by tests; actual measured benefit/overhead is
  documented in [benchmarks.md](benchmarks.md).

## Non-negotiable principle checks

- **No mandatory cloud / account / paid API / Git:** offline test suite uses
  only local files and SQLite; no network calls in Kern crates.
- **No telemetry:** no telemetry or analytics dependency exists.
- **Honest capabilities:** every adapter manifest carries `verification`,
  `runtime_tested` and per-capability `Supported/Partial/Unsupported/Unknown`;
  all built-ins ship `runtime_tested = false`; only Claude Code has a shipped
  native hook adapter. Capability matrix documents harness mechanisms, not
  shipped Kern adapters.
- **Provenance & no fabrication:** reconstruction records gaps as `unknown`
  and never invents history; decisions are not fabricated; baseline fields are
  bounded and redacted.
- **Untrusted data cannot override policy:** imported/untrusted entries cannot
  be critical, cannot alter TOML policies; context header labels all knowledge
  as data; imported MCP search hits are framed; imports are not executed.
- **Reversible install:** init refuses to overwrite; uninstall previews and
  requires `--yes`; `.kern/.gitignore` excludes operational data.
- **No destructive silent operations:** restore previews and validates; task
  completion requires evidence; failures are surfaced; hooks fail open on
  runtime errors but report on stderr.

## Follow-up verification items (not blocking Phase 1 code)

1. Record a live Claude Code hook execution session (PreToolUse deny/ask/allow +
   SessionStart context) and set `runtime_tested: true` for the hook adapter.
2. Add native adapters and live contract tests for additional harnesses (Codex,
   Gemini CLI, OpenCode, Cursor, Windsurf, Antigravity, Cline, Kilo Code) as
   they land.
3. Run the public macOS/Linux prebuilt installers on real macOS/Linux machines
   (downloaded assets are published and CI verifies the Linux installer; only
   Windows was executed interactively on the maintainer machine).
