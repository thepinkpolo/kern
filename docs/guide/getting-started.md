# Getting Started

Kern is a single native binary that works on an existing project — with or
without Git, documentation or agent configuration. It never edits your
application source during initialization.

## Install (no Rust required)

Prebuilt, checksum-verified binaries are published on
[GitHub Releases](https://github.com/thepinkpolo/kern/releases) for Linux,
macOS and Windows.

macOS / Linux (installs `kern` to `~/.local/bin`):

```bash
curl -fsSL https://raw.githubusercontent.com/thepinkpolo/kern/main/scripts/install.sh | sh
```

Windows PowerShell (installs `kern.exe` to `%USERPROFILE%\.local\bin`):

```powershell
irm https://raw.githubusercontent.com/thepinkpolo/kern/main/scripts/install.ps1 | iex
```

No account, cloud service, AI API key, Git repository or Rust toolchain is
required for the prebuilt install.

### Build from source (developers)

Requirements: Rust **1.89+** (tested on stable 1.100) and a C compiler for
bundled SQLite (MSVC Build Tools on Windows, `cc` on macOS/Linux).

```bash
git clone https://github.com/thepinkpolo/kern && cd kern
./scripts/install.sh --from-source      # POSIX
.\scripts\install.ps1 -FromSource       # Windows PowerShell
# or: cargo build --release -p kern-cli  -> target/release/kern
```

Uninstall the executable with `./scripts/install.sh --uninstall` or
`.\scripts\install.ps1 -Uninstall`. Project data is removed separately with
`kern uninstall` inside each project. Version pinning, mirrors and manual
checksum verification are covered in the [Installation guide](/guide/installation).

## Initialize an existing project

```bash
cd /path/to/your/project
kern init
```

`kern init` creates only `.kern/` inside the project and registers the
project in `~/.kern/registry.json` (override machine home with `KERN_HOME`).
It never modifies project source, root `.gitignore` or harness config files.

What you get:

```
.kern/
├── config.toml          developer-owned settings and deterministic policies (safe to commit)
├── .gitignore           ignores state/, checkpoints/, databases and logs by default
├── state/kern.db      authoritative SQLite + FTS5 database (private operational data)
├── exports/             generated Markdown + knowledge.json (portable, opt-in to commit)
├── checkpoints/         optional snapshots
└── plugins/<name>/      declarative plugin manifests (not executed)
```

Initialization scans the project (skipping secrets, binaries and dependency
directories) and builds a verified baseline:

- manifests (`Cargo.toml`, `package.json`, `pyproject.toml`, `go.mod`, ...),
- languages, tests, documentation, agent configs, CI/deployment/schema files,
- Git branch/HEAD/worktree if `.git` exists (no history is invented),
- inferred layout and primary language with honest `inferred` provenance,
- explicit `unknown` entries for gaps such as missing Git history or tests.

Try it:

```bash
kern status
kern doctor
kern knowledge list
kern context --query "how is the project structured?"
```

## Daily workflow

```bash
# Refresh after source changes (incremental by SHA-256; no watcher daemon)
kern index

# Record a human-confirmed critical rule (always included in context packs)
kern knowledge add --kind constraint --title "Never edit generated files" \
  --content "Files under generated/ are produced by the build." --critical

# Inspect / search knowledge
kern knowledge search "generated"
kern knowledge show kn_...

# Evaluate a proposed action against deterministic project policy
kern policies check command "git push origin main"   # exit 10 = approval required
kern policies check file_write ".env"                # exit 20 = denied
kern policies check command "cargo test"             # exit 0 = allowed

# Sessions, tasks, handoffs and cooperative locks
S=$(kern --json sessions register --harness claude-code --external-id my-session | jq -r .id)
kern tasks add "Implement parser" --file src/parser.rs --session "$S"
kern tasks list
kern locks acquire src/parser.rs --session "$S" --reason "editing"
```

See the [CLI Reference](/guide/cli) for every command.

## Connect an agent

### MCP (works with most harnesses)

Run `kern mcp` as a stdio MCP server. For Claude Code, add `.mcp.json`:

```json
{
  "mcpServers": {
    "kern": { "type": "stdio", "command": "kern", "args": ["mcp"] }
  }
}
```

or let Kern print/merge snippets:

```bash
kern integrate claude-code --print
kern integrate claude-code --yes   # merges .claude/settings.json + .mcp.json, backs up existing files
```

More clients and all MCP tools/resources: [MCP Server](/guide/mcp).

### Claude Code hooks

`kern integrate claude-code --yes` adds `PreToolUse`, `SessionStart`,
`UserPromptSubmit`, `PostToolUse` and `SessionEnd` hooks that call
`kern hook claude-code`. Blocking policy decisions, context injection,
repeated-failure feedback and session tracking then happen through the
documented Claude Code hook mechanism. Details and caveats:
[Claude Code Integration](/guide/claude-code).

## Configuration

Machine-level `~/.kern/config.toml`:

```toml
version = 1

[redaction]
enabled = true
extra_patterns = ["MY_SECRET_[A-Z0-9]+"]

[plugins]
enabled = false
trusted = []
```

Project-level `.kern/config.toml` (created by `init`) contains context
budgets, index excludes, deterministic policy lists/rules, retention and
coordination TTLs. Invalid patterns or rules fail loudly at load time.

## Safe uninstall

```bash
kern uninstall                 # preview only
kern uninstall --yes           # removes .kern/ and the registry entry
kern uninstall --yes --purge-home  # also removes recognized Kern files in ~/.kern
```

Application source files are never touched. `--purge-home` removes only
recognized Kern files (`config.toml`, `registry.json`, temp/lock entries) and
preserves any unrelated files in `KERN_HOME`; the directory is removed only if
empty. Generated exports in `.kern/exports/` are removed with `.kern/`; copy
them out first if you want to keep them.

## Isolated experiments

Set `KERN_HOME` to keep machine-level files away from your real home
directory (useful for tests and trying Kern in temporary projects):

```bash
KERN_HOME=/tmp/kern-home kern init
```

PowerShell: `$env:KERN_HOME = "$env:TEMP\kern-home"`.
