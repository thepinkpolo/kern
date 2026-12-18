# ADR-0007: Standardize naming as Kern / `kern` and distribute prebuilt binaries

- Status: Accepted
- Date: 2026-12-18
- Phase: 0/1

## Context

The founding brief used the working name KERNEL and did not define a
distribution channel. The public repository is `kern`. Before a 1.0 release,
inconsistent naming (`KERNEL`, `kernel`, `.kernel`, `KERNEL_HOME`,
`kernel_*` MCP tools) and requiring Rust/Cargo to install would create avoidable
friction and external API churn later. Users expect a downloadable, verified
binary for a local-first CLI tool.

## Decision

- **Product/brand:** Kern (prose, UI, docs, generated headers, MCP server name).
- **CLI command/binary:** `kern`.
- **Workspace crates/packages:** `kern-*` (`kern-core`, `kern-storage`, ...,
  adapter `kern-adapter-claude-code`).
- **Data layout:** `<project>/.kern/` with `state/kern.db`; machine home
  `~/.kern` overridable via `KERN_HOME`; install dir override
  `KERN_INSTALL_DIR`.
- **MCP surface:** server name `kern`, tool names `kern_*`, resources
  `kern://project/...`.
- `BRIEF.md` is kept verbatim as the historical founding brief and is excluded
  from automated renaming; current documents and code use Kern / `kern`.
- **Distribution:** `.github/workflows/release.yml` builds natively on hosted
  runners for Linux x86_64/aarch64, macOS x86_64/arm64 and Windows x86_64,
  packages `kern-<target>.tar.gz`/`.zip` plus per-asset `.sha256` and combined
  `SHA256SUMS.txt` via `scripts/package-release.sh`/`.ps1`, and publishes a
  GitHub Release on `v*` tags or manual dispatch.
- `scripts/install.sh` and `scripts/install.ps1` default to downloading and
  SHA-256-verifying the prebuilt release asset (no Rust needed), with
  `--from-source`/`-FromSource` for developers building from a checkout.
- sqlite schema migration v2 marks previously implicit derived knowledge with
  `owner = 'kern'` during the same release so indexing does not delete
  user-owned `verified_fact`/`inferred` entries.

## Consequences

- Positive: one consistent name across code, docs and protocol; zero-toolchain
  installation; reproducible releases with verifiable checksums; cross-platform
  native builds avoid cross-compilation/toolchain complexity.
- Negative: pre-1.0 breaking rename for any early `.kernel`/`kernel_*` user;
  no backwards-compatibility alias is provided (no public users existed at
  this revision). Linux aarch64 and macOS runners depend on GitHub-hosted
  runner labels; workflow failures must be fixed rather than silently skipped.
- Neutral: crates remain publishable to crates.io later under `kern-*`.
