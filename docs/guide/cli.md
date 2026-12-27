# CLI Reference

Global options:

```
kern [--json] [--dir <DIR>] <command> [options]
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

### `kern init [PATH] [--name NAME] [--description TEXT] [--no-index]`

Creates `.kern/` (config, `.gitignore`, state DB, exports, checkpoints,
plugins dirs), reconstructs a verified baseline, writes exports and updates the
machine registry entry. It does not create machine-level `config.toml` and
never modifies existing source or harness config. Refuses to run if `.kern/`
already exists. `--no-index` skips scanning/knowledge creation.

### `kern doctor`

Read-only diagnostics. Opens the database with SQLite read-only flags and never
writes. Reports environment, project config, DB schema v3/integrity/FTS5,
knowledge staleness/age, SHA-256 index freshness (`index_stale` when the
working tree differs), exports, sessions/locks/tasks conflicts, retention
drift, plugin manifests, checkpoint manifests, broken hook/config JSON/TOML,
installed harness CLIs, structured Claude Code hook events (including lifecycle
coverage and whether `kern` resolves on PATH), automation wiring,
coexistence overlaps and MCP `kern` name collisions, and whether policy rules
are backed by a structured Claude Code `PreToolUse` command hook invoking
`kern hook claude-code`. Exits 1 if any diagnostic has severity `error`.

### `kern status`

Overview: project id/name, DB path/size, knowledge counts by kind, indexed
files, active/stale sessions, open tasks, active locks, unresolved failures and
usage summary.

### `kern index [--rebuild]`

Manual incremental refresh of the file index and derived knowledge; updates
exports. After one-time hook/MCP integration, normal operation refreshes
automatically (subject to `[automation]` settings), so this is mainly for
explicit control/rebuilding. `--rebuild` re-derives all derived knowledge
(user-confirmed knowledge is preserved).

### `kern export`

Writes `ARCHITECTURE.md`, `DECISIONS.md`, `KNOWLEDGE.md`, `OVERVIEW.md`,
`POLICIES.md`, `STATUS.md` and `knowledge.json` into `.kern/exports/`.

### `kern uninstall [--yes] [--purge-home] [--keep-integration]`

Without `--yes`: prints what would be removed and exits 0 without changes. With
`--yes`: removes `.kern/`, the machine registry entry, and Kern's hooks and MCP
entry from the harness settings (`--keep-integration` leaves those). Integration
backups move to `KERN_HOME/backups`. A hook command you combined with Kern's is
kept and reported.
`--purge-home` additionally removes only recognized Kern files from `KERN_HOME`
(`config.toml`, `registry.json`, registry temp/lock entries), lists and
preserves any unrelated files, and removes the directory only when empty.
Other projects' own `.kern/` directories are untouched.

## Context and knowledge

### `kern locate <QUERY>... [--limit N]`

Prints likely definitions for a prompt as `path:line`, using the local symbol
index. Prints nothing when no definition clearly stands out.

### `kern context [--query TEXT] [--max-tokens N] [--session ID] [--recover] [--show-meta]`

Prints a context pack: critical rules section (never omitted) followed by
ranked, budgeted project knowledge. Human mode prints only the pack text;
`--json` / `--show-meta` prints the complete `ContextPack` object (included and
omitted items, overhead bytes, baseline tokens, estimated savings, usage
recorded flag). Records a `context.pack` usage event with an explicit
**estimate** of savings and Kern overhead bytes. `--max-tokens` minimum is 64.

With `--recover --session ID`, prints a redacted `<kern-recovery>` bundle
combining session metadata, recent handoff messages addressed to the session
(plus broadcasts), its owned non-terminal tasks, unresolved project failures and
a normal budgeted context pack. `--json` emits a `RecoveryPack` object. Missing
sessions and `--recover` without `--session` are errors; dynamic text is
redacted and escaped so it cannot close the framing envelope.

### `kern knowledge list [--kind KIND] [--provenance PROV] [--critical] [--tag TAG] [--fresh] [--limit N]`

Lists knowledge entries. `--fresh` excludes stale entries. Output includes
provenance, critical flag and stale state.

### `kern knowledge search QUERY [--limit N] [--include-stale]`

FTS5 prefix search over fresh knowledge (or all with `--include-stale`).

### `kern knowledge add --kind KIND --title TITLE --content TEXT [--source SRC] [--tag TAG]... [--critical] [--provenance PROV] [--confidence F]`

Adds knowledge. Human-created entries default to `user_confirmed` with source
`user`. Text passes through the configured redactor before storage. `--critical`
is only accepted for `verified_fact` or `user_confirmed` (storage invariant).
`imported_untrusted` entries are capped at confidence 0.5 and cannot be
critical.

Kinds: `identity`, `architecture`, `feature`, `component`, `decision`,
`rejected_approach`, `convention`, `constraint`, `issue`, `status`, `fact`,
`unknown`. Provenances: `verified_fact`, `inferred`, `user_confirmed`,
`unknown`, `imported_untrusted`.

### `kern knowledge show ID` / `knowledge remove ID`

Show details or delete an entry.

### `kern knowledge confirm ID`

Promotes an entry to `user_confirmed`, confidence 1.0, clears stale state,
refreshes `observed_at`, and records an audit entry. Use this to promote
agent-submitted (untrusted) notes.

### `kern knowledge rebuild-index`

Rebuilds the FTS5 table from the authoritative `knowledge` table.

## Policies

### `kern policies list`

Shows compiled rules (built-in lists plus explicit rules) and compiled count.

### `kern policies check ACTION TARGET [--session ID]`

Evaluates a deterministic policy decision and records an audit entry (with
redacted target/details). File targets are relativized against the project
root so absolute paths match protected-path rules; commands are normalized
across quotes, substitutions, common wrappers, executable basenames, `git`
global options and destructive `rm` variants. Actions: `file_write`,
`file_delete`, `command`, `dependency_add`, `deploy`, `network`. Exit code 0
(allow), 10 (require approval), 20 (deny). Policies are advisory unless a
blocking harness hook enforces them; `doctor` reports the difference. Matching
is a hardened heuristic, not a full shell sandbox.

## Sessions

- `kern sessions list [--all] [--limit N]` — active sessions by default.
- `kern sessions register --harness NAME [--external-id ID] [--name NAME] [--worktree PATH] [--metadata JSON_OBJECT]`
- `kern sessions heartbeat SESSION`
- `kern sessions end SESSION`

Registering again with the same `harness` + `external_id` resumes the session.

## Tasks

- `kern tasks list [--status STATUS] [--owner SESSION] [--all] [--limit N]`
  — non-terminal tasks by default; `--status` implies including that status.
- `kern tasks add TITLE [--description TEXT] [--priority low|normal|high|urgent] [--file PATH]... [--depends-on TASK]... [--session SESSION] [--allow-duplicate]`
  — refuses duplicate active titles unless `--allow-duplicate`; reports
  overlapping declared files; records actor as creator.
- `kern tasks show TASK_ID`
- `kern tasks claim TASK_ID --session SESSION`
- `kern tasks release TASK_ID --session SESSION`
- `kern tasks complete TASK_ID --evidence TEXT [--session SESSION]`
  — evidence is mandatory; unfinished dependencies block completion. When
  `checks.require_for_task_completion` is true and gates are configured, every
  configured gate must also have a passing recorded run for this task newer
  than the task's last update (see `kern check run --task TASK_ID`).
- `kern tasks status TASK_ID STATUS [--session SESSION] [--note TEXT]`
  — `open`, `in_progress`, `blocked`, `abandoned` (`done` requires `complete`).
- `kern tasks update TASK_ID [--description TEXT] [--priority P] [--file PATH]... [--session SESSION]`
- `kern tasks dep-add TASK_ID DEPENDS_ON` / `tasks dep-remove TASK_ID DEPENDS_ON`
  — cycles are rejected.
- `kern tasks handoff TASK_ID --from SESSION --to SESSION [--note TEXT]`
  — transfers ownership to an active target session and sends a `handoff`
  message.

## Locks

Resource names without a `:` prefix are treated as project files
(`src/lib.rs` → `file:src/lib.rs`); other namespaces such as `db:primary` are
kept as-is. Locks are cooperative and expire by TTL (default
`coordination.lock_ttl_seconds`).

- `kern locks list [--all]` — active locks (or include expired with `--all`).
- `kern locks acquire RESOURCE --session SESSION [--mode shared|exclusive] [--reason TEXT] [--ttl SECONDS]`
- `kern locks release RESOURCE (--session SESSION | --force)`
- `kern locks renew RESOURCE --session SESSION [--ttl SECONDS]`
- `kern locks expire` — removes expired locks.

## Messages

- `kern messages send --from SESSION [--to SESSION] [--task TASK] [--kind finding|update|handoff|status|question] BODY`
  — omit `--to` to broadcast to all other sessions.
- `kern messages inbox --session SESSION [--all] [--limit N]` — unread by default.
- `kern messages read --session SESSION MESSAGE_ID` — only the recipient can
  mark a direct message read.

## Audit, usage and failures

- `kern audit list [--limit N] [--outcome allow|deny|require_approval|info|error] [--action NAME] [--subject S] [--since TS]`
- `kern audit prune` — applies configured retention to audit records, usage
  events and ended sessions.
- `kern audit export [--limit N] [--outcome ...] [--action ...] [--since TS] [--output FILE] [--force]`
  — JSON Lines to stdout or a file (refuses existing files without `--force`).
- `kern usage summary [--since TS]` - separates measured tokens (reported via
  `kern usage record` / MCP `kern_record_usage`), signed estimated tokens saved (each context estimate is
  already net of framing overhead), bytes returned, Kern overhead bytes, and the
  sum of signed net estimates. Negative estimates are reported when a generous
  budget includes more metadata than the compact baseline dump.
- `kern usage sessions [--limit N]` — reads this project's local Claude Code
  transcripts and prints measured tokens per session. Stores no conversation text.
- `kern usage list [--limit N] [--since TS]`
- `kern usage record --operation NAME [--session ID] [--input-tokens N] [--output-tokens N] [--measured-tokens N] [--source TEXT] [--details JSON]`
  — records measured token usage reported by a harness/wrapper. At least one
  token figure is required; values must be non-negative; `--measured-tokens`
  must equal input+output when both are given; a supplied session must exist.
  Source/details are redacted; measured tokens are stored separately from
  estimated savings and audited as `usage.record`.
- `kern check run [--gate NAME] [--task TASK_ID] [--session SESSION]`
  — executes configured `[[checks.gates]]` commands locally via the platform
  shell with `checks.timeout_seconds`, records schema v3 `check_runs` evidence
  (status, exit code, duration, redacted/truncated output summary, SHA-256 of
  raw output), audits `check.run` and exits 1 if any selected gate failed or
  timed out. With `--task`, evidence is attached to that task.
- `kern check list [--gate NAME] [--task TASK_ID] [--limit N]`
  — lists recorded gate evidence newest first.
- `kern failures list [--all] [--limit N]` — failure signatures ordered by
  repeat count with sample output.
- `kern failures resolve SIGNATURE`

## Checkpoints and restore

- `kern checkpoint create [--label TEXT]` — snapshots all indexed files that
  exist on disk into `.kern/checkpoints/<id>/` with a SHA-256 manifest.
- `kern checkpoint list`
- `kern checkpoint show ID`
- `kern restore ID [--yes]` - without `--yes` prints a preview
  (`create`/`overwrite`/`unchanged`, plus missing snapshot blobs) and writes
  nothing. With `--yes` refuses missing snapshot blobs or stale previews,
  validates relative paths and symlink/reparse escape attempts, verifies
  SHA-256 blobs and current file state, writes each file atomically and rolls
  back already-written files on failure. Files created after the snapshot are
  never deleted.

## Plugins

- `kern plugins list` — discovers `.kern/plugins/<name>/kern-plugin.toml`,
  validates and shows trust state (`disabled`, `untrusted`, `loadable`).
- `kern plugins validate` — exits 1 if any manifest is invalid.

Phase 1 validates declarative manifests only; no plugin code is executed.
Plugins are disabled by default and require explicit `plugins.trusted` entries.

## Integrations and protocols

### `kern integrate claude-code [--print | --yes | --remove]`

Prints `.claude/settings.json` hook and `.mcp.json` snippets, or with `--yes`
merges them into existing JSON files without dropping unrelated keys or hooks,
backing up modified existing files under `.kern/backups/integrate-<timestamp>/`.
Re-running is idempotent. Both files and shapes are validated before any write;
changed files are written atomically and `.mcp.json` is rolled back if the
settings write fails. An existing `mcpServers.kern` entry that does not invoke
`kern mcp` is preserved and reported in `conflicts` (`complete: false`), never
overwritten. Generated hooks include lifecycle `SessionStart`, `Stop` and
`SessionEnd` for automatic maintenance. `--remove --yes` takes Kern's entries
out again and leaves everything else as it was.

### `kern mcp [--session SESSION]`

Runs the dual-era MCP stdio server (see [MCP Server](/guide/mcp)). Requires an
initialized project; stdout is reserved for protocol messages. Opens fresh
knowledge automatically (forced at server open, throttled on `kern_context`) so
MCP-only harnesses do not need manual `kern index` calls.

### `kern hook claude-code`

Hook entry point: reads a Claude Code hook JSON payload from stdin and writes
the harness response (if any) to stdout. Runtime problems, malformed input,
unknown future events and broken project config are reported on stderr and exit
0 (fail-open so agents are not broken); unknown adapter names exit 1 when
invoked directly. `SessionStart`/`SessionEnd` force an automatic refresh and
`UserPromptSubmit`/`Stop` refresh when the interval elapsed; failures of the
refresh itself also fail open.

## Configuration additions (v0.2.0)

```toml
[automation]
auto_refresh = true            # default
refresh_interval_seconds = 60  # throttle for prompt/stop/MCP context refresh

[checks]
require_for_task_completion = false # set true to require gate evidence
timeout_seconds = 300               # 1..=3600 per gate

[[checks.gates]]
name = "test"
command = "cargo test --workspace --all-targets"
```

`checks.gates` replaces the default empty `gates = []` value when defining
gates; gate names must be unique and commands non-empty. Commands are trusted
developer configuration and run only on explicit `kern check run`.
