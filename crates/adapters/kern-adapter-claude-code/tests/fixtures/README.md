# Harness contract fixtures

These JSON files are synthetic, documented payload shapes for the Claude Code
hook adapter's contract tests. They are derived from the public hook schema
references listed in `docs/compatibility.md` (checked 2026-12-18) and contain
no real session data.

They exist so automated tests and CI never need a live model session or real
harness invocation. The fields are deliberately minimal but include the
documented identifiers (`hook_event_name`, `session_id`, `cwd`,
`tool_name`, `tool_input`, `tool_use_id`, `prompt`, `error`, `reason`). Files
with `drift` in the name assert forward-compatible degradation for unknown or
malformed optional fields.
