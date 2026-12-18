# Getting Started

KERNEL is a single native binary that works on an existing project — with or
without Git, documentation or agent configuration. It never edits your
application source during initialization.

## Requirements

- Rust **1.89+** and Cargo (tested on stable 1.100)
- A C compiler for bundled SQLite: MSVC Build Tools on Windows, `cc` on
  macOS/Linux
- Node 22+ only if you want to build this documentation site

No account, cloud service, AI API key or Git repository is required.

## Build and install

From a checkout of the repository:

```bash
cargo build --release -p kernel-cli
# binary: target/release/kernel  (Windows: target\release\kernel.exe)
```

Helper installers build the release binary and copy it to a user directory
(they only manage the `kernel` executable, never project data):

```bash
./scripts/install.sh                 # -> ~/.local/bin/kernel
./scripts/install.ps1                # Windows -> %USERPROFILE%\.local\bin\kernel.exe
```

Uninstall the executable with `./scripts/install.sh --uninstall` or
`.\scripts\install.ps1 -Uninstall`. Project data is removed separately with
`kernel uninstall` inside each project.

Put `kernel` on your `PATH` (or set `KERNEL_INSTALL_DIR` / `-InstallDir`).

## Initialize an existing project

```bash
cd /path/to/your/project
kernel init
```

`kernel init` creates only `.kernel/` inside the project and registers the
project in `~/.kernel/registry.json` (override machine home with `KERNEL_HOME`).
It never modifies project source, root `.gitignore` or harness config files.

What you get:

```
.kernel/
├── config.toml          developer-owned settings and deterministic policies (safe to commit)
├── .gitignore           ignores state/, checkpoints/, databases and logs by default
├── state/kernel.db      authoritative SQLite + FTS5 database (private operational data)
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
kernel status
kernel doctor
kernel knowledge list
kernel context --query "how is the project structured?"
```

## Daily workflow

```bash
# Refresh after source changes (incremental by SHA-256; no watcher daemon)
kernel index

# Record a human-confirmed critical rule (always included in context packs)
kernel knowledge add --kind constraint --title "Never edit generated files" \
  --content "Files under generated/ are produced by the build." --critical

# Inspect / search knowledge
kernel knowledge search "generated"
kernel knowledge show kn_...

# Evaluate a proposed action against deterministic project policy
kernel policies check command "git push origin main"   # exit 10 = approval required
kernel policies check file_write ".env"                # exit 20 = denied
kernel policies check command "cargo test"             # exit 0 = allowed

# Sessions, tasks, handoffs and cooperative locks
S=$(kernel --json sessions register --harness claude-code --external-id my-session | jq -r .id)
kernel tasks add "Implement parser" --file src/parser.rs --session "$S"
kernel tasks list
kernel locks acquire src/parser.rs --session "$S" --reason "editing"
```

See the [CLI Reference](/guide/cli) for every command.

## Connect an agent

### MCP (works with most harnesses)

Run `kernel mcp` as a stdio MCP server. For Claude Code, add `.mcp.json`:

```json
{
  "mcpServers": {
    "kernel": { "type": "stdio", "command": "kernel", "args": ["mcp"] }
  }
}
```

or let KERNEL print/merge snippets:

```bash
kernel integrate claude-code --print
kernel integrate claude-code --yes   # merges .claude/settings.json + .mcp.json, backs up existing files
```

More clients and all MCP tools/resources: [MCP Server](/guide/mcp).

### Claude Code hooks

`kernel integrate claude-code --yes` adds `PreToolUse`, `SessionStart`,
`UserPromptSubmit`, `PostToolUse` and `SessionEnd` hooks that call
`kernel hook claude-code`. Blocking policy decisions, context injection,
repeated-failure feedback and session tracking then happen through the
documented Claude Code hook mechanism. Details and caveats:
[Claude Code Integration](/guide/claude-code).

## Configuration

Machine-level `~/.kernel/config.toml`:

```toml
version = 1

[redaction]
enabled = true
extra_patterns = ["MY_SECRET_[A-Z0-9]+"]

[plugins]
enabled = false
trusted = []
```

Project-level `.kernel/config.toml` (created by `init`) contains context
budgets, index excludes, deterministic policy lists/rules, retention and
coordination TTLs. Invalid patterns or rules fail loudly at load time.

## Safe uninstall

```bash
kernel uninstall                 # preview only
kernel uninstall --yes           # removes .kernel/ and the registry entry
kernel uninstall --yes --purge-home  # also removes ~/.kernel (global config + registry)
```

Application source files are never touched. Generated exports in
`.kernel/exports/` are removed with `.kernel/`; copy them out first if you want
to keep them.

## Isolated experiments

Set `KERNEL_HOME` to keep machine-level files away from your real home
directory (useful for tests and trying KERNEL in temporary projects):

```bash
KERNEL_HOME=/tmp/kernel-home kernel init
```

PowerShell: `$env:KERNEL_HOME = "$env:TEMP\kernel-home"`.
