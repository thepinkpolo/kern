# Testing and Verification Policy

> **Amendment, 2026-12-27.** The maintainer allows measured runs with small
> models (Haiku, or an equivalent) at the lowest effort, in modest numbers and
> started by hand. They exist to test the claim that Kern saves tokens without
> lowering quality; see [benchmarks/ab](https://github.com/thepinkpolo/kern/tree/main/benchmarks/ab).
> CI and the automated test suite still make no model requests, and large
> models are never used for tests.

> Effective 2026-12-18 for all Kern development, CI, audits and agent-run
> verification.

## Hard constraints

- **No real AI model or provider requests**, except the runs described above. Do not send prompts to Claude,
  Codex, Gemini, OpenAI, Anthropic, or any other model/API endpoint from
  development or test automation.
- **No consumption of subscriptions, API credits, tokens or usage limits.**
- **No automatic model sessions** (including interactive agent runs, `-p`/exec
  model calls, or background agents that would contact a provider).
- **Only authorized development-agent work:** the maintainer's active DeepSeek
  development session and explicitly authorized DeepSeek subagents may be used
  for coding/auditing. They must not themselves invoke other model services.
- **No touching user projects, the Beyin system, or global harness
  configurations** during automated verification. Use temporary directories,
  temporary `KERN_HOME`, and read-only checks of real config hashes when
  verification requires proving non-interference.

## Required testing methods

- Unit tests and property/edge-case tests.
- CLI integration tests with temporary projects and isolated `KERN_HOME`.
- Fixture-based hook payload tests and snapshot tests for response shapes.
- Local deterministic harness simulators/mocks for config parsing, hook stdin,
  exit-code semantics, MCP stdio handshakes and failure injection.
- Concurrency, crash/rollback, redaction and symlink/path-safety tests using
  local files and SQLite only.
- Benchmarks using local generated projects and local binaries only.

## Live model-session verification (pending — maintainer only)

Some behaviors require a real harness session with a model (for example a
model-driven Claude Code `PreToolUse` tool call, or Codex/OpenCode actually
invoking an MCP tool). These are:

- recorded in the backlog and documentation as **pending live verification**;
- never executed by automated tests, CI or delegated agents;
- performed by the maintainer during normal use, with environment/version and
  observed results recorded afterwards;
- reflected in adapter capability metadata only when that evidence exists
  (`runtime_tested` stays `false` until then).

## Current pending live checks

1. Claude Code interactive session: approval prompts (`ask`) and the context
   size notice. Hook context, code hints, handoff and log condensing ran in real
   non-interactive sessions during the 2026-12-27 measurements.
2. Codex live MCP tool invocation (config parsing is already checked locally).
3. OpenCode live MCP tool invocation.
4. T3 Code MCP host injection into a provider session.

Local mock/fixture verification completed on 2026-12-18 with the installed
`kern 0.1.0` (`%USERPROFILE%\.local\bin\kern.exe`) in an isolated temporary
project with a temporary `KERN_HOME`: all deterministic checks passed (init,
source immutability, exports/redaction, doctor, context/policy,
handoff/messages/locks, hook fixture simulations, MCP legacy+modern protocol
simulation, checkpoint preview/apply, concurrent writes, `integrate --print`
non-writing, usage accounting, exports, uninstall/purge, and unchanged real
harness config hashes). No model or API request was made.

Local deterministic verification completed again on 2026-12-20 against the
release `kern 0.2.0` binary in an isolated temporary project and temporary
`KERN_HOME`: **44 checks passed** — schema v3 migration, source immutability,
automatic SessionStart refresh (indexed file + audit), doctor index-fresh/
automation-wired/coexistence diagnostics, quality-gate enforcement before and
after passing evidence (redacted output), redacted session recovery with
handoff/task/context, measured usage ingestion (sum and mismatch rejection),
conflict-safe integration (existing non-Kern `kern` MCP entry preserved;
resolved merge; lifecycle hooks), MCP legacy+modern handshake with 16 tools
including `kern_record_usage`/`kern_recover_session`, and uninstall/purge
leaving source and temp harness configs intact while real harness config hashes
and the real `KERN_HOME` tree stayed unchanged. No model or API request was
made. Automated CI adds 278 deterministic tests (unit, fixture contract,
subprocess and CLI integration); live model-session checks below remain
pending maintainer verification only.
