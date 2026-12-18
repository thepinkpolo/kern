# Contributing to KERNEL

Thank you for helping build harness-agnostic infrastructure for AI coding
agents. Please read the architecture and acceptance rules before opening a PR.

## Ground rules

1. **No fabricated claims.** Do not claim a harness capability, performance
   number, token saving or compatibility that is not verified by official
   documentation or reproducible measurement. Update `docs/compatibility.md`
   and the capability registry with sources and `checked_on` dates.
2. **No placeholder features presented as complete.** Stubs must be clearly
   marked and not wired into CLI output as if functional.
3. **No destructive defaults.** Never modify application source or harness
   configs implicitly; require explicit flags for anything destructive.
4. **Original implementation.** Do not copy code, prompts, naming conventions or
   file hierarchies from other memory/MCP projects.
5. **Tests and verifications accompany meaningful changes.** Run:
   ```bash
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   ```
6. **Atomic commits.** One logical change per commit with a clear message
   (`feat(scope): ...`, `fix(scope): ...`, `docs: ...`, `test: ...`). Do not
   manufacture commits.

## Development setup

Requirements: Rust (MSRV 1.89, tested on stable), a C compiler for bundled
SQLite (MSVC Build Tools on Windows, cc on Unix), and optionally Node 22+ for
the VitePress docs site.

```bash
cargo build
cargo test --workspace
cargo run -p kernel-cli -- --help
```

Use an isolated KERNEL home when experimenting:

```bash
KERNEL_HOME=/tmp/kernel-home cargo run -p kernel-cli -- doctor
```

(PowerShell: `$env:KERNEL_HOME = "$env:TEMP\kernel-home"`.)

## Adding a harness adapter

1. Verify the harness's official docs (hook schema, config paths, failure
   semantics, MCP support). Add or update the entry in
   `kernel-protocol/src/capability.rs` with `verification`, capabilities,
   `docs`, and `checked_on`. Mark `runtime_tested: false` until a live test
   exists.
2. Add a crate under `crates/adapters/kernel-adapter-<harness>` implementing
   event normalization into `kernel_protocol::event::EventEnvelope` and
   response builders for only the capabilities the harness actually supports.
3. Add fixtures/snapshot tests from documented payload shapes. Keep example
   payloads free of real secrets.
4. Wire `kernel hook <harness>` and add `integrate` snippets/docs. Never claim
   enforcement the harness does not provide.

## Changing state or policy semantics

- Schema changes require a migration and tests; bump `PRAGMA user_version`.
- Policy changes must keep deny > require_approval > allow deterministic
  precedence and add tests for each built-in list and explicit rule effect.
- Anything that stores user content must respect provenance, redaction and the
  critical-only-from-trusted invariant.

## Pull requests

- Describe the problem, the change, verification performed, and any
  compatibility or security implications.
- Update `docs/` (and `docs/backlog.md` checkboxes) when behaviour changes.
- Security issues go through [SECURITY.md](SECURITY.md), not public PRs.
