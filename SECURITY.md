# Security Policy

## Supported versions

Kern is pre-1.0. Security fixes are applied to the latest `main` branch and
the latest published release.

## Reporting a vulnerability

Please **do not** open a public issue for an exploitable vulnerability.

- Use GitHub's private vulnerability reporting on
  `https://github.com/thepinkpolo/kern/security/advisories/new`, or
- Contact the maintainers through the repository's security contact once
  published.

Include: affected version/commit, a minimal reproduction, impact, and any
suggested fix. We aim to acknowledge reports within 72 hours and coordinate
disclosure.

## Security model summary

See [docs/security-model.md](docs/security-model.md) for the full model. Key
points:

- Kern is local-first: no network calls, no telemetry, no accounts.
- Secret files (`.env`, keys, credentials, `.git-credentials`, cloud config,
  service-account JSON, etc.) are skipped by the indexer and symlinks that
  escape the project are refused. Generated knowledge, CLI/MCP inputs, task
  text, messages, hook audit details and exports pass through pattern-based
  redaction, including user-configured extra patterns. Pattern redaction is
  best effort, not a guarantee.
- Imported transcripts/documents and agent-submitted MCP knowledge are treated
  as untrusted data; they cannot modify policies or become critical rules, and
  are framed as data in context packs and MCP search results.
- Policies are deterministic and loaded only from developer-written TOML.
  Enforcement is only claimed where a harness adapter has a documented blocking
  hook; the only shipped native blocking adapter is Claude Code (a structured
  `PreToolUse` hook is required and detected by doctor). MCP policy checks and
  cooperative locks are advisory. Command matching is a hardened heuristic, not
  a complete shell sandbox.
- `kern init` creates only `.kern/` and updates the machine registry; it does
  not create machine-level `config.toml` or modify source/config files.
- Checkpoint restore validates relative paths, rejects symlink/reparse escape
  paths, requires an explicit preview + confirmation, refuses stale previews or
  missing snapshot blobs, verifies SHA-256 hashes, writes atomically and rolls
  back partial writes on failure. `--purge-home` removes only recognized Kern
  files and preserves unrelated entries.
- Plugins are declarative manifests only in Phase 1; no plugin code executes.

## Out of scope

- Vulnerabilities in harnesses, models or providers themselves.
- A local attacker with access to your OS account or the ability to modify your
  Kern binary or configuration files.
