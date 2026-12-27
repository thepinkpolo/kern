# Measured Benchmarks and Token Accounting

## With and without Kern (v0.3.0, 2026-12-27)

Claude Code 2.1 with Claude Haiku 5.5 at low effort on Windows 11, working on
this repository at commit `3f469eb`. Graded by code, not by a model. "Weighted
tokens" are `input + 1.25 * cache write + 0.1 * cache read + 5 * output`, which
follows API price ratios. It is not the formula of any subscription limit.
Every run is listed in
[`benchmarks-ab-results.json`](https://github.com/thepinkpolo/kern/blob/main/docs/benchmarks-ab-results.json).

### Single short tasks

16 tasks, 3 repetitions, 48 pairs, Kern's MCP server loaded.

| Measure | Change with Kern | 95% interval |
| --- | ---: | --- |
| Weighted tokens | -4.5% | -9.3% to +0.5% |
| Model requests | -8.8% | -16.3% to -0.8% |
| Tasks passed | 48 of 48, both | |

The token saving is small and its interval includes zero. Eight tasks were known
while the code hints were designed (-5.7%). The other eight were written
afterwards without knowledge of the hints and were not tuned for (-3.3%). Single
tasks ranged from -24% to +19%.

### Continuing earlier work

A session does some work, then one more request follows. Three repetitions each.

| Follow-up | Same long session | New session | New session with Kern |
| --- | ---: | ---: | ---: |
| Add a test for the last change | 256,085 (3/3) | 39,442 (3/3) | 36,088 (3/3) |
| Apply a rule given with the last request | 234,746 (3/3) | 41,671 (1/3) | 36,430 (3/3) |
| Apply a rule given five requests ago | 84,017 (3/3) | 58,289 (0/3) | 60,170 (3/3) |

Weighted tokens of the follow-up, runs that met every check in brackets. The
long session held about 142,000 tokens in the first two rows and 33,000 in the
third. Most of the saving comes from starting a new session. Kern's part is that
the new session still knows what the user said.

### Long command output

`cargo test --workspace` followed by two questions, three repetitions: 182,086
weighted tokens without Kern, 161,991 with it (-11%). Both reported every count
and the planted compiler warning in all runs. With short outputs (about 2 KB)
nothing is condensed, and Kern used 12% more in three repetitions.

### What to know about these numbers

- One small model, one repository, non-interactive sessions. Larger models and
  long interactive days were not measured. Three repetitions show direction, not
  a precise size.
- The rule scenarios first failed with Kern (0/3 and 1/3). The handoff was fixed
  and measured again; the table shows the fixed version. The other rows and the
  short tasks were measured before that fix, which changes only the handoff text.
- Two held-out questions had graders that rejected correct wording. The patterns
  were corrected after the run and applied to the stored answers of both arms.
- One earlier run without the MCP server showed -10.8% on the first eight tasks.


# Local performance (v0.2.0)

> **Measured:** 2026-12-20 on Windows 11 (local machine), release binary
> `kern 0.2.0`, `rustc 1.100.0`. Raw output:
> [`benchmarks/benchmark.py`](https://github.com/thepinkpolo/kern/blob/main/benchmarks/benchmark.py)
> and [`docs/benchmarks-results.json`](https://github.com/thepinkpolo/kern/blob/main/docs/benchmarks-results.json).
>
> These are single-run measurements on one machine, not a rigorous benchmark
> suite. Re-run `python benchmarks/benchmark.py --kern target/release/kern` on
> your hardware for your own numbers. Kern publishes only measured results and
> does not extrapolate them to other environments.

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
5. Measures the v0.2.0 workflows: a configured local quality gate
   (`echo bench-smoke-ok`) attached to a task and required before completion,
   explicit measured usage recording (1200 input + 300 output tokens), and a
   redacted session recovery bundle with a handoff message and an owned task.
6. Feeds `SessionStart` and `PreToolUse` payloads to `kern hook claude-code`.
   `SessionStart` now includes a forced automatic incremental refresh.
7. Reads `kern status` and `kern usage summary`.

Token estimates use `ceil(bytes / 4)` (explicitly an estimate, not a tokenizer).
`measured_tokens` is populated only when explicitly reported via
`kern usage record` / MCP `kern_record_usage`; `kern usage sessions` reads
transcripts since v0.3.0.

## Results

| Measurement | Result |
| --- | ---: |
| Release binary size (`kern.exe`) | 8,008,192 bytes (~7.6 MiB) |
| CLI startup (`kern --version`, avg of 15) | 15.3 ms (median 14.1, max 22.8) |
| `kern init` (134 files, 13 baseline entries) | 279.2 ms |
| `kern index` with no changes | 77.5 ms |
| `kern status` | 21.9 ms |
| `kern hook claude-code` PreToolUse (allowed, avg of 10) | 27.1 ms |
| `kern hook claude-code` SessionStart (with forced refresh) | 83.6 ms, 10,538 bytes output |
| Database after 46 knowledge entries | 262,144 bytes (256 KiB) |
| Generated exports (7 files) | 18,990 bytes |
| Context pack generation (per query) | 22.8–29.0 ms |
| Framing overhead per context pack | 385–407 bytes (~96–102 estimated tokens) |

### v0.2.0 workflow measurements

| Measurement | Result |
| --- | ---: |
| `kern check run` (one `echo` gate via platform shell) | 69.8 ms, passed |
| Gated task completion after passing check evidence | 30.8 ms, done |
| `kern usage record` (input 1200 + output 300) | 27.8 ms, measured_tokens 1500 |
| `kern context --recover` (one handoff, one owned task, 41 context items) | 27.4 ms, 10,865 bytes |

### Context pack efficiency vs. a compact full knowledge dump

Baseline = all fresh trusted knowledge rendered in a compact `- [kind] Title:
content` dump (`1,760` estimated tokens). `saved` is **signed**:
`baseline_tokens - estimated_tokens(pack)` and includes Kern's own framing and
per-entry metadata.

| Budget | Avg. pack tokens | Avg. saved vs. baseline | Saved % | Included / omitted |
| ---: | ---: | ---: | ---: | --- |
| 800 | 783 | +977 | ~56% | 11.6 / 34.4 |
| 1200 | 1,182 | +578 | ~33% | 17.8 / 28.2 |
| 4000 | 2,529 | **−769** | **−44%** | 41 / 5 |

What this shows honestly:

- At **tight budgets** (800–1200 tokens), relevance ranking and budget packing
  cut about **33–56%** of estimated tokens compared with dumping the whole
  knowledge base, while always keeping the critical rule.
- At a **generous 4000-token budget**, most entries fit, and Kern's verbose
  attribution lines (`provenance`, `source`, `observed_at`, `confidence`) plus
  framing make the pack **larger** than the compact baseline. With signed
  accounting this shows up as a **negative** savings estimate (−769 tokens,
  ~44% overhead), not a fake zero or positive claim.
- Framing overhead alone is modest (~0.4 KiB per pack), but metadata and
  including more entries dominate at large budgets.
- `usage summary` after the run: 18 events, **measured tokens 1,500**, signed
  estimated savings +2,325 tokens, 110,350 bytes returned, 6,769 overhead bytes.
  Measured tokens and estimated savings are separate columns and are never
  merged into one claim.

## Hook and storage overhead

- Every hook invocation is a separate process (~27 ms for allowed PreToolUse
  here including SQLite open, session touch, audit write and JSON handling).
  `SessionStart` (~84 ms) additionally performs the forced automatic refresh
  of 134 unchanged files plus context generation; `SessionEnd` also refreshes.
  `UserPromptSubmit`/`Stop` refresh only after the configured throttle interval
  (default 60s). No background daemon or file watcher runs.
- `PreToolUse` for an allowed action emits no stdout.
- At the default 4000-token budget, `SessionStart` injected ~10.5 KiB for 46
  knowledge entries. Tightening `context.max_tokens` directly reduces payload.
- After init, `.kern/state/kern.db` was ~256 KiB for 134 files, 13 baseline
  entries and later 46 knowledge/check/task rows; SQLite pages dominate.

## Known limitations of these measurements

- Single machine, single run, Windows release build; numbers vary with
  hardware, filesystem cache and antivirus/EDR scanning. An earlier cold run
  after compilation measured a much slower init due to external scanning.
- Estimates use bytes/4, not a model tokenizer; real tokenizers differ.
- A broader benchmark suite (concurrent sessions, lock contention, large
  repositories, macOS/Linux comparison, storage growth over time) remains in
  the backlog.
