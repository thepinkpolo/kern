# MCP Server

`kernel mcp` exposes an initialized project to any MCP client over stdio. It
speaks both MCP eras observed in Phase 0 research:

- **Modern stateless (`2026-07-28`)**: `server/discover`, request `_meta`
  protocol version/capabilities, `resultType: "complete"`, server info in
  `_meta`, `-32022` for unsupported versions.
- **Legacy handshake (`2025-11-25`)**: `initialize`,
  `notifications/initialized`, optional `ping`.

Run it from the project root (or pass a session id):

```bash
kernel mcp
kernel mcp --session ses_abc123...
```

The server opens `.kernel/state/kernel.db`, registers an `mcp` session if no
session is given, and serves newline-delimited JSON-RPC on stdin/stdout.
Diagnostics belong on stderr; stdout contains only protocol messages.

## Client configuration

Claude Code (`.mcp.json` in the project root):

```json
{
  "mcpServers": {
    "kernel": {
      "type": "stdio",
      "command": "kernel",
      "args": ["mcp"]
    }
  }
}
```

Codex (`~/.codex/config.toml` or trusted `.codex/config.toml`):

```toml
[mcp_servers.kernel]
command = "kernel"
args = ["mcp"]
```

Cursor (`.cursor/mcp.json`), Gemini CLI (`.gemini/settings.json`), Cline
(`cline_mcp_settings.json`) and other clients that accept the `mcpServers`
shape use the same command and args. OpenCode V2 uses
`mcp.servers.kernel = { type = "local", command = ["kernel", "mcp"] }` and
Kilo Code uses the `mcp` key in `kilo.json(c)` with a `command` array. Check
your harness's current documentation; client config keys change more often
than MCP itself.

`kernel integrate claude-code --print` prints ready-to-paste `.mcp.json` and
hook snippets.

## Tools

| Tool | Purpose |
| --- | --- |
| `kernel_context` | Budgeted context pack with critical rules + relevant knowledge for a `query`. Records an estimated usage event. |
| `kernel_search_knowledge` | FTS5 prefix search over knowledge; returns provenance, source, confidence and staleness metadata. |
| `kernel_add_knowledge` | Adds an **unverified** note stored as `imported_untrusted`, redacted, never critical. A human can confirm it later with `kernel knowledge confirm <id>`. |
| `kernel_status` | Knowledge counts, indexed files, sessions, open tasks and active locks. |
| `kernel_list_tasks` | List tasks with owner, dependencies and evidence. |
| `kernel_create_task` | Create a task owned by the MCP session; refuses duplicate active titles, reports overlapping files. |
| `kernel_claim_task` | Claim an open task for this session. |
| `kernel_complete_task` | Mark a task done with mandatory evidence and dependency checks. |
| `kernel_set_task_status` | Transition to open / in_progress / blocked / abandoned. |
| `kernel_send_message` | Direct or broadcast project-scoped message, optionally attached to a task. |
| `kernel_inbox` | Messages addressed to this session plus broadcasts from others. |
| `kernel_mark_message_read` | Mark a message read (recipient only for direct messages). |
| `kernel_check_policy` | Evaluate deterministic policy for `file_write`, `file_delete`, `command`, `dependency_add`, `deploy` or `network`; records an audit entry. |
| `kernel_report_failure` | Record a failure; repeated signatures are detected across sessions. |

Tool execution failures are returned as MCP tool results with `isError: true`.
Protocol errors (unknown tool/method, bad params, parse errors, unsupported
protocol version) use JSON-RPC error codes.

## Resources

| URI | Content |
| --- | --- |
| `kernel://project/overview` | Identity, counts, unknown gaps |
| `kernel://project/architecture` | Architecture/component/feature/constraint knowledge |
| `kernel://project/decisions` | Decisions and rejected approaches (never fabricated) |
| `kernel://project/status` | Status notes, sessions, tasks, failures |
| `kernel://project/policies` | Effective deterministic policy config |
| `kernel://project/knowledge` | All knowledge with provenance labels |
| `kernel://project/tasks` | Tasks grouped by status |

Unknown resource URIs return JSON-RPC error `-32002`.

## Security properties

- Context packs keep critical rules in a trusted section and wrap untrusted
  entries in `<untrusted>` framing.
- `kernel_add_knowledge` always stores `imported_untrusted`, rejects critical
  status implicitly, redacts secrets and audits the addition.
- Policy checks over MCP are **advisory**: the server records the decision and
  returns it, but only a configured blocking harness hook can prevent an
  action.
- The server makes no network calls and never modifies harness configuration.
