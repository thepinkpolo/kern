# KERNEL

**Universal, local-first runtime for AI coding agents.**

[![CI](https://github.com/thepinkpolo/kern/actions/workflows/ci.yml/badge.svg)](https://github.com/thepinkpolo/kern/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Rust](https://img.shields.io/badge/rust-1.89%2B-orange.svg)
![Status](https://img.shields.io/badge/status-v0.1.0%20Phase%201-2ea44f.svg)

KERNEL is the infrastructure layer between AI coding agents and a software
project. Models, harnesses, providers and interfaces change; a project's
verified knowledge, development rules, operational history and working
continuity should remain portable and persistent.

> **Any project. Any agent. Any harness. Any development stage.**
> **Remember. Protect. Coordinate. Optimize.**

KERNEL is not another AI coding assistant. It is a free, open-source,
local-first dependency that works beneath Claude Code, Codex, Gemini CLI,
OpenCode, Cursor, Windsurf, GitHub Copilot, Cline, Roo Code, Kilo Code,
Antigravity, T3 Code, Aider and future environments.

- **Free and open-source** (MIT).
- **Local-first:** no mandatory cloud, accounts, paid APIs, telemetry, Git or
  GitHub repository.
- **Single native binary** written in Rust, with SQLite + FTS5 bundled.
- **Cross-platform:** Windows, macOS, Linux.
- **Honest by design:** every integration declares what it can actually
  observe, block, modify or inject. Never fabricated history, metrics or token
  savings.

---

## What it does

| Pillar | Capabilities in v0.1.0 |
| --- | --- |
| **Remember — Project Intelligence** | Initializes existing projects with or without Git; reconstructs a verified baseline from source, manifests, tests, docs and configs; separates `verified_fact`, `inferred`, `user_confirmed`, `unknown` and `imported_untrusted`; records explicit gaps; SQLite + FTS5 authoritative store; incremental SHA-256 file index; staleness tracking; Markdown + JSON exports. |
| **Deliver — Context Intelligence** | Task-relevant, budgeted context packs; FTS5 relevance + kind/provenance/freshness ranking; **critical rules are never omitted**; imported content wrapped in `<untrusted>` framing; omitted-item reasons; deterministic output. |
| **Optimize — Token Intelligence** | Separates measured tokens from estimated savings; counts KERNEL's own overhead in efficiency calculations; repeated-failure signatures and feedback; incremental analysis; optional usage reports. No unsupported quota claims. |
| **Protect — Policy & Security** | Deterministic TOML policies for protected paths, restricted/approval commands (segment-aware), restricted dependencies and explicit rules; deny > require_approval > allow; secret redaction; sensitive paths never indexed; untrusted content cannot alter policy or become critical; enforcement only claimed where a harness supports blocking. |
| **Coordinate — Multi-Agent** | Session registration/resume/heartbeat; tasks with ownership, dependencies, cycle rejection and mandatory completion evidence; handoffs; project-scoped direct/broadcast messages; shared/exclusive expiring cooperative locks; duplicate-title and overlapping-file conflict detection. |
| **Continue — Continuity** | Checkpoints of indexed files with SHA-256 manifests; preview-first restore with path-traversal protection; audit trail (retention + JSONL export); sessions/tasks/messages/failures preserved across processes. |
| **Diagnose — Agent Doctor** | Read-only diagnostics: installed harnesses, config syntax, broken hooks, missing MCP configuration, advisory-only policy warnings, stale knowledge/sessions/locks/tasks, plugin/checkpoint validity. Never modifies your project. |
| **Integrate — Protocol & Plugins** | Universal Hook Protocol v1; adapter capability registry for 14 targets; Claude Code hook adapter + config merge; dual-era MCP stdio server (`2026-07-28` stateless + `2025-11-25` handshake); declarative plugin manifests with explicit permissions/trust (no code executed in Phase 1). |

---

## Quick start

Requirements: Rust 1.89+ (tested on stable 1.100), C compiler for bundled
SQLite (MSVC Build Tools on Windows, `cc` on Unix).

```bash
cargo build --release -p kernel-cli
# output: target/release/kernel  (Windows: target\release\kernel.exe)
```

Install the executable (optional):

```bash
./scripts/install.sh          # POSIX -> ~/.local/bin/kernel
./scripts/install.ps1         # Windows -> %USERPROFILE%\.local\bin\kernel.exe
```

Initialize an existing project — without modifying any application source:

```bash
cd /path/to/existing/project
kernel init
kernel doctor
kernel status
kernel context --query "how is the project structured?"
```

`kernel init` creates only `.kernel/` inside your project plus an entry in
`~/.kernel/registry.json` (override with `KERNEL_HOME`). It never edits source
code, your root `.gitignore`, or existing agent configurations.

```text
.kernel/
├── config.toml        # developer-owned settings & deterministic policies (safe to commit)
├── .gitignore         # generated: excludes state/, checkpoints/, *.db, logs, tmp
├── state/kernel.db    # authoritative SQLite + FTS5 database (private operational data)
├── exports/           # generated Markdown + knowledge.json (portable, opt-in to commit)
├── checkpoints/       # optional recovery snapshots
└── plugins/<name>/    # declarative plugin manifests (not executed)
```

### Try the workflow

```bash
# Refresh incrementally after changes
kernel index

# Add a human-confirmed critical rule (always included in context packs)
kernel knowledge add --kind constraint --title "Never edit generated files" \
  --content "Files under generated/ are produced by the build." --critical

# Deterministic policy checks: exit 0 allow / 10 approval / 20 deny
kernel policies check file_write ".env"
kernel policies check command "git push origin main"
kernel policies check command "cargo test"

# Sessions, tasks, locks, messages
kernel sessions register --harness claude-code --external-id my-session
kernel tasks add "Implement parser" --file src/parser.rs --priority high
kernel locks acquire src/parser.rs --session ses_...
kernel messages send --from ses_a --to ses_b --kind finding "Parser ready"

# Checkpoints: preview before any restore writes
kernel checkpoint create --label "before refactor"
kernel restore ckpt_...          # preview only
kernel restore ckpt_... --yes    # apply

# Read-only diagnostics (human or --json)
kernel --json doctor

# Reverse installation for this project (preview, then apply)
kernel uninstall
kernel uninstall --yes
```

Every command supports `--json` for scripting. See the
**[CLI Reference](docs/guide/cli.md)** for all commands, flags and exit codes.

---

## Connect your agent

### MCP server (recommended first integration)

`kernel mcp` speaks newline-delimited JSON-RPC 2.0 over stdio using **both**
MCP eras observed in December 2026: the modern stateless `2026-07-28` protocol
(`server/discover`, `_meta` negotiation, `resultType`, `-32022` version errors)
and the legacy `2025-11-25` handshake (`initialize`, `notifications/initialized`,
`ping`).

```json
{
  "mcpServers": {
    "kernel": { "type": "stdio", "command": "kernel", "args": ["mcp"] }
  }
}
```

**Tools:** `kernel_context`, `kernel_search_knowledge`, `kernel_add_knowledge`,
`kernel_status`, `kernel_list_tasks`, `kernel_create_task`, `kernel_claim_task`,
`kernel_complete_task`, `kernel_set_task_status`, `kernel_send_message`,
`kernel_inbox`, `kernel_mark_message_read`, `kernel_check_policy`,
`kernel_report_failure`.

**Resources:** `kernel://project/{overview,architecture,decisions,status,policies,knowledge,tasks}`.

Knowledge added over MCP is always stored as `imported_untrusted` (redacted,
never critical); a human can promote it with `kernel knowledge confirm <id>`.
See **[docs/guide/mcp.md](docs/guide/mcp.md)**.

### Claude Code hooks

```bash
kernel integrate claude-code --print   # inspect snippets
kernel integrate claude-code --yes     # merge into .claude/settings.json + .mcp.json (with backups)
```

The adapter maps `PreToolUse`, `PostToolUse`/`PostToolUseFailure`,
`SessionStart`, `UserPromptSubmit`, `PreCompact`, `Stop`, `SessionEnd` and
notifications into the Universal Hook Protocol and emits documented Claude Code
responses:

- `PreToolUse` protected path → `permissionDecision: "deny"` with reason.
- Approval command (e.g. `git push`) → `"ask"`.
- Safe action → no output (normal Claude Code permission flow continues).
- `SessionStart` / `UserPromptSubmit` → budgeted additional context.
- Repeated `PostToolUseFailure` → feedback noting the repeat count.
- Runtime problems are fail-open (stderr + exit 0) so an agent is never broken
  by KERNEL.

Details, manual config and caveats: **[docs/guide/claude-code.md](docs/guide/claude-code.md)**.

### Harness compatibility — verified, not assumed

KERNEL researched official mechanisms for 14 targets on **2026-12-18** and
encodes capabilities in a machine-readable registry
(`kernel-protocol/src/capability.rs`). Highlights:

| Harness | Native blocking hooks (verified) | Argument rewrite | Context injection | MCP client |
| --- | --- | --- | --- | --- |
| Claude Code | Yes (`PreToolUse` deny/ask) | Yes | Yes | Yes |
| Claude Desktop | Partial (Code tab shares Claude Code; Chat/Tasks via plugins/managed settings) | Partial | Partial | Yes |
| Codex CLI / Desktop | Yes (hooks require trust review) | Yes | Yes | Yes |
| Gemini CLI | Yes (`BeforeTool`) | Yes | Yes | Yes |
| OpenCode (V2) | Yes (server plugins `execute.before`) | Yes | Yes | Yes |
| Cursor | Yes (`preToolUse`) | Yes | Yes | Yes |
| Windsurf | Current Devin Local surface yes; legacy Cascade pre-hooks only | Current surface | Current surface | Yes |
| GitHub Copilot | Partial (preview hooks) | Preview | Yes | Yes |
| Google Antigravity | Yes (must exit 0 + JSON; user hooks fail open) | Yes | Yes | Yes |
| Cline | Yes (SDK plugin `beforeTool`; file hook `PreToolUse`) | Yes | Yes | Yes |
| Roo Code | No (extension shut down 2026-05-15) | No | No | Yes |
| Kilo Code | Yes (plugin `tool.execute.before`) | Yes | Partial | Yes |
| T3 Code | Not at T3 layer (hosts provider harnesses) | — | — | Yes (as host) |
| Aider | No | No | No | No (not documented) |

Only the Claude Code adapter translates hook payloads in Phase 1; other
harnesses integrate via MCP today. Full matrix, caveats and official docs URLs:
**[docs/compatibility.md](docs/compatibility.md)**.

---

## Honest guarantees

KERNEL is strict about what it claims:

- **Provenance is first-class.** Reconstruction records only observable facts as
  `verified_fact`; heuristics are `inferred` with confidence ≤ 0.9; missing
  history is `unknown`. KERNEL never invents timestamps, past decisions,
  rationales or commit history.
- **Policies are deterministic, enforcement is explicit.** Rules live only in
  developer-written TOML. MCP policy checks and CLI checks are advisory; blocking
  happens only when a blocking-capable harness hook is configured. `kernel
  doctor` warns when rules exist without a detected hook.
- **Locks are cooperative.** TTL-expiring advisory locks in SQLite, not an OS
  security boundary.
- **Untrusted content stays data.** Imported transcripts/docs and agent-added
  notes are redacted, framed as `<untrusted>`, cannot be critical and can never
  modify policy.
- **Secrets stay out of the index.** `.env`, keys, credentials and `.ssh` paths
  are never read for indexing; pattern redaction covers common tokens,
  passwords, JWTs, private keys and URL credentials, with idempotent outputs.
  Pattern redaction is best-effort, not a guarantee.
- **Token numbers are separated.** `measured_tokens` is only populated from
  harness-reported consumption. `estimated_tokens_saved` is an explicit
  estimate net of KERNEL's own overhead. No subscription quota claims.
- **Reversible.** Init writes only `.kernel/`; uninstall previews then removes
  only `.kernel/` and the registry entry (optional `--purge-home`); restore is
  preview-first with path/hash verification and never deletes post-snapshot
  files.

Read more: **[Architecture](docs/architecture.md)** ·
**[Security & Privacy](docs/security-model.md)** ·
**[Dependency evaluation](docs/dependency-evaluation.md)** ·
**[ADRs](docs/adr/README.md)**.

---

## Architecture at a glance

```
crates/
├── kernel-core         identity, config, paths, registry, domain models
├── kernel-storage      SQLite + FTS5 schema, migrations, repositories
├── kernel-protocol     Universal Hook Protocol v1, capability registry, tool mapping
├── kernel-security     secret redaction, path classification, untrusted framing
├── kernel-policy       deterministic rule engine
├── kernel-sdk          declarative plugin manifests + trust evaluation
├── kernel-audit        audit record, summaries, retention, JSONL export
├── kernel-project      init, reconstruction, indexing, exports, checkpoints
├── kernel-context      budgeted ranked context packs + usage accounting
├── kernel-coordination sessions, tasks, handoffs, locks, messages, failures
├── kernel-doctor       read-only diagnostics
├── kernel-mcp          dual-era MCP stdio server
├── kernel-cli          the `kernel` binary
└── adapters/
    └── kernel-adapter-claude-code
```

Authoritative data is one SQLite database per project with FTS5, WAL and
`PRAGMA user_version` migrations. Portable developer config and generated
exports are separated from private operational data by default. Full details:
**[docs/architecture.md](docs/architecture.md)**.

---

## Development and verification

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
```

Current local verification (Windows 11, rustc 1.100.0): **238 tests passed, 0
failed**; clippy and fmt clean. GitHub Actions CI runs the same gates plus a
release build, install-script smoke tests and the VitePress docs build on
Ubuntu, Windows and macOS ([CI run 50266420535](https://github.com/thepinkpolo/kern/actions/runs/50266420535)
passed all jobs).

Documentation site (VitePress 1.6.4):

```bash
cd docs
npm ci
npm run docs:dev      # local preview
npm run docs:build    # static build
```

See **[docs/acceptance.md](docs/acceptance.md)** for how each initial
milestone criterion is verified (and which follow-up verification remains),
**[ROADMAP.md](ROADMAP.md)** and **[docs/backlog.md](docs/backlog.md)** for
what comes next, and **[CONTRIBUTING.md](CONTRIBUTING.md)** to contribute.

---

## License

MIT — see [LICENSE](LICENSE).

KERNEL is independently designed and implemented. It does not incorporate the
Beyin repository or copy any third-party memory-bank documentation, prompts,
naming conventions or file hierarchies.
