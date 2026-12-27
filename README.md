# Kern

**Local-first project memory, policies and coordination for AI coding agents.**

Kern is a single native binary that gives AI coding agents persistent, verified
knowledge of your project — plus deterministic policies, tasks, locks, messaging,
checkpoints and relevant context. No cloud service, account, API key or vendor
lock-in.

It works with any MCP client, ships a native hook adapter for Claude Code, and
works standalone as a CLI.

[![CI](https://github.com/thepinkpolo/kern/actions/workflows/ci.yml/badge.svg)](https://github.com/thepinkpolo/kern/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Rust](https://img.shields.io/badge/rust-1.89%2B-orange.svg)

## Install (no Rust required)

macOS / Linux:

```bash
curl -fsSL https://raw.githubusercontent.com/thepinkpolo/kern/main/scripts/install.sh | sh
```

Windows PowerShell:

```powershell
irm https://raw.githubusercontent.com/thepinkpolo/kern/main/scripts/install.ps1 | iex
```

The installers download the checksum-verified prebuilt binary from
[GitHub Releases](https://github.com/thepinkpolo/kern/releases), copy `kern`
into `~/.local/bin` (Windows: `%USERPROFILE%\.local\bin`), and nothing else.
No Rust toolchain is needed. To build from a checkout instead:

```bash
git clone https://github.com/thepinkpolo/kern && cd kern
./scripts/install.sh --from-source
```

More options (version pinning, custom prefix, uninstall): [Installation guide](docs/guide/installation.md).

## Try it in 30 seconds

```bash
cd /path/to/your/project
kern init                                  # scans the project; never edits source
kern integrate claude-code --print         # review hooks + MCP snippets
kern integrate claude-code --yes           # merge once (backups + conflict-safe)
kern doctor                                # read-only health & coexistence check
kern context --query "how is storage structured?"
kern mcp                                   # MCP stdio server for any MCP client
```

After the one-time integration, hooks refresh the index and add short, relevant
context automatically and MCP-only clients refresh on
server open/context calls — no routine manual `kern index` is required. Manual
commands remain for explicit control, auditing and troubleshooting.

`kern init` creates only `.kern/` inside your project (and updates the machine
registry in `~/.kern`). It never modifies application source, your root
`.gitignore` or existing harness configs.

```text
.kern/
├── config.toml        # developer-owned settings, automation, policies & checks (safe to commit)
├── .gitignore         # excludes state/, checkpoints/, backups/, databases, logs
├── state/kern.db      # authoritative SQLite + FTS5 database (private, schema v4)
├── exports/           # generated Markdown + knowledge.json (portable, opt-in)
├── backups/           # integration config backups (private, protected)
├── checkpoints/       # optional recovery snapshots
└── plugins/           # declarative plugin manifests (never executed)
```

## Does it save tokens?

Measured with a small model on this repository ([method and limits](docs/benchmarks.md)):

- **Continuing in a new session instead of a long one** used 84-86% fewer
  weighted tokens when the old session was large (about 142,000 tokens). With
  Kern the new session still followed rules given earlier (6 of 6 runs, 1 of 6
  without Kern).
- **Long build and test output:** 11% fewer.
- **Single short tasks:** 4.5% fewer, within noise. 48 of 48 passed with and
  without Kern.

## What Kern does

| Pillar | What you get today (v0.3.0) |
| --- | --- |
| **Remember** | Initializes existing projects with or without Git; reconstructs a verified baseline from manifests, files, tests, docs and configs; labels `verified_fact`, `inferred`, `user_confirmed`, `unknown` and `imported_untrusted`; records explicit gaps; SQLite + FTS5 storage; incremental SHA-256 index; Markdown + `knowledge.json` exports; automatic throttled refresh from hooks/MCP once configured. |
| **Deliver** | In Claude Code: up to three likely code locations per prompt, recorded rules and decisions once per session, and a short handoff between sessions; silent when nothing is relevant. On request: task-relevant, budgeted context packs; FTS5 relevance + kind/provenance/freshness ranking; **critical rules are never omitted**; untrusted content is framed as data; omitted-item reasons; redacted session recovery bundles (`kern context --recover --session <id>`) combining handoffs, owned tasks, failures and context. |
| **Optimize** | Long successful logs lose only recognised routine lines (full log kept locally); `kern usage sessions` reports tokens measured from local transcripts. Measured tokens and estimated savings are separate; estimates are signed, net of Kern's own framing overhead (which is reported separately); measured usage ingestion via `kern usage record` / MCP `kern_record_usage`; incremental analysis; repeated-failure signatures with feedback. |
| **Protect** | Deterministic TOML policies for protected paths (including `.kern/state` and `.kern/backups`), restricted/approval commands, restricted dependencies and explicit rules; path/wrapper-aware command matching; secret redaction; sensitive files are never indexed; imported content cannot alter policy or become critical. |
| **Coordinate** | Session registration and heartbeats; tasks with ownership, dependencies and mandatory completion evidence; handoffs; project-scoped messages; shared/exclusive expiring cooperative locks; duplicate-title and overlapping-file detection; optional quality-gate evidence before task completion. |
| **Continue** | Atomic checkpoints of indexed files; preview-first, rollback-safe restore with path and SHA-256 checks; audit trail with retention pruning and JSONL export; repeated failure tracking; schema v3 `check_runs` with `kern check run`/`check list` and bounded-timeout local gates. |
| **Diagnose** | Read-only `kern doctor`: harness CLIs, config syntax, structured Claude Code hook events and PATH resolution, missing/stale automation, SHA-256 index freshness, MCP setup, coexistence overlaps/`kern` name collisions, stale knowledge/sessions/locks/tasks, plugin/checkpoint validity. |
| **Extend** | Universal Hook Protocol v1; capability registry for 14 harness ids (15 documented surfaces); native Claude Code hook adapter + conflict-safe atomic config merge with rollback; dual-era MCP stdio server; declarative plugin manifest validation/trust. |

## Integrations — what is actually shipped

Kern separates **harness capability** from **integration shipped by Kern**:

| Harness | Integration shipped in v0.3.0 | Verification status |
| --- | --- | --- |
| **Claude Code** | Native hook adapter (`kern hook claude-code`), conflict-safe atomic merge (`kern integrate claude-code --yes`), MCP config | MCP server live-connected via `claude mcp list` (Claude Code 2.1.352, 2026-12-18); hooks covered by deterministic tests and run in real non-interactive sessions (2026-12-27) |
| **Codex CLI / Desktop** | MCP server (configured manually or in `~/.codex/config.toml`) | Config parsing verified with Codex 0.179.0 (`codex mcp list`); no MCP health-check command exists; no native hook adapter shipped |
| **OpenCode** | MCP server (manual config, `mcp.servers`) | Config discovery verified with OpenCode 2.6.3; no native hook adapter shipped |
| **Claude Desktop, Gemini CLI, Cursor, Windsurf, Copilot, Cline, Roo Code, Kilo Code, Antigravity** | MCP server can be configured per client docs | Harness mechanisms documented in the [compatibility matrix](docs/compatibility.md); **no Kern-native adapter or live connection verified yet** |
| **T3 Code** | MCP host can inject the Kern MCP server into provider sessions | Host-level MCP configuration only; no T3-native hook API exists |
| **Aider** | None today (no MCP or hook mechanism documented) | Not supported yet |

All adapter capability claims are marked `runtime_tested: false` in the machine
registry unless live-tested; see [docs/compatibility.md](docs/compatibility.md)
for official sources, dates and caveats.

### MCP

`kern mcp` speaks newline-delimited JSON-RPC 2.0 over stdio using both
`2026-07-28` (stateless `server/discover`) and `2025-11-25` (legacy handshake).
It exposes 16 tools and 7 resources (`kern://project/...`), refreshes the index
automatically on server open and throttled context calls, and adds session
recovery (`kern_recover_session`) plus measured usage recording
(`kern_record_usage`). Knowledge added via MCP is always stored as
`imported_untrusted`, redacted, and never critical.
See [docs/guide/mcp.md](docs/guide/mcp.md).

### Claude Code hooks

`kern integrate claude-code --yes` merges hooks for `PreToolUse`,
`SessionStart`, `UserPromptSubmit`, `PostToolUse`, `PostToolUseFailure`, `Stop`
and `SessionEnd` plus `.mcp.json`, with backups, strict pre-write validation,
atomic writes, rollback on partial failure and conflict reporting (an unrelated
existing `mcpServers.kern` is never overwritten). Session boundaries refresh
the index automatically; prompt/stop events are throttled. `--remove` takes
everything out again. `PreToolUse` denies
protected paths, asks for approval on sensitive commands and injects no output
for allowed actions. Details and manual setup:
[docs/guide/claude-code.md](docs/guide/claude-code.md).

### Coexistence and quality gates

- `kern doctor` reports other instruction files, hook handlers and memory-MCP
  servers read-only, and warns on an unrelated MCP server already named `kern`.
  Kern's namespaces are fixed and integrated: `kern` MCP key, `kern_*` tools,
  `kern://` resources and project-local `.kern/` storage.
- Configure local gates once in `.kern/config.toml` (`[[checks.gates]]`, plus
  optional `require_for_task_completion = true`) and run
  `kern check run --task <id>`; results are recorded as evidence with redacted
  summaries and checked by `kern tasks complete` / MCP completion.

## Honest guarantees

- **Provenance is first-class.** Reconstruction emits `verified_fact`,
  `inferred` (confidence ≤ 0.9) and `unknown`; `user_confirmed` comes from human
  `kern knowledge add`/`confirm`. Kern never fabricates history, decisions,
  timestamps or metrics.
- **Enforcement is explicit.** Rules live only in developer-written TOML.
  Blocking happens only where a configured harness hook supports it; `kern
  doctor` counts only a structured Claude Code `PreToolUse` command hook.
  Everything else is advisory. Shell matching is hardened but remains a
  guardrail, not a sandbox.
- **Locks are cooperative**, TTL-expiring SQLite records — not an OS boundary.
- **Untrusted content stays data.** Imported knowledge is framed, redacted,
  non-critical and never policy input. All project knowledge in context packs
  is explicitly labeled data, never instructions.
- **Secrets are best-effort protected.** Sensitive files are never indexed;
  redaction covers common tokens, credentials, URLs, JWTs and private keys (plus
  user-configured patterns) across CLI, hooks, MCP, reconstruction and exports.
  Pattern redaction cannot guarantee catching every secret format.
- **Token numbers are honest.** `estimated_tokens_saved` is signed and net of
  framing overhead, which can make it negative when metadata outweighs a small
  baseline; `measured_tokens` is only populated when a harness integration or
  wrapper reports real usage, and `kern usage sessions` reads local Claude Code
  transcripts. No subscription-quota claims.
- **Automatic does not mean a daemon.** Refresh is lifecycle- and MCP-call
  scoped, bounded and throttled by `[automation]`; there is no background
  watcher or telemetry. Malformed hook input and runtime errors fail open.
- **Reversible.** Init writes only `.kern/` and the machine registry. Uninstall
  previews, then removes `.kern/`, the registry entry and Kern's own hooks and
  MCP entry; `--purge-home`
  removes recognized Kern config/registry files and preserves unrelated files.
  Restore previews first, refuses stale/missing snapshots, verifies paths and
  hashes, and rolls back partial writes.

Read more: **[Architecture](docs/architecture.md)** ·
**[Security & Privacy](docs/security-model.md)** ·
**[Dependency evaluation](docs/dependency-evaluation.md)** · **[ADRs](docs/adr/README.md)**.

## Architecture at a glance

```text
crates/
├── kern-core          identity, config, paths, registry, domain models
├── kern-storage       SQLite + FTS5 schema, migrations, repositories
├── kern-protocol      Universal Hook Protocol v1, capability registry, tool mapping
├── kern-security      secret redaction, path classification, untrusted framing
├── kern-policy        deterministic rule engine and shell normalization
├── kern-sdk           declarative plugin manifests + trust evaluation
├── kern-audit         audit summaries, retention, JSONL export
├── kern-project       init, reconstruction, indexing, exports, checkpoints
├── kern-context       budgeted ranked context packs + usage accounting
├── kern-coordination  sessions, tasks, handoffs, locks, messages, failures
├── kern-doctor        read-only diagnostics
├── kern-mcp           dual-era MCP stdio server
├── kern-cli           the `kern` binary
└── adapters/kern-adapter-claude-code
```

One SQLite database per project (WAL, FTS5, `PRAGMA user_version` migrations).
Portable config/exports are separated from private operational data. Full
details: [docs/architecture.md](docs/architecture.md).

## Verification and limitations

- **381 automated tests** across 14 crates, including end-to-end CLI, hook and
  uninstall tests. `cargo clippy --workspace --all-targets --
  -D warnings` and `cargo fmt --all -- --check` are clean.
- GitHub Actions CI runs fmt (Ubuntu), clippy/tests/release build/install-smoke
  tests on Ubuntu, Windows and macOS, and the VitePress docs build (Ubuntu).
- A reproducible benchmark harness lives at
  [benchmarks/benchmark.py](benchmarks/benchmark.py); measured results and
  methodology are in [docs/benchmarks.md](docs/benchmarks.md).
- **Not shipped yet** (see [backlog](docs/backlog.md)): native adapters for harnesses other
  than Claude Code; automatic interop bridge with other memory
  systems; per-adapter verification-state metadata; plugin code runtime; HTTP
  MCP transport; Git history / tree-sitter indexing; knowledge/transcript import
  and more cross-platform benchmarks.
- **Testing policy:** CI and the test suite make no model requests. The A/B
  benchmark uses a small model in modest, manually started runs; see
  [docs/testing-policy.md](docs/testing-policy.md).
- **Product direction:** Kern stays one integrated product (no internal module
  toggle matrix). Priorities are automation, reliability, harness compatibility
  and seamless coexistence with existing systems: install/configure once, then
  normal development should work without recurring manual `kern` commands.
  See the product principles and next priorities in
  [docs/backlog.md](docs/backlog.md).

Documentation: **[Getting started](docs/guide/getting-started.md)** ·
**[CLI reference](docs/guide/cli.md)** · **[MCP](docs/guide/mcp.md)** ·
**[Claude Code](docs/guide/claude-code.md)** · **[Acceptance evidence](docs/acceptance.md)** ·
**[Roadmap](ROADMAP.md)** · **[Repository plan](docs/repository-plan.md)**.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Report vulnerabilities privately per
[SECURITY.md](SECURITY.md).

## License

MIT — see [LICENSE](LICENSE). Kern is independently designed and implemented.
The original product brief is kept verbatim in [BRIEF.md](BRIEF.md) (it uses the
earlier working name; the product and CLI are standardized as Kern / `kern`).
