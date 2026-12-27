# Claude Code Integration

Claude Code is the first native hook adapter. The mechanism is verified against
official documentation (2026-12-18):

- Hooks: `https://code.claude.com/docs/en/hooks`
- MCP: `https://code.claude.com/docs/en/mcp`
- Memory: `https://code.claude.com/docs/en/memory`

Hook payloads and responses are covered by fixture, contract and subprocess
tests. The hooks also ran in real non-interactive Claude Code sessions during
the measurements in [benchmarks](../benchmarks.md).

## What Kern uses

| Claude Code event | Kern behaviour |
| --- | --- |
| `SessionStart` | Refreshes the index, adopts a fresh clone that carries `.kern/`, and adds recorded rules and decisions plus a short handoff from the previous session. |
| `UserPromptSubmit` | Adds recorded knowledge that matches the prompt (once per session) and up to three likely definitions. Adds nothing when nothing matches. Stores prompts that start with `kern rule:`, `kern decision:` or `kern remember:`. |
| `PreToolUse` | Checks shell commands, writes and deletes against the policy and returns `deny` or `ask`. Allowed calls produce no output. |
| `PostToolUse` | Replaces a long, successful build, test or install output with a version that omits recognised routine lines. The full log stays in `.kern/state/outputs/`. |
| `PostToolUseFailure` | Records a redacted failure signature and tells the agent when the same failure happened before. |
| `Stop`, `SessionEnd` | Refresh the index and save the redacted state that the next session's handoff uses. `Stop` tells the user when the context passes 150,000 tokens. |

Every hook fails open: an error is written to stderr and the session goes on.
The one exception by design is a policy decision, which needs no database.

### What is kept back

- Recorded knowledge is sent once per session, not with every prompt.
- Search hints are dropped when no definition clearly stands out.
- A log keeps every line Kern does not recognise as routine. Commands that print
  content (`cat`, `git diff`, `--help`) and outputs that contain a secret are
  never changed.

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
   writes, rollback and conflict reporting. `--print` shows the exact hooks. To take
   everything out again, run `kern integrate claude-code --remove`.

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
- The handoff and `kern usage sessions` read Claude Code's local transcript
  files. Their format is internal to Claude Code and may change; Kern then skips
  what it cannot read.
- A PowerShell command that writes through .NET directly
  (`[IO.File]::WriteAllText(...)`) is not recognised by the guard.
- Project `.claude/settings.json` hooks may require review/trust depending on
  Claude Code's current security settings.
