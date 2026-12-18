# Initial Milestone Acceptance Criteria

This page records the Phase 1 acceptance criteria from the founding brief and
how each one is verified in this repository. Verification is evidence-based:
a checked box points to automated tests or reproducible commands.

Legend: **Met** = implemented and covered by automated tests in this
repository; **Partially verified** = mechanism implemented and tested at
protocol/unit level, with a named follow-up for end-to-end runtime verification.

## Criteria and evidence

| # | Criterion | Status | Evidence |
| --- | --- | --- | --- |
| 1 | KERNEL can be installed on supported operating systems. | Met | Single Rust workspace with MSRV 1.89. `scripts/install.sh` and `scripts/install.ps1` build the release binary and copy only the executable. Local verification: release build on Windows 11 (MSVC), installer copy to a temp prefix, `kernel --version`. Cross-platform CI run [50266420535](https://github.com/thepinkpolo/kern/actions/runs/50266420535) passed fmt/clippy/tests, release build and install-script smoke tests on Ubuntu, Windows and macOS. |
| 2 | An existing project without Git history can be initialized. | Met | `init_without_git_preserves_source_and_builds_verified_baseline` (CLI integration test) initializes a non-Git fixture. `kernel-project` unit tests cover no-Git gap, manifest parsing and refresh. |
| 3 | Initialization does not modify existing application source files. | Met | Same CLI test snapshots every project file before `init` and asserts byte equality afterwards. `kernel-project` tests assert the same and init refuses to overwrite an existing `.kernel/`. |
| 4 | A verified project baseline can be created. | Met | Reconstruction emits `verified_fact`, `inferred`, `user_confirmed` and `unknown` entries with source, observed timestamp and confidence. Tests assert manifest facts (package name/version), language/test/doc/config facts, inferred layout and explicit unknown gaps. `kernel-project`: 33 tests. |
| 5 | Project knowledge persists between sessions. | Met | `knowledge_persists_between_processes_and_context_keeps_critical_rules` runs separate CLI processes: add → show → FTS search → context pack. SQLite WAL persistence in `kernel-storage` tests. |
| 6 | At least one verified agent integration can access project knowledge. | Partially verified | MCP server: `mcp_server_speaks_legacy_and_modern_protocols` drives a real subprocess through legacy `initialize`, `tools/list`, modern `server/discover` and `tools/call kernel_context`; `kernel-mcp` has 11 tests including knowledge add/search, tasks, policy and failures. Claude Code hook adapter: 18 tests plus CLI test `claude_code_hook_enforces_policy_and_reports_context` verifying deny/ask/allow responses, critical-rule injection, repeated-failure feedback and session end. `kernel integrate claude-code --yes` writes documented config shapes and is tested. **Remaining verification:** a live end-to-end smoke test inside a real Claude Code session has not been recorded, so `runtime_tested` remains `false` in the adapter registry (tracked in backlog). |
| 7 | Agent Doctor accurately reports available and unavailable capabilities. | Met | `kernel-doctor` 10 tests cover healthy/unhealthy projects, broken hook configs, advisory-only policy warnings, stale knowledge/sessions/locks/tasks, plugin errors, invalid global/project config, read-only guarantee and PATH detection. Capability registry tests assert honest negative claims (e.g. Roo Code/Aider cannot block). CLI test `doctor_json_reports_health_and_detects_broken_configs`. |
| 8 | Multiple projects remain isolated. | Met | `multiple_projects_remain_isolated` shares one `KERNEL_HOME` across two projects and asserts project B cannot search project A knowledge while the registry lists both. Each project has its own `.kernel/state/kernel.db`. |
| 9 | Installation can be safely reversed. | Met | `uninstall_preview_and_apply_remove_only_kernel_data` and `purge_home_removes_machine_level_files` verify preview makes no changes, `--yes` removes only `.kernel/` and the registry entry, application source remains intact, and `--purge-home` cleans machine-level files. `kernel-project` tests cover checkpoint restore preview/no-overwrite and checkpoint path traversal rejection. |
| 10 | Automated tests and cross-platform CI pass. | Met | Local run on Windows 11 (rustc 1.100.0): `cargo test --workspace --all-targets` — **238 passed, 0 failed**; `cargo clippy --workspace --all-targets -- -D warnings` clean; `cargo fmt --all -- --check` clean; VitePress docs build passes. GitHub Actions CI run [50266420535](https://github.com/thepinkpolo/kern/actions/runs/50266420535) passed all jobs: `test (ubuntu-latest)`, `test (windows-latest)`, `test (macos-latest)` and `docs build`. |

## Non-negotiable principle checks

- **No mandatory cloud / account / paid API / Git:** offline test suite uses
  only local files and SQLite; no network calls in KERNEL crates.
- **No telemetry:** no telemetry or analytics dependency exists.
- **Honest capabilities:** every adapter manifest carries `verification`,
  `runtime_tested` and per-capability `Supported/Partial/Unsupported/Unknown`;
  all built-ins ship `runtime_tested = false`.
- **Provenance & no fabrication:** reconstruction records gaps as `unknown`
  and never invents history; `DECISIONS.md` states when no decisions are
  recorded.
- **Untrusted data cannot override policy:** imported/untrusted entries cannot
  be critical (storage test), policy config is loaded only from TOML, and
  untrusted blocks are framed in context packs.
- **Reversible install:** `init` refuses to overwrite; `uninstall` previews and
  requires `--yes`; `.kernel/.gitignore` excludes operational data.
- **No destructive silent operations:** restore previews and validates paths and
  hashes; task completion requires evidence; failures are surfaced.

## Follow-up verification items (not blocking Phase 1 code)

1. Record a live Claude Code hook + MCP smoke test inside a real Claude Code
   session and set `runtime_tested: true` for `claude-code` (with the
   environment/version documented).
2. Add adapter contract tests and live smoke tests for additional harnesses as
   their adapters land (backlog Phase 1/5).
