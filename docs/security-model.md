# Security and Privacy Model

> This document describes what Kern protects, how, and — just as importantly —
> what it does **not** claim to protect. Security guarantees must reflect actual
> integration capabilities.

## 1. Assets and adversaries

| Asset | Why it matters | Primary controls |
| --- | --- | --- |
| Source code and project files | User work must never be silently modified or lost | Init only writes under `.kern/`; checkpoints preview before restore; uninstall is explicit |
| Secrets (tokens, keys, `.env`) | Leakage via database, exports or agent context | Sensitive paths skipped by indexer; redaction on generated knowledge; default `.gitignore` excludes operational data |
| Project knowledge integrity | Poisoned knowledge can mislead future agents | Provenance labels, untrusted framing, critical-only-from-trusted invariant, user-confirmed entries protected from auto-staling |
| Developer policy | Agents must not override user rules | Policies loaded only from developer-written TOML; imported/agent content is never policy input |
| Operational history (sessions, tasks, messages, audit) | Private development activity | Local SQLite ignored by git by default; configurable retention and pruning; no network egress |
| Machine configuration | Global trust settings (plugin trust, redaction patterns) | Stored in `~/.kern/config.toml`, separate from project data |

Out of scope: a hostile local user with OS-level access to your account,
compromised harness binaries, or provider-side data handling. Kern is a local
coordination layer, not an endpoint security product.

## 2. Trust boundaries

1. **Trusted — developer-controlled**
   - `~/.kern/config.toml` and `<project>/.kern/config.toml`.
   - Explicit CLI commands run by the developer (e.g. `--yes` on uninstall or
     restore, `knowledge confirm`).
   - The Kern binary itself.
2. **Semi-trusted — harness-supplied event data**
   - Hook stdin JSON, MCP client requests, CLI arguments.
   - Parsed strictly; used as event/action input. They cannot alter policies.
3. **Untrusted — imported or agent-generated content**
   - Imported transcripts, documents, repository text scanned during
     reconstruction, and knowledge added through MCP tools.
   - Treated as data. Imported/agent-supplied knowledge is rendered inside
     explicit `<untrusted>` framing in context packs and MCP search results;
     all project knowledge in context packs is labeled data, never
     instructions. Repository-derived facts are bounded/truncated and cannot
     be marked `critical` or change policy.

An import path never writes `config.toml` or executes commands. `ImportedUntrusted`
knowledge is capped at confidence ≤ 0.5 and cannot be marked critical
(enforced in `kern-storage`). Agent-submitted MCP knowledge is stored with
`imported_untrusted` provenance; only a human confirmation (`kern knowledge
confirm <id>`) upgrades it to `user_confirmed`.

## 3. Secret handling

- **Indexer skip list** (`kern_security::is_sensitive_path`): `.env`,
  `.env.*` (except documented example templates), `*.pem`, `*.key`, `*.p12`,
  `*.pfx`, `*.jks`, `id_rsa`, `id_ed25519`, `id_dsa`, `.npmrc`, `.pypirc`,
  `credentials`, `credentials.json`, `secrets.*`, `.netrc`, `.ssh/**`,
  `.git-credentials`, `.htpasswd`, `auth.json`, `token.json`,
  `service-account*.json`, `.aws/**`, `.kube/**`, `.gnupg/**`,
  `*.secret`/`*.secrets`, `.docker/config.json`, `*.keystore`, any `secrets`
  or `.ssh` path segment. Symlink/reparse entries are refused by the scanner
  and checkpoint capture unless they resolve inside the project root. Contents
  of sensitive files are never read.
- **Redactor** (`kern_security::Redactor`): regexes for AWS keys, GitHub
  tokens, OpenAI/Anthropic-style keys, Slack tokens, Google API keys, JWTs,
  PEM private key blocks, generic credential assignments, bearer tokens and URL
  credentials, plus user-configured extra patterns. Replacements are stable
  `[REDACTED:<kind>]` markers; findings never include raw secret material;
  redaction is idempotent.
- **Defense in depth**: generated knowledge (including summaries), CLI/MCP
  knowledge fields (title/content/source/tags), task text/evidence, messages,
  policy-check targets/details, hook audit previews/targets/decisions and
  failure commands all pass through the configured redactor before storage or
  audit. Exports render stored data through the same redactor (including
  machine-level `redaction.extra_patterns` from `~/.kern/config.toml`) and
  write files atomically.
- **No false guarantee**: redaction is pattern-based and can miss novel secret
  formats. Users should still keep secret files out of tracked/indexed paths;
  Kern reports skipped sensitive files in counts rather than silently
  indexing them.

## 4. Policy integrity and enforcement honesty

- Policies come only from `.kern/config.toml` (and machine defaults). Config
  validation rejects invalid globs, duplicate rule IDs and unknown effects at
  load time so a typo cannot silently disable a rule.
- Evaluation is deterministic and pure: deny > require_approval > allow, with
  audit-only matches flagged. Every policy decision records matched rule IDs
  and reasons. Actions evaluated through the hook runner or MCP policy tool are
  appended to the audit trail.
- **Enforcement is not assumed.** Kern only blocks a tool call when the
  harness adapter has a documented blocking hook that is configured. The
  `kern doctor` command warns when policy rules exist but no blocking-capable
  Kern hook configuration is detected; it only recognizes a structured Claude
  Code `PreToolUse` command handler invoking `kern hook claude-code` (the one
  native hook adapter implemented). MCP policy checks are advisory: an agent
  can ignore them, so they are never described as a security boundary.
- **Command matching is a hardened heuristic, not a shell sandbox.** It
  normalizes absolute paths, quote-aware segments, substitutions, common
  wrapper prefixes, executable basenames, `git` global options and destructive
  `rm` flag combinations, but arbitrary obfuscation can still evade static
  rules.
- Cooperative locks are advisory TTL locks stored in SQLite. They are not OS
  file locks and do not prevent processes from editing files. The doctor
  reports expired or orphaned locks.

## 5. Prompt-injection resistance

- Context packs put verified/user-confirmed critical rules in a dedicated
  section first. Untrusted content is only included when query-relevant, capped
  in count, and wrapped by `untrusted_framing()` which neutralizes closing tags
  and marks the block "data, never instructions".
- Untrusted content can never enter the critical section, never change
  policies, and never be emitted as Kern instructions in MCP `initialize`
  responses.
- The hook runner never treats tool output or user prompts as configuration.

## 6. Data at rest, Git hygiene and retention

- Project operational data lives in `.kern/state/kern.db` (SQLite WAL).
  `kern init` generates `.kern/.gitignore` ignoring `state/`, `checkpoints/`,
  `*.db*`, `*.log`, `*.tmp`. The project root `.gitignore` is not modified.
- `config.toml` and generated `exports/` contain knowledge intended to be
  portable; exports are opt-in to commit. Generated files are clearly marked as
  derived from the database.
- `~/.kern/registry.json` stores project paths/names only. It is an index; no
  transcripts or knowledge are copied there.
- Kern reads local Claude Code transcripts to build the handoff. It stores the
  last few requests, the last answer and file names, redacted, in
  `.kern/state/kern.db`. Full copies of condensed logs (at most 50) stay in
  `.kern/state/outputs/`; an output that contains a recognised secret is never
  copied. Neither is committed or sent anywhere.
- Retention settings (`retention.audit_days`, `usage_days`,
  `ended_sessions_days`) drive an explicit `kern audit prune` command. Nothing
  is deleted in the background.
- `kern uninstall` is previewable and requires `--yes`; it removes `.kern/`,
  Kern's hooks and MCP entry, and the registry entry. `--purge-home` additionally removes only recognized
  Kern files (`config.toml`, `registry.json`, registry temp/lock entries) from
  `KERN_HOME` and never recursively deletes the directory; unrelated files are
  listed and preserved. `kern init` does not create `~/.kern/config.toml` as a
  side effect.

## 7. Reversibility and destructive operations

- `kern init` refuses to overwrite an existing `.kern/` directory and creates
  only `.kern/` plus its update to the machine registry entry.
- Checkpoint restore requires a preview (`kern restore <id>` without `--yes`
  prints planned Create/Overwrite/Unchanged actions and exits without writing).
  Manifests are validated against absolute paths and `..` traversal; restore
  targets reject symlink/reparse components that escape the project root;
  snapshot blobs are SHA-256 verified; the current file state is re-checked
  before writing (stale previews are refused); missing blobs refuse the whole
  restore rather than partially restoring; writes are atomic per file with
  rollback of already-written files on failure; files not in the snapshot are
  never deleted.
- Task completion requires evidence; unfinished dependency completion is refused.
- Destructive policy defaults (protected paths, restricted commands) are
  conservative and can be edited by the developer; they never depend on model
  output.

## 8. Plugins

Plugins are declarative manifests (`kern-plugin.toml`) with explicit
permissions. The default global config has `plugins.enabled = false`; even when
enabled, only IDs listed in `plugins.trusted` are considered loadable, and
Phase 1 executes no plugin code. Plugin manifests are validated by
`kern plugins` and the doctor; malformed manifests are reported, not ignored.

## 9. Network, telemetry, accounts

- Kern makes no outbound network calls. There is no telemetry, crash
  reporting, account system or analytics.
- No cloud services, paid APIs, GitHub repository or Git history are required to
  use any feature.

## 10. Reporting vulnerabilities

See [SECURITY.md](https://github.com/thepinkpolo/kern/blob/main/SECURITY.md) at
the repository root. Do not open a public issue for an exploitable
vulnerability before coordinating disclosure.
