# ADR-0005: `.kern/` layout and portable/private data separation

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
<project>/.kern/
├── config.toml       # portable, developer-owned settings and policies
├── .gitignore        # generated; ignores state/, checkpoints/, db/log/tmp
├── state/kern.db   # private authoritative SQLite database
├── exports/          # generated Markdown + knowledge.json (opt-in to commit)
├── checkpoints/      # optional snapshots with manifests + blobs
└── plugins/          # declarative plugin manifests
```

- `kern init` creates only files under `.kern/` plus an entry in
  `~/.kern/registry.json`; it never edits project root files, source code or
  harness configs.
- The generated `.kern/.gitignore` excludes operational data. Exports are
  generated but not ignored by `.kern/.gitignore`.
- `KERN_HOME` overrides `~/.kern` for tests and power users.
- `kern uninstall` previews and, with `--yes`, removes `.kern/` and the
  registry entry; `--purge-home` separately removes machine-level files.
- Init refuses to run when `.kern/` already exists.

## Consequences

- Positive: source tree untouched at init, obvious cleanup path, safe defaults
  for Git tracking, portable knowledge exports on demand.
- Negative: generated exports can become stale if the user commits them and
  forgets to re-export; file headers and doctor diagnostics make this visible.
