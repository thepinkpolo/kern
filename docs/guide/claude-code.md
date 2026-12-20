# Claude Code Integration

Claude Code is the first native hook adapter. The mechanism is verified against
official documentation (2026-12-18):

- Hooks: `https://code.claude.com/docs/en/hooks`
- MCP: `https://code.claude.com/docs/en/mcp`
- Memory: `https://code.claude.com/docs/en/memory`

`kern-adapter-claude-code` has 19 unit tests plus 4 documented fixture
contract tests (`tests/contract_fixtures.rs`) for hook payload normalization,
schema-drift degradation, output shapes and command detection, and the CLI
integration suite drives `kern hook claude-code` as a subprocess. **Live
verification (2026-12-18):** the MCP server was added as a local MCP server via
the real Claude Code 2.1.352 CLI in an isolated config directory and
`claude mcp list` reported `kern ... ✔ Connected`. `runtime_tested` remains
`false` in the capability registry because live hook execution inside a real
Claude Code session (model-driven tool calls through `PreToolUse`) has not been
recorded yet; see the backlog. Automated tests use fixtures/mocks only and make
no model or API requests.

## What Kern uses

| Claude Code event | Kern behaviour |
| --- | --- |
| `PreToolUse` | Normalizes the tool input, maps shell/write/delete/deploy tools to a policy action, evaluates deterministic policy, records an audit entry, and returns `permissionDecision` `deny` or `ask` when a rule matches. Safe actions produce no output (Claude Code's own permission flow continues). |
| `SessionStart` | Registers/touches a session and returns a budgeted context pack (critical rules + relevant knowledge) as `additionalContext`. |
| `UserPromptSubmit` | Builds a task-relevant context pack for the prompt and returns it as `additionalContext`. |
| `PostToolUse` | Accepted for observability but does not store successful tool calls or claim to block/undo the tool. |
| `PostToolUseFailure` | Redacts the command/output, records a normalized failure signature and returns `systemMessage` feedback when the same failure has occurred before. |
| `PreCompact` | Audit-only; no stdout response. |
| `Stop` | Audit-only; triggers a throttled automatic index refresh when `automation.auto_refresh` is enabled. |
| `SessionEnd` | Forces an automatic refresh, ends the Kern session and updates audit/last-seen state. |

`SessionStart` forces an automatic incremental refresh before building context;
`UserPromptSubmit` and `Stop` refresh when `automation.refresh_interval_seconds`
has elapsed. Refresh errors are fail-open and logged to stderr. `PostToolUse`
does not claim to undo a tool call; only `PreToolUse` blocking is claimed.

Kern never claims `PostToolUse` can undo a tool call.

## Manual setup

1. Initialize the project and build/install `kern` on your `PATH`:

   ```bash
   kern init
   kern doctor
   ```

2. Print the snippets:

   ```bash
   kern integrate claude-code --print
   ```

3. Merge the `hooks` fragment into `.claude/settings.json` (project, shared)
   or `.claude/settings.local.json` (personal, not committed), or run
   `kern integrate claude-code --yes` to merge safely with backups, atomic
   writes, rollback and conflict reporting. The generated hooks are: 

   ```json
   {
     "hooks": {
       "PreToolUse": [
         {
           "matcher": "*",
           "hooks": [
             { "type": "command", "command": "kern hook claude-code", "timeout": 10 }
           ]
         }
       ],
       "SessionStart": [
         { "hooks": [{ "type": "command", "command": "kern hook claude-code", "timeout": 10 }] }
       ],
       "UserPromptSubmit": [
         { "hooks": [{ "type": "command", "command": "kern hook claude-code", "timeout": 10 }] }
       ],
       "PostToolUse": [
         { "hooks": [{ "type": "command", "command": "kern hook claude-code", "timeout": 10 }] }
       ],
       "PostToolUseFailure": [
         { "hooks": [{ "type": "command", "command": "kern hook claude-code", "timeout": 10 }] }
       ],
       "Stop": [
         { "hooks": [{ "type": "command", "command": "kern hook claude-code", "timeout": 10 }] }
       ],
       "SessionEnd": [
         { "hooks": [{ "type": "command", "command": "kern hook claude-code", "timeout": 10 }] }
       ]
     }
   }
   ```

4. Add Kern as an MCP server in `.mcp.json`:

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

   Project `.mcp.json` servers require approval in Claude Code.

5. Restart Claude Code (or open `/hooks` / `/mcp` to review). Run
   `kern doctor` afterwards: it checks hook config parse health and lifecycle
   completeness, warns if policy rules exist without any detected Kern hook
   configuration, warns if `kern` is not on PATH for hook commands, reports
   SHA-256 index freshness and lists coexisting memory/hook/MCP systems or an
   unrelated `mcpServers.kern` collision. Existing unrelated hooks/MCP entries
   are preserved; conflicts are reported and never overwritten.

## Testing the hook command manually

Feed a documented payload shape to the hook binary:

```bash
echo '{"hook_event_name":"PreToolUse","session_id":"demo","cwd":".","tool_name":"Bash","tool_input":{"command":"git push origin main"}}' | kern hook claude-code
```

With default policies this returns `permissionDecision: "ask"` for `git push`.
Writing to `.env` returns `permissionDecision: "deny"`. Safe commands such as
`cargo test` produce no stdout.

## Windows notes

Per Claude Code documentation, hooks without an explicit shell can run under
PowerShell on Windows when Git for Windows is absent. If `kern` is installed
as `kern.exe` on `PATH`, `kern hook claude-code` works there too. For
reproducible behaviour prefer an explicit executable path in the command if
your environment requires it.

## Limits and caveats

- This is a guardrail, not a security sandbox. Shell obfuscation can evade
  static glob matching; policies are deterministic and explainable, not a full
  shell parser.
- Only explicitly configured Claude Code hooks enforce policy. The MCP server
  alone cannot block tool calls.
- Hook payloads are treated as event data. Kern does not read Claude Code
  transcripts in v0.2.0 (`~/.claude/projects/...jsonl` format is documented as
  internal and unstable); measured usage can be reported explicitly via
  `kern usage record` or MCP `kern_record_usage` by a wrapper.
- A live hook execution session (model-driven tool calls) is still pending;
  fixture, contract, subprocess, timeout and fail-open behavior are covered by
  deterministic tests only. No automated test starts a model session.
- Project `.claude/settings.json` hooks may require review/trust depending on
  Claude Code's current security settings.
