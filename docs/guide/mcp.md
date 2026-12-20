# MCP Server

`kern mcp` exposes an initialized project to any MCP client over stdio. It
speaks both MCP eras observed in Phase 0 research:

- **Modern stateless (`2026-07-28`)**: `server/discover`, request `_meta`
  protocol version/capabilities, `resultType: "complete"`, server info in
  `_meta`, `-32022` for unsupported versions.
- **Legacy handshake (`2025-11-25`)**: `initialize`,
  `notifications/initialized`, optional `ping`.

Run it from the project root (or pass a session id):

```bash
kern mcp
kern mcp --session ses_abc123...
```

The server opens `.kern/state/kern.db`, refreshes the project index
automatically (forced on server open, throttled by `automation` settings on
`kern_context` calls), registers an `mcp` session if no session is given, and
serves newline-delimited JSON-RPC on stdin/stdout. Diagnostics belong on stderr;
stdout contains only protocol messages. Refresh errors are fail-open and logged
to stderr so a transient scan problem never prevents connecting.

## Client configuration

Claude Code (`.mcp.json` in the project root):

```json
{
  "mcpServers": {
    "kern": {
      "type": "stdio",
      "command": "kern",
      "args": ["mcp"]
    }
  }
}
```

Codex (`~/.codex/config.toml` or trusted `.codex/config.toml`):

```toml
[mcp_servers.kern]
command = "kern"
args = ["mcp"]
```

Cursor (`.cursor/mcp.json`), Gemini CLI (`.gemini/settings.json`), Cline
(`cline_mcp_settings.json`) and other clients that accept the `mcpServers`
shape use the same command and args. OpenCode V2 uses
`mcp.servers.kern = { type = "local", command = ["kern", "mcp"] }` and
Kilo Code uses the `mcp` key in `kilo.json(c)` with a `command` array. Check
your harness's current documentation; client config keys change more often
than MCP itself.

`kern integrate claude-code --print` prints ready-to-paste `.mcp.json` and
hook snippets.

**Live verification (2026-12-18):** with Claude Code 2.1.352 in an isolated
config directory, `claude mcp add -s local kern -- kern mcp` followed by
`claude mcp list` reported `kern ... ✔ Connected`. Project-scope `.mcp.json`
servers require approval in Claude Code and were not health-checked by its
CLI. Codex 0.179.0 (`codex mcp list`) and OpenCode 2.6.3 (`opencode debug
config`) parsed the corresponding config entries; live tool invocation was not
performed for those clients. Other clients are documented-configuration only
and not live-verified yet.

## Tools

| Tool | Purpose |
| --- | --- |
| `kern_context` | Budgeted context pack with critical rules + relevant knowledge for a `query`. Refreshes automatically when throttled interval elapsed; records an estimated usage event. |
| `kern_recover_session` | Build a redacted `<kern-recovery>` bundle for a session (default this MCP session) with handoff messages, owned tasks, unresolved failures and context; optional `session_id`, `query`, `max_tokens`. |
| `kern_search_knowledge` | FTS5 prefix search over knowledge; returns provenance, source, confidence and staleness metadata. |
| `kern_add_knowledge` | Adds an **unverified** note stored as `imported_untrusted`, redacted, never critical. A human can confirm it later with `kern knowledge confirm <id>`. |
| `kern_status` | Knowledge counts, indexed files, sessions, open tasks and active locks. |
| `kern_list_tasks` | List tasks with owner, dependencies and evidence. |
| `kern_create_task` | Create a task owned by the MCP session; refuses duplicate active titles, reports overlapping files. |
| `kern_claim_task` | Claim an open task for this session. |
| `kern_complete_task` | Mark a task done with mandatory evidence, dependency checks and optional configured quality-gate evidence. |
| `kern_set_task_status` | Transition to open / in_progress / blocked / abandoned. |
| `kern_send_message` | Direct or broadcast project-scoped message, optionally attached to a task. |
| `kern_inbox` | Messages addressed to this session plus broadcasts from others. |
| `kern_mark_message_read` | Mark a message read (recipient only for direct messages). |
| `kern_check_policy` | Evaluate deterministic policy for `file_write`, `file_delete`, `command`, `dependency_add`, `deploy` or `network`; records an audit entry. |
| `kern_report_failure` | Record a failure; repeated signatures are detected across sessions. |
| `kern_record_usage` | Record measured token usage for this MCP session (`operation`, `input_tokens`, `output_tokens`, `measured_tokens`, `source`). Strict validation; stays separate from estimates and is audited/redacted. |

Tool execution failures are returned as MCP tool results with `isError: true`.
Protocol errors (unknown tool/method, bad params, parse errors, unsupported
protocol version) use JSON-RPC error codes.

## Resources

| URI | Content |
| --- | --- |
| `kern://project/overview` | Identity, counts, unknown gaps |
| `kern://project/architecture` | Architecture/component/feature/constraint knowledge |
| `kern://project/decisions` | Decisions and rejected approaches (never fabricated) |
| `kern://project/status` | Status notes, sessions, tasks, failures |
| `kern://project/policies` | Effective deterministic policy config |
| `kern://project/knowledge` | All knowledge with provenance labels |
| `kern://project/tasks` | Tasks grouped by status |

Unknown resource URIs return JSON-RPC error `-32002`.

## Security properties

- Context packs keep critical rules in a trusted section and wrap untrusted
  entries in `<untrusted>` framing.
- `kern_add_knowledge` always stores `imported_untrusted` (owner `mcp`),
  rejects critical status implicitly, redacts title/content/source/tags using
  machine-level extra patterns too, and audits the addition.
- `kern_search_knowledge` redacts output and wraps untrusted hits in
  `<untrusted>` framing (`framing: "untrusted"`); task/message payloads carry
  data-not-instructions notes and are redacted. Invalid non-object `params` or
  `arguments` return JSON-RPC `-32602`.
- `kern_recover_session` redacts session/message/task/failure fields and escapes
  `<kern-recovery>`, `<kern-context>` and `<untrusted>` framing tags.
- `kern_record_usage` validates non-negative/consistent token counts, requires a
  registered session, redacts source, and stores measured tokens separately
  from estimated savings.
- Policy checks over MCP are **advisory**: the server records the decision and
  returns it, but only a configured blocking harness hook can prevent an
  action.
- The server makes no network calls and never modifies harness configuration.
