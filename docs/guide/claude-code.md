# Claude Code Integration

Claude Code is the first native hook adapter. The mechanism is verified against
official documentation (2026-12-18):

- Hooks: `https://code.claude.com/docs/en/hooks`
- MCP: `https://code.claude.com/docs/en/mcp`
- Memory: `https://code.claude.com/docs/en/memory`

`kernel-adapter-claude-code` has automated tests for hook payload normalization
and response shapes. `runtime_tested` remains `false` in the capability registry
until a live end-to-end session test is recorded (see backlog).

## What KERNEL uses

| Claude Code event | KERNEL behaviour |
| --- | --- |
| `PreToolUse` | Normalizes the tool input, maps shell/write/delete/deploy tools to a policy action, evaluates deterministic policy, records an audit entry, and returns `permissionDecision` `deny` or `ask` when a rule matches. Safe actions produce no output (Claude Code's own permission flow continues). |
| `SessionStart` | Registers/touches a session and may return additional context (critical rules and a short project orientation). |
| `UserPromptSubmit` | Records the prompt event and injects relevant context if configured. |
| `PostToolUse` / `PostToolUseFailure` | Records observable outcomes (and repeated failures) without claiming to block the already-executed tool. Returns feedback/context via `systemMessage`. |
| `SessionEnd` | Ends the KERNEL session and updates audit/last-seen state. |

KERNEL never claims `PostToolUse` can undo a tool call.

## Manual setup

1. Initialize the project and build/install `kernel` on your `PATH`:

   ```bash
   kernel init
   kernel doctor
   ```

2. Print the snippets:

   ```bash
   kernel integrate claude-code --print
   ```

3. Merge the `hooks` fragment into `.claude/settings.json` (project, shared)
   or `.claude/settings.local.json` (personal, not committed):

   ```json
   {
     "hooks": {
       "PreToolUse": [
         {
           "matcher": "*",
           "hooks": [
             { "type": "command", "command": "kernel hook claude-code", "timeout": 10 }
           ]
         }
       ],
       "SessionStart": [
         { "hooks": [{ "type": "command", "command": "kernel hook claude-code", "timeout": 10 }] }
       ],
       "UserPromptSubmit": [
         { "hooks": [{ "type": "command", "command": "kernel hook claude-code", "timeout": 10 }] }
       ],
       "PostToolUse": [
         { "hooks": [{ "type": "command", "command": "kernel hook claude-code", "timeout": 10 }] }
       ],
       "SessionEnd": [
         { "hooks": [{ "type": "command", "command": "kernel hook claude-code", "timeout": 10 }] }
       ]
     }
   }
   ```

4. Add KERNEL as an MCP server in `.mcp.json`:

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

   Project `.mcp.json` servers require approval in Claude Code.

5. Restart Claude Code (or open `/hooks` / `/mcp` to review). Run
   `kernel doctor` afterwards: it checks hook config parse health and warns if
   policy rules exist without any detected KERNEL hook configuration.

## Testing the hook command manually

Feed a documented payload shape to the hook binary:

```bash
echo '{"hook_event_name":"PreToolUse","session_id":"demo","cwd":".","tool_name":"Bash","tool_input":{"command":"git push origin main"}}' | kernel hook claude-code
```

With default policies this returns `permissionDecision: "ask"` for `git push`.
Writing to `.env` returns `permissionDecision: "deny"`. Safe commands such as
`cargo test` produce no stdout.

## Windows notes

Per Claude Code documentation, hooks without an explicit shell can run under
PowerShell on Windows when Git for Windows is absent. If `kernel` is installed
as `kernel.exe` on `PATH`, `kernel hook claude-code` works there too. For
reproducible behaviour prefer an explicit executable path in the command if
your environment requires it.

## Limits and caveats

- This is a guardrail, not a security sandbox. Shell obfuscation can evade
  static glob matching; policies are deterministic and explainable, not a full
  shell parser.
- Only explicitly configured Claude Code hooks enforce policy. The MCP server
  alone cannot block tool calls.
- Hook payloads are treated as event data. KERNEL does not read Claude Code
  transcripts in Phase 1 (`~/.claude/projects/...jsonl` format is documented as
  internal and unstable).
- Project `.claude/settings.json` hooks may require review/trust depending on
  Claude Code's current security settings.
