# Harness Compatibility Matrix

> Phase 0 research snapshot. Observed **2026-12-18** against official
> documentation (and read-only `--version` / `--help` checks where a CLI was
> installed locally: `claude 2.1.352`, `codex-cli 0.179.0`, OpenCode docs
> observed at v2.6.3).
>
> This is a research matrix, **not** a claim that Kern ships working adapters
> for every harness. The machine-readable version of this matrix lives in
> `kern-protocol`'s adapter registry (`builtin_adapters()`), where each entry
> records `verification`, `runtime_tested`, capabilities, mechanisms and
> documentation URLs. Documentation can change; verify before relying on any
> enforcement claim.

## Legend

- **Supported** — documented official mechanism with the stated behaviour.
- **Partial** — works only on some surfaces/modes, is preview, or has
  documented caveats.
- **Unsupported** — official docs explicitly show no such mechanism (or no
  mechanism was found and none is documented); do not rely on it.
- **Unknown** — not verified in official docs.
- The columns below describe each **harness's own documented mechanisms**
  (from official docs, 2026-12-18), not what Kern ships. Kern ships one native
  hook adapter (Claude Code) and a dual-era MCP server usable by any MCP
  client; no other harness adapter crate exists yet.
- The registry has **14 adapter ids** (`codex` covers both Codex CLI and Codex
  Desktop, so this doc shows 15 surfaces). All registry entries carry
  `runtime_tested: false`, meaning no full model-driven hook session has been
  recorded; MCP transport/connection verification is reported separately below.

## What Kern actually ships (v0.2.0)

| Harness | Kern integration shipped | Latest verification (2026-12-18) |
| --- | --- | --- |
| Claude Code 2.1.352 | Native hook adapter (`kern hook claude-code`), `kern integrate claude-code` conflict-safe config merge, MCP config | MCP server added as local MCP server in an isolated config dir; `claude mcp list` reported `kern ... ✔ Connected`. Hook payload/response mapping covered by 19 unit tests, 4 fixture contract tests and CLI integration/failure-semantics tests (including auto-refresh); live hook execution inside a session **not yet recorded** |
| Codex 0.179.0 (CLI/Desktop) | MCP server (manual `[mcp_servers.kern]`); no native hook adapter | `codex mcp list` / `mcp get` parsed an isolated config with `enabled`; no MCP health-check command exists; no live tool invocation performed |
| OpenCode 2.6.3 | MCP server (manual `mcp.servers`); no native hook adapter | `opencode debug config --standalone` parsed the isolated config; `opencode mcp list` was unreliable in testing and did not show the server; no live invocation performed |
| Claude Desktop, Gemini CLI, Cursor, Windsurf, Copilot, Cline, Roo Code, Kilo Code, Antigravity | MCP server can be configured per client docs; no Kern-native hook adapter or config writer | Not live-verified; only harness capabilities documented below |
| T3 Code 0.1.16 | MCP server can be configured in T3 as an MCP host for provider sessions; no T3-native hook API exists | `t3 status --json` read-only check only; provider MCP behavior not verified |
| Aider 0.86.2 | None (no MCP or hooks documented) | Not supported |

## Matrix (harness-native capabilities)

| Harness | Native interception mechanism | Block tool call | Modify tool args | Inject context | MCP client | Key instruction files | Hook config paths (examples) |
| --- | --- | --- | --- | --- | --- | --- | --- |
| **Claude Code CLI** | JSON hooks (`PreToolUse`, `UserPromptSubmit`, `SessionStart`, `PostToolUse`, `PreCompact`, ...) | Supported (`permissionDecision: deny`, exit 2) | Supported (`updatedInput`) | Supported (`additionalContext`, stdout context) | Supported (stdio/HTTP/SSE/WS; `.mcp.json`) | `CLAUDE.md`, `CLAUDE.local.md`, `.claude/rules/*.md`, `AGENTS.md` fallback | `~/.claude/settings.json`, `.claude/settings.json`, `.claude/settings.local.json` |
| **Claude Desktop** | Code tab shares Claude Code hooks; Chat/Tasks hooks documented for third-party Desktop via plugins/managed settings | Partial | Partial | Partial | Supported (`claude_desktop_config.json`; Code tab also `.mcp.json`) | Code tab: `CLAUDE.md`; consumer Chat repo-file discovery not verified | See Claude Code paths (Code tab) |
| **Codex CLI** | JSON/TOML hooks with mandatory trust review | Supported (`permissionDecision: deny`, exit 2) | Supported (`updatedInput`) | Supported (`additionalContext`) | Supported (stdio/HTTP; `[mcp_servers.*]`) | `AGENTS.md` hierarchy | `~/.codex/hooks.json`, `.codex/hooks.json`, `.codex/config.toml` |
| **Codex Desktop** | Same hook system as Codex CLI; Settings > Hooks review | Supported | Supported | Supported | Supported (shared `config.toml`) | `AGENTS.md` | Same as Codex CLI |
| **Gemini CLI** | `settings.json` hooks (`BeforeTool`, `BeforeAgent`, `AfterTool`, ...) | Supported (`BeforeTool` deny/exit 2) | Supported (`tool_input` rewrite) | Supported (`additionalContext` / `BeforeAgent`) | Supported (stdio/SSE/HTTP; `mcpServers`) | `GEMINI.md` hierarchy; `AGENTS.md` via config | `.gemini/settings.json`, `~/.gemini/settings.json` |
| **OpenCode (V2)** | Server plugins (`execute.before`, `permission.evaluate`, `context`, `prompt`) | Supported (throw / permission deny) | Supported (replace input) | Supported (context/prompt hooks) | Supported (local stdio + remote HTTP; `mcp.servers`) | `AGENTS.md`, `opencode.json` `instructions` | `opencode.json(c)`, `.opencode/plugins/`, `~/.config/opencode/plugins/` |
| **Cursor** | `hooks.json` command/prompt hooks (`preToolUse`, `before*`, ...) | Supported (`permission: deny`) | Supported (`updated_input`; ignored for cloud HTTP MCP) | Supported (`additional_context`) | Supported (stdio/SSE/HTTP; `.cursor/mcp.json`) | `.cursor/rules/*.mdc`, `AGENTS.md` | `.cursor/hooks.json`, `~/.cursor/hooks.json` |
| **Windsurf** | Current docs describe Devin Local hooks; legacy Cascade hooks differ | Supported on current surface (`decision: block`, exit 2) | Supported (`updatedInput`, current surface) | Supported (`additionalContext`, current surface) | Supported (`mcpServers`; `.devin/mcp_config.json` current) | `AGENTS.md`, `.devin/rules/*.md`; legacy `.windsurf/rules` imported | `.devin/hooks.v1.json`, legacy `.windsurf/hooks.json` |
| **GitHub Copilot (VS Code agent mode)** | Preview command/HTTP hooks | Partial (preview; command `preToolUse` fails closed on crash, timeouts fail open) | Partial (`modifiedArgs`, preview) | Supported (`additionalContext`) | Supported (`.mcp.json`, `~/.copilot/mcp-config.json`) | `.github/copilot-instructions.md`, `AGENTS.md`, `*.instructions.md` | `.github/hooks/*.json`, `.github/copilot/settings.json` |
| **Google Antigravity** | `.agents/hooks.json` command hooks | Supported (`PreToolUse` `decision: deny`; must exit 0 with JSON, user hooks fail open on error) | Supported (`overwrite` shallow merge) | Supported (`injectSteps`) | Supported (stdio + Streamable HTTP; `.agents/mcp_config.json`) | `AGENTS.md`, `GEMINI.md`, `.agents/rules/*.md` | `.agents/hooks.json`, `~/.gemini/config/hooks.json` |
| **Cline** | File hooks (verified mainly `PreToolUse`) + TypeScript SDK plugins (`beforeTool`) | Supported (plugin `skip: true`; file hook `cancel: true`) | Supported (plugin replacement input) | Supported (plugin `appendContext`) | Supported (`cline_mcp_settings.json`; set `streamableHttp` explicitly for remote) | `.clinerules/`, `.cline/rules/`, `AGENTS.md` | `.cline/hooks/`, `.clinerules/hooks/`, `~/.cline/plugins/` |
| **Roo Code** | None documented; extension shut down 2026-05-15 | Unsupported | Unsupported | Unsupported | Supported (`.roo/mcp.json`) | `.roo/rules/`, `AGENTS.md` | — |
| **Kilo Code** | Plugin hooks (`tool.execute.before/after`, `permission.ask`, transforms) | Supported (throw in `tool.execute.before`) | Supported (mutate args) | Partial (chat/system transform hooks) | Supported (`mcp` key in `kilo.json(c)`) | `AGENTS.md`, `instructions` array | `.kilo/plugin/`, `~/.config/kilo/plugin/` |
| **T3 Code** | No T3-native tool-call hook API found; T3 is an MCP host that injects configured servers into provider sessions; provider hooks still apply | Not verified at T3 layer | Not verified | Not verified | Supported as host (`~/.t3/userdata/settings.json` `mcpServers`) | Provider-native | Provider-native |
| **Aider** | None; lint/test commands are post-edit feedback loops, not gates | Unsupported | Unsupported | Unsupported | Unsupported (not documented; no MCP in 0.86.2) | `read: [CONVENTIONS.md]` in `.aider.conf.yml` | — |

## What Kern can and cannot claim

1. **Hooks are not a universal security boundary.** Claude Code, Codex,
   Gemini CLI, OpenCode, Cursor, Windsurf, Cline, Kilo Code and Antigravity
   each document some blocking hooks, but failure semantics differ: for example
   Codex requires trusting project hooks by hash, Antigravity user/workspace
   hook failures fail open, Copilot hook timeouts fail open, and Cursor cloud
   agents load only project hooks and command hooks. Kern reports these
   caveats and never labels a cooperative lock or advisory MCP policy check as
   enforcement.
2. **MCP is the broadest common denominator.** Almost every target (all except
   Aider) documents an MCP client. Therefore `kern mcp` is the first
   knowledge-access integration, while native hooks are added per harness where
   blocking or context injection is genuinely supported. MCP is not a native
   hook: MCP clients get tools/resources, not automatic PreToolUse blocking.
3. **Instruction files are not trusted configuration.** Any harness reading
   `AGENTS.md`/`CLAUDE.md` treats it as model context, not an enforcement
   config. Kern does not use instruction files to override or define policy.
4. **Transcripts are provider-internal.** Hook payloads carry `transcript_path`
   in several harnesses, but formats are explicitly unstable (Claude Code
   documents its JSONL format as internal). Importing transcripts requires user
   permission and treats them as untrusted data; it is not part of Phase 1.

## Per-harness notes and sources (accessed 2026-12-18)

### Claude Code CLI
- Hooks: `https://code.claude.com/docs/en/hooks` — settings `hooks.<Event>[].hooks[]`
  with command/http/mcp_tool/prompt/agent handlers; stdin JSON includes
  `session_id`, `transcript_path`, `cwd`, `tool_name`, `tool_input`,
  `tool_use_id`; `PreToolUse` can deny/ask/allow and rewrite input; exit 2 is a
  blocking error on blockable events. Post-tool hooks cannot undo the tool.
- MCP: `https://code.claude.com/docs/en/mcp` — `.mcp.json`, HTTP/SSE/WS/stdio.
- Memory: `https://code.claude.com/docs/en/memory` — `CLAUDE.md` load order;
  `AGENTS.md` fallback when no CLAUDE files exist.
- Sessions: `https://code.claude.com/docs/en/sessions` — transcripts under
  `~/.claude/projects/<project>/<session-id>.jsonl`; format internal, may lag.
- Local CLI observed: `claude 2.1.352`.

### Claude Desktop
- Code tab docs: `https://code.claude.com/docs/en/desktop` — shares Claude Code
  engine, hooks, `CLAUDE.md` and MCP config.
- Third-party Desktop hooks: `https://claude.com/docs/third-party/claude-desktop/hooks`
  — managed settings/plugins; not verified for standard consumer Chat/Tasks
  with user-authored hooks.
- MCP config: `claude_desktop_config.json` in app-data directories.

### Codex CLI / Desktop
- Hooks: `https://developers.openai.com/codex/hooks` — `hooks.json` / inline
  `[[hooks.<Event>]]`, trust review by hash required for non-managed hooks,
  events include `SessionStart`, `PreToolUse`, `PostToolUse`, `UserPromptSubmit`,
  `Stop`, `PreCompact`; blocking on `PreToolUse` with `permissionDecision` or
  exit 2. Docs describe tool hooks as a guardrail, not a complete boundary.
- MCP: `https://developers.openai.com/codex/extend/mcp` — `[mcp_servers.<name>]`.
- Instructions: `https://developers.openai.com/codex/agent-configuration/agents-md`.
- Sessions: `$CODEX_HOME/sessions` (default `~/.codex/sessions`).
- Local CLI observed: `codex-cli 0.179.0` (`hooks` feature enabled).

### Gemini CLI
- Hooks: `https://github.com/google-gemini/gemini-cli/blob/main/docs/hooks/index.md`
  and `reference.md` — `.gemini/settings.json` `hooks`, events `SessionStart`,
  `BeforeAgent`, `BeforeTool`, `AfterTool`, `BeforeModel`, `AfterModel`,
  `PreCompress`, `SessionEnd`, `Notification`; exit 2 or JSON `decision: deny`.
- MCP: `docs/tools/mcp-server.md` — `mcpServers` object.
- Context: `docs/cli/gemini-md.md` — `GEMINI.md` hierarchy, configurable names.
- Sessions: `docs/cli/session-management.md` — `~/.gemini/tmp/<hash>/chats/`.
- Binary not installed locally; docs-based verification only.

### OpenCode
- Plugins: `https://opencode.ai/docs/build/plugins/server` and
  `/docs/build/plugins/migrate-v1` — V2 server plugins via `plugins` config or
  `.opencode/plugins/`; `execute.before` can inspect/replace input and block by
  throwing; `permission.evaluate` can set deny; `context`/`prompt` hooks mutate
  model context.
- MCP: `https://opencode.ai/docs/mcp-servers` — V2 `mcp.servers.<name>` local
  (`command` array) or remote `url`.
- Rules: `https://opencode.ai/docs/rules` — `AGENTS.md`, `instructions`.
- Storage: `~/.local/share/opencode/opencode.db` (SQLite), `OPENCODE_DB` override.
- Docs observed at v2.6.3.

### Cursor
- Hooks: `https://cursor.com/docs/agent/hooks` — `.cursor/hooks.json` /
  `~/.cursor/hooks.json`; `preToolUse` supports `permission: deny|allow`,
  `updated_input`; `additional_context` injection; exit 2 blocks; invalid
  JSON on permission hooks blocks; other failures fail open unless
  `failClosed: true`; cloud agents load project hooks only, command hooks
  only, and ignore `updated_input` for HTTP MCP.
- MCP: `https://cursor.com/docs/context/mcp`.
- Rules: `https://cursor.com/docs/context/rules`.

### Windsurf
- Current docs destination: `https://docs.windsurf.com/windsurf/cascade/hooks`
  and `https://docs.devin.ai/cli/extensibility/hooks/overview` — Devin Local
  hooks in `.devin/hooks.v1.json`; `PreToolUse` block and `updatedInput`;
  `additionalContext`.
- Legacy Cascade: `https://docs.windsurf.com/ro/windsurf/cascade/hooks.md` —
  `.windsurf/hooks.json`, exit 2 blocks pre-hooks only, no documented rewrite
  or context injection.
- MCP: `.devin/mcp_config.json` (current) / `~/.codeium/windsurf/mcp_config.json`
  (legacy).

### GitHub Copilot (VS Code agent mode)
- Hooks (Preview, docs dated 2026-12-15):
  `https://code.visualstudio.com/docs/agent-customization/hooks` and
  `https://docs.github.com/en/copilot/reference/hooks-reference`.
  `.github/hooks/*.json` and inline settings; `preToolUse` supports
  `permissionDecision` and `modifiedArgs`; command `preToolUse` fails closed on
  crash/nonzero exit but timeouts fail open.
- MCP: `https://code.visualstudio.com/docs/agents/reference/mcp-configuration`.
- Instructions: `https://code.visualstudio.com/docs/agents/reference/custom-instructions-reference`.

### Google Antigravity
- Hooks: `https://antigravity.google/docs/hooks` — `.agents/hooks.json`,
  `~/.gemini/config/hooks.json`; `PreToolUse` `decision` (`allow`, `deny`,
  `ask`, ...), `overwrite`, `injectSteps`; must exit 0 with valid JSON; user
  and workspace hook failures fail open, organization-required hooks fail closed.
- MCP: `https://antigravity.google/docs/mcp` — stdio and Streamable HTTP, no
  legacy SSE.
- Rules: `https://antigravity.google/docs/rules`.

### Cline
- File hooks: `https://docs.cline.bot/customization/clineignore` (hooks section)
  and `https://docs.cline.bot/cli/cli-reference` — `.cline/hooks/<EventName>`,
  `.clinerules/hooks/<EventName>`; verified blocking on `PreToolUse` via
  `{"cancel":true,"errorMessage":"..."}`.
- SDK plugins: `https://docs.cline.bot/sdk/plugins` — `beforeTool` can skip,
  replace input, set policy, append context.
- MCP: `https://docs.cline.bot/mcp/adding-and-configuring-servers`.

### Roo Code
- Extension shut down 2026-05-15 (`https://docs.roocode.com/`).
- No lifecycle hook subsystem documented; MCP client:
  `https://docs.roocode.com/features/mcp/using-mcp-in-roo`.
- Rules: `https://docs.roocode.com/features/custom-instructions`.

### Kilo Code
- Plugins: `https://kilo.ai/docs/automate/extending/plugins` — `.kilo/plugin/`,
  `~/.config/kilo/plugin/`, `tool.execute.before` throw blocks, args mutation.
- MCP: `https://kilocode.ai/docs/automate/mcp/using-in-kilo-code` — `mcp` key
  in `kilo.json(c)`.
- Rules: `https://kilocode.ai/docs/customize/agents-md`.

### T3 Code
- `https://t3.codes/docs`, `https://t3.codes/docs/tools` — T3 drives provider
  harnesses and is an MCP host (`~/.t3/userdata/settings.json` `mcpServers`);
  no T3-native tool-call hook API found.

### Aider
- Docs: `https://aider.chat/docs/` — no plugin/hook API, no MCP documented.
- Config/conventions: `https://aider.chat/docs/config/aider_conf.html`,
  `https://aider.chat/docs/usage/conventions.html`.
- Lint/test: `https://aider.chat/docs/usage/lint-test.html` — post-edit
  feedback, not a pre-tool gate.
- PyPI `aider-chat` 0.86.2 (2026-02-12).

## MCP protocol baseline

Official specification observed 2026-12-18:

- Current revision `2026-07-28` is **stateless**: `server/discover` is the only
  mandatory RPC; requests carry `_meta` protocol version/capabilities; results
  carry `resultType: "complete"` and server info in `_meta`; unsupported
  versions return `-32022`.
- Legacy `2025-11-25` uses the `initialize` / `notifications/initialized`
  handshake and optional `ping`.
- stdio transport is newline-delimited JSON-RPC on stdin/stdout; stdout carries
  only protocol messages, logs go to stderr.

Kern's MCP server implements both eras. See ADR-0004.
Sources: `https://modelcontextprotocol.io/specification/latest`,
`https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/stdio`,
`https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle`.
