# Architecture Decision Records

| ADR | Title | Status |
| --- | --- | --- |
| [0001](0001-local-first-sqlite-fts5.md) | Local-first SQLite + FTS5 as authoritative store | Accepted |
| [0002](0002-universal-hook-protocol-and-capability-registry.md) | Versioned Universal Hook Protocol and honest capability registry | Accepted |
| [0003](0003-phase1-dependency-and-git-strategy.md) | Phase 1 dependency policy and Git metadata without `gix` | Accepted |
| [0004](0004-dual-era-mcp-server-in-tree.md) | Dual-era MCP stdio server implemented in-tree | Accepted |
| [0005](0005-project-layout-and-privacy-separation.md) | `.kern/` layout and portable/private data separation | Accepted |
| [0006](0006-deterministic-policy-engine.md) | Deterministic policy engine and advisory enforcement boundary | Accepted |
| [0007](0007-naming-and-binary-distribution.md) | Standardize naming as Kern / `kern` and distribute prebuilt binaries | Accepted |

ADRs record decisions that affect multiple crates. Superseding an ADR means
adding a new record that references the old one; old records are not rewritten.
