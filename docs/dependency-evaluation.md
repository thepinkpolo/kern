# Dependency Evaluation (Phase 0)

> Evaluated 2026-12-18 on `rustc 1.100.0` / `cargo 1.100.0` (Windows MSVC),
> using `cargo info`, crates.io publish data and official crate documentation.
> Licenses, MSRVs and versions are point-in-time observations.

## Decision summary

| Crate | Version evaluated | License | MSRV | Phase 1 decision | Rationale |
| --- | --- | --- | --- | --- | --- |
| `rusqlite` | 0.44.0 | MIT | 1.89 | **Adopted** (`default-features = false`, `bundled`, `cache`) | Single-file authoritative store + FTS5. `bundled` compiles SQLite with FTS5 enabled; default features pull wasm-oriented deps we do not need. |
| `clap` | 4.6.10 | MIT OR Apache-2.0 | 1.85 | **Adopted** (derive, env, wrap_help) | Predictable scriptable CLI. |
| `serde` / `serde_json` | 1.0.230 / 1.0.157 | MIT OR Apache-2.0 | 1.71 | **Adopted** | JSON protocol, exports, config-independent models. |
| `toml` | 1.2.3 | MIT OR Apache-2.0 | 1.85 | **Adopted** | Developer-owned configuration; parsed strictly. |
| `thiserror` | 2.0.21 | MIT OR Apache-2.0 | 1.77 | **Adopted** | Typed errors without stringly-typed failures. |
| `chrono` | 0.4.46 | MIT OR Apache-2.0 | 1.62 | **Adopted** (clock, std, serde; no default features) | UTC RFC 3339 timestamps; fixed-width strings sort chronologically. |
| `uuid` | 1.29.3 | Apache-2.0 OR MIT | 1.89 | **Adopted** (v4, serde) | Prefixed short IDs for knowledge, tasks, sessions, checkpoints. |
| `globset` | 0.4.22 | Unlicense OR MIT | 1.88 | **Adopted** | Deterministic glob matching for policies, excludes and manifests. |
| `regex` | 1.13.2 | MIT OR Apache-2.0 | 1.65 | **Adopted** | Secret redaction patterns and configurable extra redaction rules. |
| `sha2` + `hex` | 0.10 / 0.4.3 | MIT OR Apache-2.0 | 1.41 / 1.60 | **Adopted** | File content hashing for incremental index and checkpoint verification. |
| `walkdir` | 2.5 | Unlicense OR MIT | 1.52 | **Adopted** | Deterministic directory traversal with symlink control. |
| `tempfile` + `insta` (dev) | 3.27 / 1.49 | MIT OR Apache-2.0 / Apache-2.0 | 1.63 / 1.66 | **Adopted** | Isolated filesystem tests and snapshot tests for protocol output. |
| `gix` | 0.91.0 | MIT OR Apache-2.0 | 1.95 | **Deferred** | Heavy build/API surface for Phase 1. Git baseline only needs branch, HEAD and worktree detection, which Kern reads read-only from `.git` without spawning git. Revisit when commit-history indexing lands. |
| `tree-sitter` (+ grammar) | 0.27.3 / 0.24.2 | MIT | 1.90 | **Deferred** | Adds C toolchain/grammar ABI coupling. Phase 1 language detection and manifest parsing are deterministic and dependency-free. Revisit for AST-aware analysis. |
| `notify` | 9.0.0 | CC0-1.0 | 1.91 | **Deferred** | No background daemon or watcher; refresh is hook/MCP lifecycle-scoped. Platform watcher quirks need dedicated cross-platform testing. |
| `tokio` | 1.54.2 | MIT | 1.85 | **Not needed in Phase 1** | All Phase 1 operations are short-lived synchronous stdio/CLI calls. Revisit with HTTP MCP transport. |
| `rmcp` | 3.16.0 | Apache-2.0 | 1.88 | **Deferred** | Evaluated for the MCP server. Kern's Phase 1 surface is a small synchronous stdio tool/resource server; implementing the dual-era protocol directly (see ADR-0004) avoids an async runtime and rapid 3.x cadence churn. Revisit for Streamable HTTP/OAuth or typed client generation. |
| `criterion` | 0.8.2 | Apache-2.0 OR MIT | 1.86 | **Deferred** | Only add with actual benchmark harnesses; no benchmark numbers are published yet. |
| VitePress | 1.6.4 (npm) | MIT | Node 18+ (v1) | **Adopted for docs** | Stable docs site builds in CI; avoid 2.0 alpha. |

## Critical `rusqlite` / FTS5 finding

- `rusqlite 0.44.0` has **no `fts5` Cargo feature**. Adding `features = ["fts5"]`
  fails resolution.
- Default features of `rusqlite 0.44` include `ffi-sqlite-wasm-rs`, which is
  unnecessary for native builds.
- `rusqlite` feature `bundled` enables `libsqlite3-sys/bundled`, which
  unconditionally compiles SQLite with `-DSQLITE_ENABLE_FTS5` among other
  options.
- Therefore Kern pins:
  ```toml
  rusqlite = { version = "0.44", default-features = false, features = ["bundled", "cache"] }
  ```
  and verifies FTS5 at test time (creating the virtual table, searching, and
  rebuilding the index).

## Workspace MSRV

The effective minimum Rust version for Phase 1 is **1.89** (highest direct
dependency MSRV: `rusqlite` and `uuid`, both 1.89). CI tests stable Rust; MSRV
is declared in `Cargo.toml` as `rust-version = "1.89"` and is not claimed to be
tested on every intermediate patch until the CI matrix includes it.

## Toolchain / platform notes

- Windows builds require the MSVC Build Tools (verified locally with Visual
  Studio 2022 Build Tools). `rusqlite` bundled SQLite compiles through the
  MSVC linker via cargo's toolchain discovery.
- No dependency performs network access. No telemetry dependency is included.
- Development dependencies (`tempfile`, `insta`, `assert_cmd`-style CLI tests)
  are not shipped in the binary.

## Revisit triggers

- `gix`: when history indexing / worktree-aware diffs need more than HEAD.
- `tree-sitter`: when symbol-level retrieval justifies the grammar build cost.
- `notify`: when an optional daemon/watcher mode is requested and tested on all
  three desktop platforms.
- `rmcp` / `tokio`: when HTTP MCP transport, OAuth or MCP client capabilities
  are added.
- `criterion`: when benchmark suites exist and results can be published with
  methodology and environment details.
