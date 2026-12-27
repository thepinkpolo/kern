# Installation

Kern ships as a single native executable. End users do **not** need Rust or
Cargo to install it: `scripts/install.sh` and `scripts/install.ps1` download a
prebuilt, checksum-verified binary from GitHub Releases by default.

## Prebuilt binaries (recommended)

Supported prebuilt targets:

| OS | Architecture | Target triple |
| --- | --- | --- |
| Linux | x86_64 | `x86_64-unknown-linux-gnu` |
| Linux | aarch64 | `aarch64-unknown-linux-gnu` |
| macOS | x86_64 | `x86_64-apple-darwin` |
| macOS | Apple Silicon | `aarch64-apple-darwin` |
| Windows | x86_64 | `x86_64-pc-windows-msvc` |

### macOS / Linux

```bash
curl -fsSL https://raw.githubusercontent.com/thepinkpolo/kern/main/scripts/install.sh | sh
```

Options (when run locally as `./scripts/install.sh`):

```bash
./scripts/install.sh --version v0.2.0       # pin a release tag
./scripts/install.sh --prefix /usr/local/bin # custom install directory
./scripts/install.sh --base-url http://localhost:8000  # mirror/internal release host
./scripts/install.sh --uninstall            # remove the kern executable only
```

Installed location defaults to `${KERN_INSTALL_DIR:-$HOME/.local/bin}`.

### Windows (PowerShell)

```powershell
irm https://raw.githubusercontent.com/thepinkpolo/kern/main/scripts/install.ps1 | iex
```

Options when run locally:

```powershell
.\scripts\install.ps1 -Version v0.2.0
.\scripts\install.ps1 -InstallDir "C:\Tools\bin"
.\scripts\install.ps1 -BaseUrl "http://localhost:8000"
.\scripts\install.ps1 -Uninstall
```

Installed location defaults to `%USERPROFILE%\.local\bin\kern.exe`.

Both installers:

1. Resolve the asset `kern-<target>.tar.gz` (Windows `.zip`) for the detected
   OS/architecture.
2. Download the archive and its `.sha256` checksum file.
3. Verify SHA-256 before extracting; a mismatch aborts without installing.
4. Copy only the `kern`/`kern.exe` binary into the install directory and print
   `kern --version`.

They never modify project data or harness configs. Project data lives in each
project's `.kern/` directory and is managed by `kern init` / `kern uninstall`.

## Build and install from source (developers)

Requires Rust 1.89+ and a C compiler for bundled SQLite (MSVC Build Tools on
Windows, `cc` on Unix).

```bash
git clone https://github.com/thepinkpolo/kern
cd kern
./scripts/install.sh --from-source      # macOS/Linux
.\scripts\install.ps1 -FromSource       # Windows
```

Or build directly:

```bash
cargo build --release -p kern-cli
# binary: target/release/kern (Windows: target\release\kern.exe)
```

`--no-build` / `-NoBuild` reuses an existing release binary.

## Verifying a release

Each GitHub Release includes:

- `kern-x86_64-unknown-linux-gnu.tar.gz` + `.sha256`
- `kern-aarch64-unknown-linux-gnu.tar.gz` + `.sha256`
- `kern-x86_64-apple-darwin.tar.gz` + `.sha256`
- `kern-aarch64-apple-darwin.tar.gz` + `.sha256`
- `kern-x86_64-pc-windows-msvc.zip` + `.sha256`
- `SHA256SUMS.txt`

Manual verification example:

```bash
curl -fsSLO https://github.com/thepinkpolo/kern/releases/latest/download/kern-x86_64-unknown-linux-gnu.tar.gz
curl -fsSLO https://github.com/thepinkpolo/kern/releases/latest/download/kern-x86_64-unknown-linux-gnu.tar.gz.sha256
sha256sum -c kern-x86_64-unknown-linux-gnu.tar.gz.sha256
tar -xzf kern-x86_64-unknown-linux-gnu.tar.gz
./kern --version
```

## Release infrastructure (maintainers)

`.github/workflows/release.yml` builds release binaries natively on hosted
runners, packages archives containing the binary, `README.md` and `LICENSE`
via `scripts/package-release.sh` / `scripts/package-release.ps1`, generates
per-asset `.sha256` files plus `SHA256SUMS.txt`, and publishes them to a GitHub
Release. Trigger it by pushing a `v*` tag or manually:

```bash
gh workflow run release.yml -f version=v0.2.0
```

Local packaging for a target triple that has been built with
`cargo build --release -p kern-cli --target <triple>`:

```bash
sh scripts/package-release.sh <triple> dist                 # Unix
./scripts/package-release.ps1 -Target <triple> -OutDir dist # Windows
```

## Isolated installation / experiments

- `KERN_INSTALL_DIR` overrides the installer default directory.
- `KERN_HOME` overrides the machine-level Kern home (`~/.kern`), useful for
  temporary projects and tests.
- `kern uninstall` removes `.kern/`, Kern's hooks and MCP entry, and the project's
  registry entry; add
  `--purge-home` to remove only recognized Kern config/registry files from
  `~/.kern` while preserving unrelated files.
