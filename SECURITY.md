# Security Policy

## Supported versions

KERNEL is pre-1.0. Security fixes are applied to the latest `main` branch and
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

- KERNEL is local-first: no network calls, no telemetry, no accounts.
- Secret files (`.env`, keys, credentials) are skipped by the indexer; generated
  knowledge passes through pattern-based redaction. Pattern redaction is best
  effort, not a guarantee.
- Imported transcripts/documents and agent-submitted MCP knowledge are treated
  as untrusted data; they cannot modify policies or become critical rules.
- Policies are deterministic and loaded only from developer-written TOML.
  Enforcement is only claimed where a harness adapter has a documented blocking
  hook; MCP policy checks and cooperative locks are advisory.
- `kernel init` only creates files under `.kernel/` and the machine registry.
- Checkpoint restore validates relative paths and SHA-256 hashes and requires an
  explicit preview + confirmation.
- Plugins are declarative manifests only in Phase 1; no plugin code executes.

## Out of scope

- Vulnerabilities in harnesses, models or providers themselves.
- A local attacker with access to your OS account or the ability to modify your
  KERNEL binary or configuration files.
