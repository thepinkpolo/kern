# ADR-0005: `.kernel/` layout and portable/private data separation

- Status: Accepted
- Date: 2026-12-18
- Phase: 0/1

## Context

Project knowledge should be portable, while sessions, audit logs, messages,
locks and checkpoints are private operational data that must not leak into Git
by default. Initialization must not modify existing application source or
overwrite existing agent configurations. Installation must be reversible.

## Decision

```
<project>/.kernel/
├── config.toml       # portable, developer-owned settings and policies
├── .gitignore        # generated; ignores state/, checkpoints/, db/log/tmp
├── state/kernel.db   # private authoritative SQLite database
├── exports/          # generated Markdown + knowledge.json (opt-in to commit)
├── checkpoints/      # optional snapshots with manifests + blobs
└── plugins/          # declarative plugin manifests
```

- `kernel init` creates only files under `.kernel/` plus an entry in
  `~/.kernel/registry.json`; it never edits project root files, source code or
  harness configs.
- The generated `.kernel/.gitignore` excludes operational data. Exports are
  generated but not ignored by `.kernel/.gitignore`.
- `KERNEL_HOME` overrides `~/.kernel` for tests and power users.
- `kernel uninstall` previews and, with `--yes`, removes `.kernel/` and the
  registry entry; `--purge-home` separately removes machine-level files.
- Init refuses to run when `.kernel/` already exists.

## Consequences

- Positive: source tree untouched at init, obvious cleanup path, safe defaults
  for Git tracking, portable knowledge exports on demand.
- Negative: generated exports can become stale if the user commits them and
  forgets to re-export; file headers and doctor diagnostics make this visible.
