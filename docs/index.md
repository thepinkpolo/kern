---
layout: home

hero:
  name: KERNEL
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
    details: Initialize existing projects with or without Git history. KERNEL builds a verified baseline from source, manifests, tests and docs, marks gaps as unknown, and never fabricates history.
  - title: Any agent, any harness
    details: A versioned Universal Hook Protocol, an honest capability registry and a dual-era MCP server connect Claude Code, Codex, Gemini CLI, OpenCode, Cursor, Windsurf, Copilot, Cline, Kilo Code, Antigravity and future harnesses.
  - title: Remember
    details: Structured project knowledge lives in a local SQLite + FTS5 database with provenance, source, confidence and freshness. Human-readable Markdown and JSON exports keep knowledge portable.
  - title: Protect
    details: Deterministic project policies for protected paths, restricted commands, approvals and dependencies; secret redaction; untrusted-content framing; read-only diagnostics with kernel doctor.
  - title: Coordinate
    details: Session registration, task ownership with evidence, dependency graphs, handoffs, structured messages, shared/exclusive expiring locks and duplicate-work detection across concurrent agents.
  - title: Optimize & continue
    details: Budgeted, relevance-ranked context packs that never drop critical rules, measured-vs-estimated usage accounting, repeated-failure detection, checkpoints with previewable restore and session recovery.
---

## Status

KERNEL is in its **Phase 1 foundation** (v0.1.0).

- Free and open-source (MIT)
- Local-first: no cloud, no accounts, no telemetry, no mandatory Git/GitHub
- Single native Rust binary with SQLite + FTS5 bundled
- Cross-platform: Windows, macOS, Linux

Read the [architecture](/architecture), the verified
[harness compatibility matrix](/compatibility), the [security and privacy
model](/security-model), and the living [backlog](/backlog).

## Quick start

```bash
cargo build --release -p kernel-cli
cd /path/to/existing/project
/path/to/kernel init
kernel doctor
kernel status
kernel context --query "how is storage structured?"
```

See the [Getting Started guide](/guide/getting-started) for installation,
Claude Code hooks, MCP configuration and safe uninstall.
