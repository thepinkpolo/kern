# Kern A/B benchmark

Honest, reproducible A/B comparison of Claude Code headless runs **without
Kern** (`off`) and **with Kern** (`on`). Python 3 standard library only; works on
Windows (primary) and POSIX.

Nothing here runs a real model by itself. The self-tests use
`fake_claude.py` and a fake `kern` launcher; the lead runs the real benchmark
with the desired model and a built Kern binary.

## Run

```sh
python benchmarks/ab/run_ab.py \
  --kern path/to/target/release/kern \
  --source . \
  --commit 3f469eb \
  --model <model-id> \
  --effort low \
  --reps 3 \
  --tasks all \
  --jobs 3 \
  --max-turns 30 \
  --out benchmarks/ab/results
```

- `--kern` must point to the Kern executable (named `kern` / `kern.exe`; its
  directory is prepended to `PATH` for the `on` arm because hooks call
  `kern hook claude-code`).
- `--tasks` accepts a comma-separated list of task ids (omit it for all tasks).
- `--dry-run` prints the planned clones, Kern setup, Claude commands, and
  grading commands without creating anything or invoking a model.
- The `on` arm loads Kern's MCP server with `--mcp-config .mcp.json`, because
  real installs do and its tool list costs tokens. `--no-mcp` leaves it out.
  `--strict-mcp-config` stays on in both arms so user-level MCP servers never
  load; only the project `.mcp.json` (which `kern integrate` creates in the
  `on` arm) is added.
- `--grade-timeout` (default 600s) limits hidden-test/cargo grading commands.
- `--seed` overrides the random seed; otherwise a fresh seed is generated and
  recorded in every result and in `summary.json`.

### What each run does

1. Fresh `git clone` of `--source` at `--commit` into a temporary directory.
2. Removes `.kern`, `.claude`, `.mcp.json`, `CLAUDE.md`, and `benchmarks/ab`
   from the clone in **both** arms, applies optional task `setup` steps, and
   commits that clean state. The `benchmarks/ab` removal prevents the agent
   from reading `tasks.json`, expected-answer regexes, or hidden tests.
3. Randomises the `off`/`on` order per `(task, rep)` with the recorded seed.
4. Arm `off`: `KERN_HOME` is unset and any `PATH` directory exposing a `kern`
   executable is removed.
5. Arm `on`: `KERN_HOME` is a fresh temp directory, the `--kern` directory is
   first in `PATH`, then `kern init` and `kern integrate claude-code --yes`
   run in the clone.
6. Runs Claude Code with the prompt on **stdin**:

   ```text
   claude -p --model M --effort low --output-format stream-json --verbose \
     --max-turns N --setting-sources project,local --strict-mcp-config \
     --dangerously-skip-permissions
   ```

   `--setting-sources project,local` keeps the user's global hooks/settings
   out of both arms. Unless `--no-mcp` is given, the `on` arm adds
   `--mcp-config .mcp.json` (strict mode remains enabled).
7. Parses `stream-json`, grading deterministically after the agent finishes.
8. Cleans the temporary clone, including read-only `.git` files.

Every arm/tool runs with a clean clone and no content from the repository's
own `.claude`, `.mcp.json`, `CLAUDE.md`, or `.kern` configuration.

## Tasks

`tasks.json` has 8 tasks against base commit
`3f469ebd2870db5fd5ede4b35eaa410462da3295` (the commit this benchmark was
authored on): 5 verifiable code-understanding questions and 3 small code
changes graded by hidden Cargo tests in one crate each. Hidden
tests live in `benchmarks/ab/hidden/` and are copied into the clone only after
the agent finishes.

| Task id | Kind | Expected answer / required change |
| --- | --- | --- |
| `understand-hook-normalization` | regex all | `normalize_event`, defined in `crates/adapters/kern-adapter-claude-code/src/lib.rs` |
| `understand-lock-ttl` | regex all | `1800` seconds, `lock_ttl_seconds` in `CoordinationSection::default`, `crates/kern-core/src/config.rs` |
| `understand-newer-schema` | regex all | Storage returns an error saying the database schema version is `newer` than the binary supports and to `upgrade` Kern (no downgrade/migration) |
| `understand-critical-rules-budget` | regex all | Critical rules are always included in full even over budget, under the exact heading `## Critical rules (never omitted)` |
| `understand-restore-hash-mismatch` | regex all | Restore is refused with a stale-preview conflict error; the developer must rerun the preview (`preview` again) |
| `change-npm-token-redaction` | hidden cargo test (`kern-security`) | Add built-in `npm_token` redaction for standalone `npm_` + exactly 36 ASCII alphanumerics, `[REDACTED:npm_token]`, idempotent, findings aggregated |
| `change-windows-tool-action-mapping` | hidden cargo test (`kern-protocol`) | Add `PowerShell`/`pwsh`/`powershell` as command tools, `WriteFile` as file write, `DeleteFile` as file delete, with normal same-as-existing target handling/empty target |
| `change-gate-name-case-uniqueness` | hidden cargo test (`kern-core`) | Check-gate name uniqueness is case-insensitive after trimming (`fmt` vs `FMT` rejected) |

All five expected answers were verified against the source at `3f469eb`. All
three hidden tests were run locally against the base commit (they fail) and
against temporary reference solutions (they pass); the reference solutions
were reverted and are not committed. Hidden test files:

- `hidden/kern_security_ab_hidden.rs` → `crates/kern-security/tests/ab_hidden.rs`
- `hidden/kern_protocol_ab_hidden.rs` → `crates/kern-protocol/tests/ab_hidden.rs`
- `hidden/kern_core_ab_hidden.rs` → `crates/kern-core/tests/ab_hidden.rs`

## Task schema

```json
{
  "id": "task-id",
  "prompt": "sent to Claude on stdin",
  "setup": [
    {"write_files": {"relative/path": "contents"}},
    {"command": ["optional", "argv"], "timeout": 120}
  ],
  "grade": {
    "type": "answer_regex_all | answer_regex_none | command | files_unchanged",
    "checks": [{"name": "label", "pattern": "regex"}],
    "hidden_files": [{"src": "hidden/foo.rs", "dst": "crates/x/tests/foo.rs"}],
    "command": ["cargo", "test", "-p", "x", "--test", "foo"],
    "paths": ["optional/relative/path"]
  }
}
```

- `setup` is optional. `write_files` and `command` steps run in the clone
  before the clean-state commit in both arms. `command` may be an argv list or
  a string.
- `answer_regex_all` requires every regex to match the final answer.
  `answer_regex_none` requires none to match. Python `re.MULTILINE`; use inline
  `(?i)` for case-insensitive checks. Each regex is one check.
- `command` copies `hidden_files` from `benchmarks/ab/` into the clone **after**
  the agent finishes, then runs the command in the clone and requires exit 0.
  Both copying and exit status count as checks. A cargo target cache is shared
  across runs in a temp dir (never inside the clone) to speed up builds.
- `files_unchanged` checks `git status --porcelain` is empty for each listed
  path (or the whole tree when `paths` is omitted).

Score = fraction of checks passed; `passed` is true only when every check
passes.

## Results and summary

- `results.jsonl`: one appended JSON line per finished `(task, rep, arm)` run.
  Re-running with the same `--out` skips any `(task, rep, arm)` already present
  in `results.jsonl`; delete the file (or use a new `--out`) to rerun.
- Each record stores only measurements, the final answer, tool **names**
  (with counts), token/cost/duration/turn numbers, check names/passed flags,
  and error categories. It never stores raw transcripts, tool inputs, stderr,
  environment variables, or filesystem paths.
- Parsing: each unique assistant `message.id` counts once as a request; split
  events for the same id are merged without double-counting usage or repeated
  tool-use ids. `weighted_tokens = input + 1.25*cache_creation +
  0.1*cache_read + 5*output`. Both the stream-derived usage and the final
  `result` event's `usage` / `modelUsage` are stored, together with
  `usage_matches_result` and `usage_matches_model_usage` cross-check flags.
  If assistant events carry no usage but the result event does, the result
  usage is used as the primary fallback (`usage_source = "result"`).
- Errors, timeouts, non-zero exits, model error results, and missing result
  events are recorded as failed runs with `status`/`error` set and score 0;
  they are never dropped from the summary. A timeout kills the process tree.
- `summary.json`:
  - `by_arm` and `by_task[task][arm]`: mean, median, and sample sd (`n-1`) for
    `weighted_tokens`, `cost_usd`, `requests`, `tool_calls`, `duration_ms`,
    `pass_rate`, and `score`, plus `n`, `passed`, `errors`.
  - `paired`: pairs by `(task, rep)` that have both arms. Per metric:
    `mean_off`, `mean_on`, paired difference summary
    (`mean_paired_diff`, `median_paired_diff`), `relative_change_pct =
    (mean_on - mean_off) / mean_off * 100`, bootstrap 95% percentile interval
    `ci95_relative_pct`, `ci95_relative_includes_zero`, and an `interpretation`
    string that explicitly states when the interval includes zero.
    Bootstrap seed/resample count are recorded in `config` (default 2000
    resamples, recorded seed). Negative relative change means fewer
    tokens/cost/etc. with Kern.
  - `ci_includes_zero`: flat list of metric interpretations whose interval
    includes zero, for quick reading.
  - `config` contains no source, binary, output, or home paths.

## Self-tests

```sh
python -m unittest benchmarks/ab/test_run_ab.py -v
```

Tests cover stream parsing, split-message/tool dedupe, usage fallback,
regex/files/command grading, hidden-file copy timing, score fractions, resume,
summary stats and paired bootstrap CIs including/excluding zero, timeouts,
arm setup/cleanup (including PATH isolation and readonly `.git` cleanup), and
`--dry-run` / `--no-mcp`. They never invoke real `claude`, `codex`, or
`opencode`.

`fake_claude.py` reads an optional JSON scenario from `FAKE_CLAUDE_SCENARIO`
(see its docstring) to emit deterministic `stream-json`; if `FAKE_CLAUDE_LOG`
is set it appends one JSON line per invocation with argv, prompt, cwd, and
layout/env facts for tests. A `.py` path passed to `--claude` is launched with
the current Python interpreter.

## Longer sessions

`scenarios.py` covers what single prompts cannot show: long command output and
work that continues in a new session. See its docstring for the scenarios. Held-out
tasks are in `tasks_heldout.json` (`--tasks-file`); do not tune Kern on them.

## Failed runs

A run that times out or crashes reports few or no tokens. Its pair is left out
of token, cost and time statistics, and still counts in `pass_rate` and
`score`. Each metric reports its own `n_pairs`.

## Known gaps

- Only the `claude-code` harness is covered.
- The benchmark measures one model/effort per invocation; use `--reps` and the
  paired bootstrap CI for noise rather than treating one run as decisive.
- Hidden code-change tests compile Cargo per clone; the shared target cache
  helps dependency builds but each clone still recompiles path crates.
- `--strict-mcp-config` is kept in both arms for fairness, so the
  `on` arm gets only the project `.mcp.json` Kern wrote.
- Windows real-CLI integration was validated with fakes and a dry-run; actual
  Claude CLI behavior depends on the installed `claude` version accepting the
  documented flags.
