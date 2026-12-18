# CLI Reference

Global options:

```
kernel [--json] [--dir <DIR>] <command> [options]
```

- `--json` — machine-readable output (objects or arrays; errors are emitted as
  `{"ok": false, "error": "..."}` on stdout with exit code 1).
- `--dir <DIR>` — start project discovery from `DIR` instead of the current
  directory. Commands that require an initialized project fail with a clear
  message when run outside one.

Exit codes:

| Code | Meaning |
| --- | --- |
| 0 | Success (including `doctor` with warnings/info only) |
| 1 | Error; `doctor` found at least one error; `plugins validate` found an invalid manifest |
| 10 | `policies check`: action requires approval |
| 20 | `policies check`: action denied |

## Project lifecycle

### `kernel init [PATH] [--name NAME] [--description TEXT] [--no-index]`

Creates `.kernel/` (config, `.gitignore`, state DB, exports, checkpoints,
plugins dirs), reconstructs a verified baseline, writes exports and registers
the project. Never modifies existing source or harness config. Refuses to run
if `.kernel/` already exists. `--no-index` skips scanning/knowledge creation.

### `kernel doctor`

Read-only diagnostics. Opens the database with SQLite read-only flags and never
writes. Reports environment, project config, DB schema/integrity/FTS5,
knowledge staleness/age, index status, exports, sessions/locks/tasks conflicts,
retention drift, plugin manifests, checkpoint manifests, broken hook/config
JSON/TOML, installed harness CLIs, and whether policy rules have a detected
KERNEL hook configuration. Exits 1 if any diagnostic has severity `error`.

### `kernel status`

Overview: project id/name, DB path/size, knowledge counts by kind, indexed
files, active/stale sessions, open tasks, active locks, unresolved failures and
usage summary.

### `kernel index [--rebuild]`

Incremental refresh of the file index and derived knowledge; updates exports.
`--rebuild` re-derives all derived knowledge (user-confirmed knowledge is
preserved).

### `kernel export`

Writes `ARCHITECTURE.md`, `DECISIONS.md`, `KNOWLEDGE.md`, `OVERVIEW.md`,
`POLICIES.md`, `STATUS.md` and `knowledge.json` into `.kernel/exports/`.

### `kernel uninstall [--yes] [--purge-home]`

Without `--yes`: prints what would be removed and exits 0 without changes. With
`--yes`: removes `.kernel/` for this project and its machine registry entry.
`--purge-home` additionally removes `~/.kernel/` (global config and registry
for all projects; other projects' own `.kernel/` directories are untouched).

## Context and knowledge

### `kernel context [--query TEXT] [--max-tokens N] [--session ID] [--show-meta]`

Prints a context pack: critical rules section (never omitted) followed by
ranked, budgeted project knowledge. Human mode prints only the pack text;
`--json` / `--show-meta` prints the complete `ContextPack` object (included and
omitted items, overhead bytes, baseline tokens, estimated savings, usage
recorded flag). Records a `context.pack` usage event with an explicit
**estimate** of savings and KERNEL overhead bytes. `--max-tokens` minimum is 64.

### `kernel knowledge list [--kind KIND] [--provenance PROV] [--critical] [--tag TAG] [--fresh] [--limit N]`

Lists knowledge entries. `--fresh` excludes stale entries. Output includes
provenance, critical flag and stale state.

### `kernel knowledge search QUERY [--limit N] [--include-stale]`

FTS5 prefix search over fresh knowledge (or all with `--include-stale`).

### `kernel knowledge add --kind KIND --title TITLE --content TEXT [--source SRC] [--tag TAG]... [--critical] [--provenance PROV] [--confidence F]`

Adds knowledge. Human-created entries default to `user_confirmed` with source
`user`. Text passes through the configured redactor before storage. `--critical`
is only accepted for `verified_fact` or `user_confirmed` (storage invariant).
`imported_untrusted` entries are capped at confidence 0.5 and cannot be
critical.

Kinds: `identity`, `architecture`, `feature`, `component`, `decision`,
`rejected_approach`, `convention`, `constraint`, `issue`, `status`, `fact`,
`unknown`. Provenances: `verified_fact`, `inferred`, `user_confirmed`,
`unknown`, `imported_untrusted`.

### `kernel knowledge show ID` / `knowledge remove ID`

Show details or delete an entry.

### `kernel knowledge confirm ID`

Promotes an entry to `user_confirmed`, confidence 1.0, clears stale state,
refreshes `observed_at`, and records an audit entry. Use this to promote
agent-submitted (untrusted) notes.

### `kernel knowledge rebuild-index`

Rebuilds the FTS5 table from the authoritative `knowledge` table.

## Policies

### `kernel policies list`

Shows compiled rules (built-in lists plus explicit rules) and compiled count.

### `kernel policies check ACTION TARGET [--session ID]`

Evaluates a deterministic policy decision and records an audit entry. Actions:
`file_write`, `file_delete`, `command`, `dependency_add`, `deploy`, `network`.
Exit code 0 (allow), 10 (require approval), 20 (deny). Policies are advisory
unless a blocking harness hook enforces them; `doctor` reports the difference.

## Sessions

- `kernel sessions list [--all] [--limit N]` — active sessions by default.
- `kernel sessions register --harness NAME [--external-id ID] [--name NAME] [--worktree PATH] [--metadata JSON_OBJECT]`
- `kernel sessions heartbeat SESSION`
- `kernel sessions end SESSION`

Registering again with the same `harness` + `external_id` resumes the session.

## Tasks

- `kernel tasks list [--status STATUS] [--owner SESSION] [--all] [--limit N]`
  — non-terminal tasks by default; `--status` implies including that status.
- `kernel tasks add TITLE [--description TEXT] [--priority low|normal|high|urgent] [--file PATH]... [--depends-on TASK]... [--session SESSION] [--allow-duplicate]`
  — refuses duplicate active titles unless `--allow-duplicate`; reports
  overlapping declared files; records actor as creator.
- `kernel tasks show TASK_ID`
- `kernel tasks claim TASK_ID --session SESSION`
- `kernel tasks release TASK_ID --session SESSION`
- `kernel tasks complete TASK_ID --evidence TEXT [--session SESSION]`
  — evidence is mandatory; unfinished dependencies block completion.
- `kernel tasks status TASK_ID STATUS [--session SESSION] [--note TEXT]`
  — `open`, `in_progress`, `blocked`, `abandoned` (`done` requires `complete`).
- `kernel tasks update TASK_ID [--description TEXT] [--priority P] [--file PATH]... [--session SESSION]`
- `kernel tasks dep-add TASK_ID DEPENDS_ON` / `tasks dep-remove TASK_ID DEPENDS_ON`
  — cycles are rejected.
- `kernel tasks handoff TASK_ID --from SESSION --to SESSION [--note TEXT]`
  — transfers ownership to an active target session and sends a `handoff`
  message.

## Locks

Resource names without a `:` prefix are treated as project files
(`src/lib.rs` → `file:src/lib.rs`); other namespaces such as `db:primary` are
kept as-is. Locks are cooperative and expire by TTL (default
`coordination.lock_ttl_seconds`).

- `kernel locks list [--all]` — active locks (or include expired with `--all`).
- `kernel locks acquire RESOURCE --session SESSION [--mode shared|exclusive] [--reason TEXT] [--ttl SECONDS]`
- `kernel locks release RESOURCE (--session SESSION | --force)`
- `kernel locks renew RESOURCE --session SESSION [--ttl SECONDS]`
- `kernel locks expire` — removes expired locks.

## Messages

- `kernel messages send --from SESSION [--to SESSION] [--task TASK] [--kind finding|update|handoff|status|question] BODY`
  — omit `--to` to broadcast to all other sessions.
- `kernel messages inbox --session SESSION [--all] [--limit N]` — unread by default.
- `kernel messages read --session SESSION MESSAGE_ID` — only the recipient can
  mark a direct message read.

## Audit, usage and failures

- `kernel audit list [--limit N] [--outcome allow|deny|require_approval|info|error] [--action NAME] [--subject S] [--since TS]`
- `kernel audit prune` — applies configured retention to audit records, usage
  events and ended sessions.
- `kernel audit export [--limit N] [--outcome ...] [--action ...] [--since TS] [--output FILE] [--force]`
  — JSON Lines to stdout or a file (refuses existing files without `--force`).
- `kernel usage summary [--since TS]` — separates measured tokens, estimated
  tokens saved, bytes returned, KERNEL overhead bytes and net estimated tokens
  saved (estimated savings minus overhead).
- `kernel usage list [--limit N] [--since TS]`
- `kernel failures list [--all] [--limit N]` — failure signatures ordered by
  repeat count with sample output.
- `kernel failures resolve SIGNATURE`

## Checkpoints and restore

- `kernel checkpoint create [--label TEXT]` — snapshots all indexed files that
  exist on disk into `.kernel/checkpoints/<id>/` with a SHA-256 manifest.
- `kernel checkpoint list`
- `kernel checkpoint show ID`
- `kernel restore ID [--yes]` — without `--yes` prints a preview
  (`create`/`overwrite`/`unchanged`, plus missing snapshot blobs) and writes
  nothing. With `--yes` applies after path-safety checks and SHA-256
  verification. Files created after the snapshot are never deleted.

## Plugins

- `kernel plugins list` — discovers `.kernel/plugins/<name>/kernel-plugin.toml`,
  validates and shows trust state (`disabled`, `untrusted`, `loadable`).
- `kernel plugins validate` — exits 1 if any manifest is invalid.

Phase 1 validates declarative manifests only; no plugin code is executed.
Plugins are disabled by default and require explicit `plugins.trusted` entries.

## Integrations and protocols

### `kernel integrate claude-code [--print | --yes]`

Prints `.claude/settings.json` hook and `.mcp.json` snippets, or with `--yes`
merges them into existing JSON files without dropping unrelated keys, backing
up modified existing files under `.kernel/backups/integrate-<timestamp>/`.
Re-running is idempotent. Invalid existing JSON aborts without modifying files.

### `kernel mcp [--session SESSION]`

Runs the dual-era MCP stdio server (see [MCP Server](/guide/mcp)). Requires an
initialized project; stdout is reserved for protocol messages.

### `kernel hook claude-code`

Hook entry point: reads a Claude Code hook JSON payload from stdin and writes
the harness response (if any) to stdout. Runtime problems are reported on
stderr and exit 0 (fail-open so agents are not broken); unknown adapter names
exit 1 when invoked directly.
