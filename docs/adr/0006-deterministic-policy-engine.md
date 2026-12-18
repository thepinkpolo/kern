# ADR-0006: Deterministic policy engine and advisory enforcement boundary

- Status: Accepted
- Date: 2026-12-18
- Phase: 0/1

## Context

Agents should be prevented from touching protected paths, running dangerous
commands, adding restricted dependencies or deploying without approval.
Configurations are written by developers in TOML; harness enforcement powers
vary and can fail open. Policy decisions need to be explainable and auditable.

## Decision

- `kernel-policy` evaluates a pure `Action { kind, target }` against
  `PolicySection` config:
  - built-in lists: `protected_paths` (write/delete deny), `restricted_commands`
    (deny), `approval_commands` (require approval), `restricted_dependencies`
    (deny);
  - explicit rules with action kind or `*`, optional glob target, effect
    `deny` / `require_approval` / `allow` / `audit`.
- Precedence is deterministic: **deny > require_approval > allow**; audit-only
  matches permit but flag `audit_only`. Decisions list all matched rules with
  reasons; no rule matched → allow.
- Targets are normalized (forward slashes, whitespace-collapsed commands).
  Commands are matched against the full command and shell-separated segments,
  with leading `sudo` stripped. Protected-path globs starting with `**/` also
  match at the project root.
- Policy config is validated at load time (globs compile, rule IDs unique,
  effects/actions known); invalid config fails loudly.
- Enforcement happens only through adapters with documented blocking hooks.
  MCP policy checks and CLI checks are advisory; doctor warns when policies are
  not backed by a detected blocking hook configuration.
- Policy decisions recorded through the hook runner / MCP are appended to the
  audit trail with matched rule IDs.

## Consequences

- Positive: explainable, reproducible decisions; easy unit testing; no model
  involvement; no accidental bypass by malformed patterns.
- Negative: glob-based command matching is intentionally conservative and not a
  full shell parser; obfuscated commands can evade static matching. Developers
  are told policies are guardrails, not a hardened sandbox.
