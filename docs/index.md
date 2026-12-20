---
layout: home

hero:
  name: Kern
  text: Universal runtime for AI coding agents
  tagline: Persistent project intelligence, deterministic policies, cooperative coordination and continuity — local-first and harness-agnostic.
  actions:
    - theme: brand
      text: Get Started
      link: /guide/getting-started
    - theme: alt
      text: Architecture
      link: /architecture
    - theme: alt
      text: GitHub
      link: https://github.com/thepinkpolo/kern

features:
  - title: Any project
    details: Initialize existing projects with or without Git history. Kern builds a verified baseline from source, manifests, tests and docs, marks gaps as unknown, and never fabricates history.
  - title: Any agent, any harness
    details: A dual-era MCP server (16 tools, 7 resources) works with any MCP client and refreshes automatically on open/context calls; a native hook adapter, automatic lifecycle refresh and conflict-safe config merge ship for Claude Code. An honest capability registry documents 14 harness ids and their verified mechanisms.
  - title: Remember
    details: Structured project knowledge lives in a local SQLite + FTS5 database with provenance, source, confidence and freshness. Human-readable Markdown and JSON exports keep knowledge portable.
  - title: Protect
    details: Deterministic project policies for protected paths, restricted commands, approvals and dependencies; secret redaction; untrusted-content framing; read-only diagnostics with kern doctor.
  - title: Coordinate
    details: Session registration, task ownership with evidence, dependency graphs, handoffs, structured messages, shared/exclusive expiring locks and duplicate-work detection across concurrent agents.
  - title: Optimize & recover
    details: Budgeted, relevance-ranked context packs that never drop critical rules, signed token-savings estimates net of framing overhead, measured usage ingestion (CLI/MCP), redacted session recovery bundles, repeated-failure detection, recorded local quality gates, and checkpoints with preview-first, rollback-safe restore.
  - title: Coexist and stay healthy
    details: One integrated product with fixed namespaces, read-only coexistence detection in doctor, conflict-safe atomic integration with backups and rollback, automatic incremental refresh, and task completion gates using real recorded evidence.
---

## Status

Kern **v0.2.0** continues the Phase 1 foundation with production-readiness work:
automatic hook/MCP refresh, coexistence detection and conflict-safe integration,
session recovery, measured usage ingestion, quality gates and Claude Code hook
contract fixtures.

- Free and open-source (MIT)
- Local-first: no cloud, no accounts, no telemetry, no mandatory Git/GitHub
- Single native Rust binary with SQLite + FTS5 bundled (schema v3)
- Cross-platform: Windows, macOS, Linux
- No background daemon; automation is hook/MCP invocation scoped

Read the [architecture](/architecture), the verified
[harness compatibility matrix](/compatibility), the [security and privacy
model](/security-model), [acceptance evidence](/acceptance), and the living
[backlog](/backlog). Known follow-ups include maintainer-performed live Claude
Code hook execution, live Codex/OpenCode/T3 MCP checks, additional native
adapters and automatic transcript-based usage readers.

## Quick start

Install the checksum-verified prebuilt binary (no Rust required):

```bash
# macOS / Linux
curl -fsSL https://raw.githubusercontent.com/thepinkpolo/kern/main/scripts/install.sh | sh
```

```powershell
# Windows PowerShell
irm https://raw.githubusercontent.com/thepinkpolo/kern/main/scripts/install.ps1 | iex
```

Then, inside an existing project:

```bash
kern init
kern integrate claude-code --print   # review hooks + MCP snippets
kern integrate claude-code --yes     # one-time conflict-safe merge
kern doctor
kern context --query "how is storage structured?"
```

See the [Getting Started guide](/guide/getting-started) and
[Installation guide](/guide/installation) for source builds, Claude Code
hooks, MCP configuration and safe uninstall. Measured performance and token
overhead are reported in [Benchmarks](/benchmarks).
