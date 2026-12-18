# Repository Initialization and Governance Plan

> Phase 0 deliverable: how the repository is structured, how changes are
> verified and released, and how the public project is maintained.

## 1. Repository identity

- **Repository:** `thepinkpolo/kern` (public, MIT).
- **Product and binary:** **Kern**, CLI command `kern`.
- **Primary language:** Rust (workspace MSRV 1.89, tested on stable 1.100).
- **Founding brief:** [BRIEF.md](https://github.com/thepinkpolo/kern/blob/main/BRIEF.md)
  is kept verbatim for historical context; it uses the earlier working name and
  role names. Current naming is standardized as Kern / `kern` / `.kern` /
  `KERN_HOME`.

## 2. Directory layout

```text
.
├── crates/
│   ├── kern-core, kern-storage, kern-protocol, kern-security, kern-policy
│   ├── kern-sdk, kern-audit, kern-project, kern-context, kern-coordination
│   ├── kern-doctor, kern-mcp, kern-cli
│   └── adapters/kern-adapter-claude-code
├── docs/                  architecture, ADRs, compatibility, security, guides, VitePress site
├── benchmarks/            reproducible measurement harness (benchmark.py)
├── scripts/               install/package scripts (prebuilt binary distribution)
├── .github/workflows/     ci.yml (matrix checks), release.yml (tagged releases)
├── .github/ISSUE_TEMPLATE, PULL_REQUEST_TEMPLATE.md
├── Cargo.toml / Cargo.lock
├── README.md, CHANGELOG.md, ROADMAP.md, CONTRIBUTING.md, SECURITY.md, LICENSE
└── BRIEF.md (original founding brief)
```

Components are introduced only when implementation requires them; no empty
speculative crates are kept to match a proposed tree.

## 3. Branching and commits

- `main` is always releasable and protected by CI expectations.
- Work happens on topic branches or local edits, merged via PR when
  collaborating. Small direct commits to `main` are acceptable for solo
  maintenance but must pass the full local verification before push.
- Commits are atomic and typed: `feat(scope):`, `fix(scope):`, `docs:`, `ci:`,
  `test:`, `refactor(scope):`, `chore:`. Messages explain the problem and what
  verification was run. Never manufacture commits to inflate counts.
- Generated/large artifacts (`target/`, `node_modules/`, `.kern/state/`,
  checkpoints, caches) are gitignored.

## 4. Issue and PR workflow

- Bug reports use the bug template (version, OS, harness, reproduction,
  expected/actual); security issues use private advisories per
  [SECURITY.md](https://github.com/thepinkpolo/kern/blob/main/SECURITY.md).
- Harness capability corrections/requests use the adapter request template with
  official documentation links and a verification date.
- PRs complete the honesty & compatibility checklist: no unverified claims, no
  placeholder features, init stays non-destructive, provenance/redaction rules
  hold, destructive operations stay previewable.

## 5. Verification gates

Local and CI gates (`.github/workflows/ci.yml`):

1. `cargo fmt --all -- --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace --all-targets`
4. `cargo build --release -p kern-cli`
5. Install-script smoke tests from source (`--from-source --no-build`) on Unix
   and Windows runners
6. VitePress docs build (`docs/`) with Node 22 and `npm ci`

CI runs the test/build/install-smoke gates on Ubuntu, Windows and macOS; fmt is
checked on Linux and docs build on Ubuntu. Commits that change dependencies must
update `Cargo.lock` (`--locked` is used in release builds).

## 6. Release and distribution

- SemVer tags `vX.Y.Z` trigger `.github/workflows/release.yml` (also manually
  dispatchable).
- Matrix builds natively for Linux x86_64/aarch64, macOS x86_64/arm64 and
  Windows x86_64.
- Packaging scripts produce `kern-<target>.tar.gz`/`.zip` with the binary,
  `README.md` and `LICENSE`, plus per-asset `.sha256` and combined
  `SHA256SUMS.txt`.
- Release assets are uploaded with `gh release create/upload` using the
  workflow's `GITHUB_TOKEN` (`contents: write`).
- `scripts/install.sh` / `install.ps1` download and verify these assets by
  default (no Rust needed); `--from-source`/`-FromSource` builds from a
  checkout for developers.
- Release notes come from `CHANGELOG.md`; update test counts, acceptance
  evidence and capability `checked_on` dates before tagging.

## 7. Data and privacy defaults

- Project data: `.kern/` with `.kern/.gitignore` excluding `state/`,
  `checkpoints/`, DB/WAL files, logs and temp files.
- Portable artifacts: `.kern/config.toml` and generated `.kern/exports/*`.
- Machine data: `~/.kern/` (`config.toml`, `registry.json`, lock directory),
  overridable with `KERN_HOME`.
- No telemetry, accounts, network calls or cloud dependencies.

## 8. Documentation maintenance

- `docs/compatibility.md` and the capability registry are re-verified against
  official harness docs on each release or harness major change; every entry
  carries `checked_on`.
- `docs/acceptance.md` maps each milestone criterion to tests/evidence and keeps
  partial items explicit.
- `docs/backlog.md` is the single source of truth for completed vs open work;
  roadmap documents describe phases, not claims of completion.
- Architecture decisions are recorded as immutable ADRs in `docs/adr/`; new
  decisions supersede rather than rewrite old records.

## 9. Security response

- Private vulnerability reporting via GitHub Security Advisories.
- Supported versions: latest `main` and latest release (pre-1.0).
- Documented security boundaries in `docs/security-model.md`; claims must match
  actual integration capabilities.
