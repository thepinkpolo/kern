# ADR-0002: Versioned Universal Hook Protocol and honest capability registry

- Status: Accepted
- Date: 2026-12-18
- Phase: 0/1

## Context

Target harnesses expose incompatible hook systems: Claude Code settings JSON,
Codex `hooks.json`/TOML with trust review, Gemini `settings.json`, OpenCode V2
server plugins, Cursor hooks JSON, Windsurf/Devin hooks, Cline/Kilo TypeScript
plugins, Antigravity hooks JSON, and some (Roo Code, Aider) expose no
lifecycle hooks at all. Blocking, argument rewriting and context injection
differ in semantics and failure modes. Claiming a universal "can block"
capability would be false.

## Decision

1. Define a versioned (`1.0`) normalized event envelope in `kernel-protocol`
   covering session, prompt, tool, compaction, stop, notification, error, task
   and file events. Harness adapters translate to/from this envelope.
2. Keep the protocol core-only: adapters depend on `kernel-core` and
   `kernel-protocol`, not on storage or policy. `tool_action(tool, input)` maps
   known tool names to policy action kinds; unknown tools are not guessed.
3. Ship a machine-readable adapter registry with per-harness `Verification`
   (`documentation_verified`, `preview`, `not_verified`), `runtime_tested`,
   mechanisms, MCP client support, config paths, transcript locations, docs
   URLs and a `Capabilities` matrix using `Supported` / `Partial` /
   `Unsupported` / `Unknown` (observe, block, modify input, inject context,
   pre-compact, transcript access).
4. Implement the first native hook adapter for Claude Code, including its
   input normalization and `PreToolUse` / additional-context output shapes.
   Other harnesses integrate first through MCP, which nearly all support.
5. Hook execution treats unsupported events as recoverable errors/notifications
   so a harness is not broken, while the anomaly is still recorded in the
   event envelope.

## Consequences

- Positive: honesty is structural; doctor and documentation can display what is
  actually available; adding adapters is isolated to one crate each.
- Negative: capability matrix needs re-verification as harness docs change
  (`checked_on` field makes staleness visible).
- Neutral: KERNEL never edits harness configs during `init`; explicit
  `integrate` commands or documented snippets are used.
