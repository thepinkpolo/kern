# Measured Benchmarks and Token Accounting

> **Measured:** 2026-12-18 on Windows 11 (local machine), release binary
> `kern 0.1.0`, `rustc 1.100.0`. Raw output:
> [`benchmarks/benchmark.py`](https://github.com/thepinkpolo/kern/blob/main/benchmarks/benchmark.py)
> and [`docs/benchmarks-results.json`](https://github.com/thepinkpolo/kern/blob/main/docs/benchmarks-results.json).
>
> These are single-run measurements on one machine, not a rigorous benchmark
> suite. Re-run `python benchmarks/benchmark.py --kern target/release/kern`
> on your hardware for your own numbers. Kern publishes only measured results
> and does not extrapolate them to other environments.

## Method

`benchmarks/benchmark.py` generates a realistic 134-file TypeScript/JavaScript
service project (no Git repository, no documentation) with a `package.json`,
migrations, tests, config, deploy script and a sensitive `.env` file. It then:

1. Runs `kern init` and measures wall-clock time.
2. Runs `kern index` with no changes.
3. Adds 32 project knowledge notes across eight kinds plus one critical rule
   (46 total knowledge entries after reconstruction).
4. Requests context packs for five queries at budgets of 800, 1200 and 4000
   estimated tokens and records tokens, baseline, saved estimate and framing
   overhead.
5. Feeds `SessionStart` and `PreToolUse` payloads to `kern hook claude-code`.
6. Reads `kern status` and `kern usage summary`.

Token estimates use `ceil(bytes / 4)` (explicitly an estimate, not a tokenizer).
`measured_tokens` is not populated automatically by any harness integration yet
and remains 0 in these runs.

## Results

| Measurement | Result |
| --- | ---: |
| Release binary size (`kern.exe`) | 7,587,328 bytes (~7.2 MiB) |
| CLI startup (`kern --version`, avg of 15) | 39.3 ms |
| `kern init` (134 files, 13 baseline entries) | 354.3 ms |
| `kern index` with no changes | 68.4 ms |
| `kern status` | 22.8 ms |
| `kern hook claude-code` PreToolUse (allowed, avg of 10) | 28.3 ms |
| `kern hook claude-code` SessionStart (payload) | 28.3 ms, 10,475 bytes output |
| Database after 46 knowledge entries | 249,856 bytes (~244 KiB) |
| Generated exports (7 files) | 18,945 bytes |
| Context pack generation (per query) | 23.9–27.5 ms |
| Framing overhead per context pack | 385–407 bytes (~96–102 estimated tokens) |

### Context pack efficiency vs. a compact full knowledge dump

Baseline = all fresh trusted knowledge rendered in a compact `- [kind] Title:
content` dump (`1,760` estimated tokens). `saved` is **signed**:
`baseline_tokens - estimated_tokens(pack)` and includes Kern's own framing and
per-entry metadata.

| Budget | Avg. pack tokens | Avg. saved vs. baseline | Saved % | Included / omitted |
| ---: | ---: | ---: | ---: | --- |
| 800 | 783 | +977 | ~55% | 10–12 / 34–36 |
| 1200 | 1,182 | +578 | ~33% | 17–18 / 28–29 |
| 4000 | 2,585 | **−825** | **−47%** | 41 / 5 |

What this shows honestly:

- At **tight budgets** (800–1200 tokens), relevance ranking and budget packing
  cut about **32–56%** of estimated tokens compared with dumping the whole
  knowledge base, while always keeping the critical rule.
- At a **generous 4000-token budget**, most entries fit, and Kern's verbose
  attribution lines (`provenance`, `source`, `observed_at`, `confidence`) plus
  framing make the pack **larger** than the compact baseline. With signed
  accounting this shows up as a **negative** savings estimate (−825 tokens,
  ~47% overhead), not a fake zero or positive claim.
- Framing overhead alone is modest (~0.4 KiB per pack), but metadata and
  including more entries dominate at large budgets.
- Zero context packs ran at 4000 for no knowledge; on an empty knowledge base
  the framing is pure overhead (negative savings). The signed estimate reports
  that cost.
- `usage summary` after the run: 16 events, measured tokens 0, signed estimated
  savings +2,826 tokens, 101,309 bytes returned, 6,373 overhead bytes
  (representative of the 10 bounded packs minus the five 4000-budget packs and
  the SessionStart pack). Overhead is reported separately and not deducted a
  second time.

## Hook and storage overhead

- Every hook invocation is a separate process (~28 ms here including SQLite
  open, session touch, audit write, and JSON output). `PreToolUse` for an
  allowed action emits no stdout.
- `SessionStart` injects a context pack; at the default 4000-token budget that
  was **10.5 KiB** for 46 knowledge entries. Tightening
  `context.max_tokens` in `.kern/config.toml` directly reduces that payload.
- After init, `.kern/state/kern.db` was ~244 KiB for 134 files and 13 baseline
  entries; after 33 manual knowledge entries it was ~244 KiB (SQLite pages).
- No background daemon or file watcher runs; overhead exists only when a
  command or hook is invoked.

## Known limitations of these measurements

- Single machine, single run, Windows release build; numbers vary with
  hardware, filesystem cache and antivirus/EDR scanning.
- Estimates use bytes/4, not a model tokenizer; real tokenizers differ.
- `measured_tokens` ingestion from harnesses is not implemented yet.
- A broader benchmark suite (concurrent sessions, lock contention, large
  repositories, cross-platform comparison) remains in the backlog.
