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
    details: A dual-era MCP server (14 tools, 7 resources) works with any MCP client; a native hook adapter and config merge ship for Claude Code today. An honest capability registry documents 14 harness ids and their verified mechanisms.
  - title: Remember
    details: Structured project knowledge lives in a local SQLite + FTS5 database with provenance, source, confidence and freshness. Human-readable Markdown and JSON exports keep knowledge portable.
  - title: Protect
    details: Deterministic project policies for protected paths, restricted commands, approvals and dependencies; secret redaction; untrusted-content framing; read-only diagnostics with kern doctor.
  - title: Coordinate
    details: Session registration, task ownership with evidence, dependency graphs, handoffs, structured messages, shared/exclusive expiring locks and duplicate-work detection across concurrent agents.
  - title: Optimize & recover
    details: Budgeted, relevance-ranked context packs that never drop critical rules, signed token-savings estimates net of framing overhead, repeated-failure detection, and checkpoints with preview-first, rollback-safe restore.
---

## Status

Kern is in its **Phase 1 foundation** (v0.1.0).

- Free and open-source (MIT)
- Local-first: no cloud, no accounts, no telemetry, no mandatory Git/GitHub
- Single native Rust binary with SQLite + FTS5 bundled
- Cross-platform: Windows, macOS, Linux

Read the [architecture](/architecture), the verified
[harness compatibility matrix](/compatibility), the [security and privacy
model](/security-model), [acceptance evidence](/acceptance), and the living
[backlog](/backlog). Phase 1 is complete as a foundation with explicit
follow-ups (live Claude Code hook session test, additional native adapters,
and more) tracked there.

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
kern doctor
kern context --query "how is storage structured?"
kern integrate claude-code --print   # hooks + MCP snippets
```

See the [Getting Started guide](/guide/getting-started) and
[Installation guide](/guide/installation) for source builds, Claude Code
hooks, MCP configuration and safe uninstall. Measured performance and token
overhead are reported in [Benchmarks](/benchmarks).
