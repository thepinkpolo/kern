#!/usr/bin/env python3
"""Self-tests for benchmarks/ab/run_ab.py using fake_claude.py and a fake kern.

Run with:
    python -m unittest benchmarks/ab/test_run_ab.py -v
"""

from __future__ import annotations

import json
import os
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
if str(HERE) not in sys.path:
    sys.path.insert(0, str(HERE))

import run_ab  # noqa: E402
import fake_claude  # noqa: E402, F401

RUN_AB = HERE / "run_ab.py"
FAKE_CLAUDE = HERE / "fake_claude.py"
TASKS = HERE / "tasks.json"


def _cleanup(path: Path) -> None:
    run_ab.remove_tree(path)


def _git_env() -> dict[str, str]:
    env = dict(os.environ)
    env.update(
        {
            "GIT_AUTHOR_NAME": "Bench Test",
            "GIT_AUTHOR_EMAIL": "bench@example.invalid",
            "GIT_COMMITTER_NAME": "Bench Test",
            "GIT_COMMITTER_EMAIL": "bench@example.invalid",
            "GIT_TERMINAL_PROMPT": "0",
        }
    )
    return env


def _git(cwd: Path, *args: str) -> None:
    result = subprocess.run(
        ["git", *args],
        cwd=str(cwd),
        env=_git_env(),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        timeout=60,
    )
    if result.returncode != 0:
        raise AssertionError(
            f"git {' '.join(args)} failed ({result.returncode}): {result.stderr}"
        )


def make_git_repo(root: Path, files: dict[str, str] | None = None) -> Path:
    root.mkdir(parents=True, exist_ok=True)
    _git(root, "init", "-q")
    default_files = {"README.md": "# fixture\n", "src.txt": "old\n"}
    for rel, content in {**default_files, **(files or {})}.items():
        target = root / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")
    _git(root, "add", "-A")
    _git(
        root,
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-q",
        "-m",
        "fixture",
    )
    return root


def write_fake_kern(directory: Path) -> tuple[Path, Path]:
    """Create a fake `kern` launcher and return (launcher, log_path)."""
    directory.mkdir(parents=True, exist_ok=True)
    script = directory / "fake_kern_impl.py"
    log_path = directory / "kern.log"
    script.write_text(
        """import json, os, sys
from pathlib import Path

log = os.environ.get("FAKE_KERN_LOG")
if log:
    with open(log, "a", encoding="utf-8") as handle:
        handle.write(json.dumps({
            "argv": sys.argv[1:],
            "cwd": os.getcwd(),
            "kern_home": os.environ.get("KERN_HOME"),
            "kern_which": __import__("shutil").which("kern"),
        }) + "\\n")
args = sys.argv[1:]
if args == ["init"]:
    Path(".kern").mkdir(exist_ok=True)
    Path(".kern/config.toml").write_text("[project]\\nname = \\"fixture\\"\\n", encoding="utf-8")
elif args[:2] == ["integrate", "claude-code"] and "--yes" in args:
    Path(".claude").mkdir(exist_ok=True)
    Path(".claude/settings.json").write_text(json.dumps({
        "hooks": {"PreToolUse": [{"hooks": [{"type": "command", "command": "kern hook claude-code"}]}]}
    }), encoding="utf-8")
    Path(".mcp.json").write_text(json.dumps({
        "mcpServers": {"kern": {"command": "kern", "args": ["mcp"]}}
    }), encoding="utf-8")
else:
    sys.exit(2)
""",
        encoding="utf-8",
    )
    if os.name == "nt":
        launcher = directory / "kern.cmd"
        launcher.write_text(
            f'@echo off\r\n"{sys.executable}" "{script}" %*\r\n',
            encoding="utf-8",
        )
    else:
        launcher = directory / "kern"
        launcher.write_text(
            f'#!/bin/sh\nexec "{sys.executable}" "{script}" "$@"\n',
            encoding="utf-8",
        )
        launcher.chmod(0o755)
    return launcher, log_path


def read_jsonl(path: Path) -> list[dict]:
    if not path.is_file():
        return []
    return [
        json.loads(line)
        for line in path.read_text(encoding="utf-8").splitlines()
        if line.strip()
    ]


class ParseStreamTests(unittest.TestCase):
    def test_parse_stream_dedupes_split_messages_and_tools(self) -> None:
        msg1_usage = {
            "input_tokens": 100,
            "output_tokens": 10,
            "cache_read_input_tokens": 50,
            "cache_creation_input_tokens": 20,
        }
        msg2_usage = {
            "input_tokens": 200,
            "output_tokens": 30,
            "cache_read_input_tokens": 0,
            "cache_creation_input_tokens": 0,
        }
        lines = [
            {"type": "system", "subtype": "init"},
            {
                "type": "assistant",
                "message": {
                    "id": "msg_1",
                    "content": [
                        {"type": "text", "text": "partial"},
                        {"type": "tool_use", "id": "t1", "name": "Read", "input": {}},
                    ],
                    "usage": msg1_usage,
                },
            },
            # Same message id emitted again (split message); usage must not be
            # added twice and the repeated tool id must not be counted twice.
            {
                "type": "assistant",
                "message": {
                    "id": "msg_1",
                    "content": [
                        {"type": "tool_use", "id": "t1", "name": "Read", "input": {}},
                        {"type": "tool_use", "id": "t2", "name": "Bash", "input": {}},
                    ],
                    "usage": msg1_usage,
                },
            },
            {
                "type": "assistant",
                "message": {
                    "id": "msg_2",
                    "content": [
                        {"type": "tool_use", "id": "t3", "name": "Grep", "input": {}},
                    ],
                    "usage": msg2_usage,
                },
            },
            {
                "type": "result",
                "subtype": "success",
                "is_error": False,
                "duration_ms": 1200,
                "num_turns": 4,
                "result": "final answer",
                "total_cost_usd": 0.02,
                "usage": {
                    "input_tokens": 300,
                    "output_tokens": 40,
                    "cache_read_input_tokens": 50,
                    "cache_creation_input_tokens": 20,
                },
                "modelUsage": {
                    "model-x": {
                        "inputTokens": 300,
                        "outputTokens": 40,
                        "cacheReadInputTokens": 50,
                        "cacheCreationInputTokens": 20,
                        "costUSD": 0.02,
                    }
                },
            },
        ]
        text = "\n".join(json.dumps(line) for line in lines)
        parsed = run_ab.parse_claude_stream(text, elapsed_ms=9999)
        self.assertEqual(parsed["requests"], 2)
        self.assertEqual(parsed["stream_usage"]["input_tokens"], 300)
        self.assertEqual(parsed["stream_usage"]["output_tokens"], 40)
        self.assertEqual(parsed["stream_usage"]["cache_read_input_tokens"], 50)
        self.assertEqual(parsed["stream_usage"]["cache_creation_input_tokens"], 20)
        self.assertEqual(parsed["input_tokens"], 300)
        self.assertEqual(parsed["output_tokens"], 40)
        self.assertEqual(parsed["cache_read_tokens"], 50)
        self.assertEqual(parsed["cache_creation_tokens"], 20)
        self.assertAlmostEqual(parsed["weighted_tokens"], 530.0)
        self.assertEqual(
            parsed["tool_calls"], {"Bash": 1, "Grep": 1, "Read": 1}
        )
        self.assertEqual(parsed["tool_call_count"], 3)
        self.assertAlmostEqual(parsed["total_cost_usd"], 0.02)
        self.assertEqual(parsed["duration_ms"], 1200)
        self.assertEqual(parsed["num_turns"], 4)
        self.assertEqual(parsed["final_answer"], "final answer")
        self.assertTrue(parsed["usage_matches_result"])
        self.assertTrue(parsed["usage_matches_model_usage"])
        self.assertEqual(parsed["model_usage"]["model-x"]["cost_usd"], 0.02)
        self.assertEqual(parsed["result_usage"]["input_tokens"], 300)
        self.assertEqual(parsed["usage_source"], "model_usage")

    def test_parse_stream_malformed_lines_and_fallback(self) -> None:
        lines = [
            "not json at all",
            "[]",
            json.dumps(
                {
                    "type": "assistant",
                    "message": {
                        "content": [{"type": "text", "text": "assistant fallback"}]
                    },
                }
            ),
        ]
        parsed = run_ab.parse_claude_stream("\n".join(lines), elapsed_ms=50)
        self.assertEqual(parsed["bad_stream_lines"], 2)
        self.assertFalse(parsed["result_present"])
        self.assertEqual(parsed["final_answer"], "assistant fallback")
        self.assertEqual(parsed["duration_ms"], 50)

        # Result usage is used as a fallback when assistant events have no
        # usage, while the cross-check records the discrepancy.
        lines2 = [
            json.dumps({"type": "assistant", "message": {"id": "m1", "content": []}}),
            json.dumps(
                {
                    "type": "result",
                    "result": "ok",
                    "duration_ms": 10,
                    "num_turns": 1,
                    "total_cost_usd": 0.1,
                    "usage": {
                        "input_tokens": 10,
                        "output_tokens": 2,
                        "cache_read_input_tokens": 0,
                        "cache_creation_input_tokens": 0,
                    },
                }
            ),
        ]
        parsed2 = run_ab.parse_claude_stream("\n".join(lines2), elapsed_ms=10)
        self.assertEqual(parsed2["usage_source"], "result")
        self.assertEqual(parsed2["input_tokens"], 10)
        self.assertAlmostEqual(parsed2["weighted_tokens"], 10 + 2 * 5)
        self.assertFalse(parsed2["usage_matches_result"])


class GradingTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp(prefix="ab grade test "))

    def tearDown(self) -> None:
        _cleanup(self.tmp)

    def _task(self, grade: dict) -> dict:
        return {"id": "t", "prompt": "p", "grade": grade}

    def test_answer_regex_all_and_none_fractional_score(self) -> None:
        task = self._task(
            {
                "type": "answer_regex_all",
                "checks": [
                    {"name": "a", "pattern": r"\balpha\b"},
                    {"name": "b", "pattern": "beta"},
                    {"name": "c", "pattern": "gamma"},
                ],
            }
        )
        graded = run_ab.grade_task(task, self.tmp, "alpha and beta")
        self.assertFalse(graded["passed"])
        self.assertAlmostEqual(graded["score"], 2 / 3, places=5)
        self.assertEqual([c["passed"] for c in graded["checks"]], [True, True, False])

        graded_ok = run_ab.grade_task(task, self.tmp, "alpha\nbeta\ngamma")
        self.assertTrue(graded_ok["passed"])
        self.assertEqual(graded_ok["score"], 1.0)

        none_task = self._task(
            {
                "type": "answer_regex_none",
                "checks": [{"name": "no-secret", "pattern": "SECRET"}],
            }
        )
        self.assertTrue(run_ab.grade_task(none_task, self.tmp, "safe")["passed"])
        self.assertFalse(
            run_ab.grade_task(none_task, self.tmp, "contains SECRET")["passed"]
        )

    def test_files_unchanged(self) -> None:
        repo = make_git_repo(self.tmp / "repo")
        task = self._task({"type": "files_unchanged", "paths": ["src.txt"]})
        result = run_ab.grade_task(task, repo, "")
        self.assertTrue(result["passed"])

        (repo / "other.txt").write_text("new", encoding="utf-8")
        self.assertTrue(run_ab.grade_task(task, repo, "")["passed"])

        (repo / "src.txt").write_text("changed\n", encoding="utf-8")
        changed = run_ab.grade_task(task, repo, "")
        self.assertFalse(changed["passed"])
        self.assertEqual(changed["checks"], [{"name": "unchanged:src.txt", "passed": False}])

        whole = run_ab.grade_task(self._task({"type": "files_unchanged"}), repo, "")
        self.assertFalse(whole["passed"])

    def test_command_grade_copies_hidden_files_after_agent(self) -> None:
        repo = make_git_repo(self.tmp / "repo space")
        bench = self.tmp / "bench dir"
        hidden = bench / "hidden" / "check.py"
        hidden.parent.mkdir(parents=True)
        hidden.write_text("hidden-content\n", encoding="utf-8")
        task = self._task(
            {
                "type": "command",
                "hidden_files": [
                    {"src": "hidden/check.py", "dst": "tests/hidden_check.py"}
                ],
                "command": [
                    sys.executable,
                    "-c",
                    (
                        "import pathlib; "
                        "assert pathlib.Path('src.txt').read_text(encoding='utf-8').strip() == 'new'; "
                        "assert pathlib.Path('tests/hidden_check.py').read_text(encoding='utf-8').strip() == 'hidden-content'"
                    ),
                ],
            }
        )
        # Before the "agent" edit, src.txt is old, so the hidden test fails.
        before = run_ab.grade_task(task, repo, "", bench_dir=bench)
        self.assertFalse(before["passed"])
        self.assertEqual(before["checks"][0], {"name": "hidden_files_copied", "passed": True})
        self.assertEqual(before["checks"][1], {"name": "command_exit_0", "passed": False})

        (repo / "src.txt").write_text("new\n", encoding="utf-8")
        after = run_ab.grade_task(task, repo, "", bench_dir=bench)
        self.assertTrue(after["passed"])
        self.assertEqual(after["score"], 1.0)

        # A missing hidden source is reported as a failed check, not a crash.
        missing = run_ab.grade_task(
            self._task(
                {
                    "type": "command",
                    "hidden_files": [{"src": "hidden/missing.rs", "dst": "x.rs"}],
                    "command": [sys.executable, "-c", "pass"],
                }
            ),
            repo,
            "",
            bench_dir=bench,
        )
        self.assertFalse(missing["passed"])

    def test_string_command_is_split_without_shell(self) -> None:
        if os.name == "nt":
            self.assertEqual(
                run_ab._resolve_command('"C:/Program Files/python.exe" -c "print(1)"'),
                ["C:/Program Files/python.exe", "-c", "print(1)"],
            )
        else:
            self.assertEqual(
                run_ab._resolve_command('python -c "print(1)"'),
                ["python", "-c", "print(1)"],
            )

    def test_prepare_clone_strips_leaks_and_applies_setup(self) -> None:
        source = make_git_repo(
            self.tmp / "source with leaks",
            {
                ".kern/config.toml": "leak",
                ".claude/settings.json": "{}",
                ".mcp.json": "{}\n",
                "CLAUDE.md": "leak",
                "benchmarks/ab/tasks.json": "{}",
            },
        )
        clone = self.tmp / "clone with spaces"
        task = {
            "id": "s",
            "prompt": "p",
            "setup": [
                {"write_files": {"setup/new.txt": "hello\n"}},
                {
                    "command": [
                        sys.executable,
                        "-c",
                        "import pathlib; pathlib.Path('setup/cmd.txt').write_text('ok')",
                    ]
                },
            ],
            "grade": {"type": "files_unchanged"},
        }
        run_ab.prepare_clone(source, "HEAD", clone, task, dict(os.environ))
        for rel in (".kern", ".claude", ".mcp.json", "CLAUDE.md", "benchmarks/ab"):
            self.assertFalse(os.path.lexists(clone / rel), rel)
        self.assertEqual((clone / "setup/new.txt").read_text(encoding="utf-8"), "hello\n")
        self.assertEqual((clone / "setup/cmd.txt").read_text(encoding="utf-8"), "ok")
        status = subprocess.run(
            ["git", "status", "--porcelain"],
            cwd=str(clone),
            stdout=subprocess.PIPE,
            text=True,
            check=True,
        )
        self.assertEqual(status.stdout.strip(), "")


class SummaryTests(unittest.TestCase):
    def _record(
        self,
        task: str,
        rep: int,
        arm: str,
        *,
        weighted: float,
        cost: float = 0.01,
        requests: int = 2,
        tool_calls: int = 1,
        duration: int = 1000,
        passed: bool = True,
        status: str = "ok",
    ) -> dict:
        return {
            "task": task,
            "rep": rep,
            "arm": arm,
            "status": status,
            "passed": passed,
            "score": 1.0 if passed else 0.0,
            "weighted_tokens": weighted,
            "total_cost_usd": cost,
            "requests": requests,
            "tool_call_count": tool_calls,
            "duration_ms": duration,
        }

    def test_stats_and_paired_ci(self) -> None:
        records = [
            self._record("a", 1, "off", weighted=100, duration=1000),
            self._record("a", 1, "on", weighted=80, duration=800, passed=True),
            self._record("a", 2, "off", weighted=110, duration=1100, passed=False),
            self._record("a", 2, "on", weighted=90, duration=900, passed=True),
            self._record("a", 3, "off", weighted=120, duration=1200, passed=False),
            self._record("a", 3, "on", weighted=100, duration=1000, passed=True),
            # Task b: noisy/no-change pairs so the CI includes zero.
            self._record("b", 1, "off", weighted=100, duration=1000),
            self._record("b", 1, "on", weighted=90, duration=950),
            self._record("b", 2, "off", weighted=100, duration=1050),
            self._record("b", 2, "on", weighted=110, duration=1050),
            # Unpaired error record must still be counted, never dropped.
            self._record(
                "b",
                3,
                "on",
                weighted=0,
                cost=0.0,
                requests=0,
                tool_calls=0,
                duration=30000,
                passed=False,
                status="timeout",
            ),
        ]
        meta = {
            "model": "m",
            "effort": "low",
            "reps": 2,
            "max_turns": 30,
            "timeout": 300,
            "with_mcp": False,
            "commit": "abc",
            "tasks": ["a", "b"],
            "bootstrap_seed": 1234,
            "bootstrap_resamples": 2000,
        }
        summary = run_ab.summarize(records, meta)
        self.assertEqual(summary["counts"]["total_runs"], 11)
        self.assertEqual(summary["counts"]["by_arm"], {"off": 5, "on": 6})
        self.assertEqual(summary["counts"]["errors"], 1)
        off = summary["by_arm"]["off"]
        self.assertEqual(off["n"], 5)
        self.assertEqual(off["passed"], 3)
        expected_off_tokens = [100, 110, 120, 100, 100]
        mean = sum(expected_off_tokens) / len(expected_off_tokens)
        self.assertAlmostEqual(off["metrics"]["weighted_tokens"]["mean"], round(mean, 6))
        self.assertAlmostEqual(off["metrics"]["weighted_tokens"]["median"], 100.0)
        vals = expected_off_tokens
        sd = (sum((v - mean) ** 2 for v in vals) / (len(vals) - 1)) ** 0.5
        self.assertAlmostEqual(off["metrics"]["weighted_tokens"]["sd"], round(sd, 6))
        self.assertAlmostEqual(off["metrics"]["pass_rate"]["mean"], 0.6)

        task_a = summary["by_task"]["a"]
        self.assertEqual(task_a["off"]["n"], 3)
        self.assertEqual(task_a["on"]["n"], 3)
        self.assertAlmostEqual(
            task_a["off"]["metrics"]["pass_rate"]["mean"], 1 / 3, places=5
        )

        paired_tokens = summary["paired"]["weighted_tokens"]
        self.assertEqual(paired_tokens["n_pairs"], 5)
        self.assertEqual(paired_tokens["mean_off"], 106.0)
        self.assertEqual(paired_tokens["mean_on"], 94.0)
        self.assertEqual(paired_tokens["mean_paired_diff"], -12.0)
        self.assertIsNotNone(paired_tokens["relative_change_pct"])
        self.assertTrue(paired_tokens["ci95_relative_includes_zero"])
        self.assertIn("includes zero", paired_tokens["interpretation"])
        self.assertTrue(summary["ci_includes_zero"])
        self.assertIn("weighted_tokens", " ".join(summary["ci_includes_zero"]))

        # On task a alone the decrease is consistently negative.
        a_only = run_ab.summarize(records[:6], meta)
        a_paired = a_only["paired"]["weighted_tokens"]
        self.assertFalse(a_paired["ci95_relative_includes_zero"])
        self.assertNotIn("weighted_tokens:", " ".join(a_only["ci_includes_zero"]))
        self.assertAlmostEqual(a_paired["relative_change_pct"], -18.181818, places=3)
        self.assertIn("excludes zero", a_paired["interpretation"])

        # Timeout error is a failure and remains in the on-arm statistics.
        self.assertEqual(summary["by_arm"]["on"]["n"], 6)
        self.assertEqual(summary["by_arm"]["on"]["passed"], 5)
        self.assertEqual(summary["by_arm"]["on"]["errors"], 1)


class IntegrationTests(unittest.TestCase):
    def setUp(self) -> None:
        self.root = Path(tempfile.mkdtemp(prefix="ab integration "))
        self.source = make_git_repo(
            self.root / "source repo",
            {
                ".kern/config.toml": "[project]\nname = 'leak'\n",
                ".claude/settings.json": "{}",
                ".mcp.json": "{}\n",
                "CLAUDE.md": "leaked instructions\n",
                "benchmarks/ab/tasks.json": "{}\n",
                "benchmarks/ab/hidden/secret.rs": "secret\n",
            },
        )
        self.kern_dir = self.root / "fake kern bin"
        self.kern, self.kern_log = write_fake_kern(self.kern_dir)
        self.claude_log = self.root / "claude log.jsonl"
        self.out = self.root / "out dir with spaces"
        self.scenario = self.root / "scenario.json"
        self.scenario.write_text(
            json.dumps(
                {
                    "cases": [
                        {
                            "match": "converted into the internal event envelope",
                            "answer": (
                                "The function is normalize_event, defined in "
                                "crates/adapters/kern-adapter-claude-code/src/lib.rs."
                            ),
                            "tool_calls": ["Read", "Grep"],
                            "split": True,
                            "usage": {
                                "input_tokens": 100,
                                "output_tokens": 20,
                                "cache_read_input_tokens": 30,
                                "cache_creation_input_tokens": 10,
                            },
                        },
                        {
                            "match": "cooperative lock",
                            "answer": (
                                "1800 seconds. The lock_ttl_seconds field is set in "
                                "CoordinationSection::default in crates/kern-core/src/config.rs."
                            ),
                            "tool_calls": ["Read"],
                        },
                    ],
                    "default": {"answer": "I do not know."},
                }
            ),
            encoding="utf-8",
        )
        self.env = dict(os.environ)
        self.env.update(
            {
                "FAKE_CLAUDE_SCENARIO": str(self.scenario),
                "FAKE_CLAUDE_LOG": str(self.claude_log),
                "FAKE_KERN_LOG": str(self.kern_log),
                "PYTHONUTF8": "1",
            }
        )

    def tearDown(self) -> None:
        _cleanup(self.root)

    def _args(self, tasks: str, *extra: str) -> list[str]:
        return [
            sys.executable,
            str(RUN_AB),
            "--claude",
            str(FAKE_CLAUDE),
            "--kern",
            str(self.kern),
            "--source",
            str(self.source),
            "--commit",
            "HEAD",
            "--model",
            "fake-model",
            "--effort",
            "low",
            "--reps",
            "1",
            "--tasks",
            tasks,
            "--jobs",
            "2",
            "--max-turns",
            "4",
            "--timeout",
            "20",
            "--out",
            str(self.out),
            *extra,
        ]

    def _run(self, args: list[str], timeout: float = 90) -> subprocess.CompletedProcess:
        result = subprocess.run(
            args,
            env=self.env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=timeout,
        )
        self.assertEqual(
            result.returncode,
            0,
            f"run_ab failed\nstdout:\n{result.stdout}\nstderr:\n{result.stderr}",
        )
        return result

    def test_end_to_end_arms_resume_and_cleanup(self) -> None:
        tasks = "understand-hook-normalization,understand-lock-ttl"
        self._run(self._args(tasks))
        results_path = self.out / "results.jsonl"
        summary_path = self.out / "summary.json"
        records = read_jsonl(results_path)
        self.assertEqual(len(records), 4)
        self.assertEqual(
            sorted((r["task"], r["arm"]) for r in records),
            sorted(
                (task, arm)
                for task in ("understand-hook-normalization", "understand-lock-ttl")
                for arm in ("off", "on")
            ),
        )
        for record in records:
            self.assertEqual(record["status"], "ok", record)
            self.assertTrue(record["passed"], record)
            self.assertEqual(record["score"], 1.0)
            self.assertEqual(record["requests"], 1)
            self.assertEqual(len(record["arm_order"]), 2)
            self.assertEqual(set(record["arm_order"]), {"off", "on"})
            self.assertIsInstance(record["seed"], int)
            self.assertTrue(record["usage_matches_result"])
            self.assertTrue(record["usage_matches_model_usage"])
            self.assertEqual(record["model_usage"]["fake-model"]["output_tokens"], 20)
            self.assertNotIn(".claude", json.dumps(record))
        hook = next(
            r
            for r in records
            if r["task"] == "understand-hook-normalization" and r["arm"] == "on"
        )
        self.assertEqual(hook["tool_calls"], {"Grep": 1, "Read": 1})
        self.assertAlmostEqual(
            hook["weighted_tokens"], 100 + 30 * 0.1 + 10 * 1.25 + 20 * 5
        )

        summary = json.loads(summary_path.read_text(encoding="utf-8"))
        self.assertEqual(summary["counts"]["total_runs"], 4)
        self.assertEqual(summary["counts"]["by_arm"], {"off": 2, "on": 2})
        self.assertEqual(summary["by_arm"]["off"]["n"], 2)
        self.assertEqual(summary["by_arm"]["on"]["passed"], 2)
        self.assertEqual(summary["by_task"]["understand-hook-normalization"]["on"]["n"], 1)
        self.assertEqual(summary["paired"]["weighted_tokens"]["n_pairs"], 2)
        self.assertTrue(summary["paired"]["weighted_tokens"]["ci95_relative_includes_zero"])
        self.assertTrue(summary["ci_includes_zero"])
        self.assertNotIn("source repo", json.dumps(summary))
        self.assertNotIn("fake kern bin", json.dumps(summary))
        self.assertNotIn("out dir with spaces", json.dumps(summary))
        stored = results_path.read_text(encoding="utf-8") + summary_path.read_text(encoding="utf-8")
        self.assertNotIn(str(self.root), stored)
        self.assertNotIn(str(self.source), stored)
        self.assertNotIn(str(self.out), stored)

        claude_logs = read_jsonl(self.claude_log)
        self.assertEqual(len(claude_logs), 4)
        off_logs = [entry for entry in claude_logs if not entry["has_kern_home"]]
        on_logs = [entry for entry in claude_logs if entry["has_kern_home"]]
        self.assertEqual(len(off_logs), 2)
        self.assertEqual(len(on_logs), 2)
        for entry in claude_logs:
            self.assertIn("-p", entry["argv"])
            self.assertIn("--setting-sources", entry["argv"])
            self.assertIn("project,local", entry["argv"])
            self.assertIn("--strict-mcp-config", entry["argv"])
            self.assertEqual("--mcp-config" in entry["argv"], entry["has_kern_home"])
            self.assertNotIn(entry["prompt"], entry["argv"])
            self.assertFalse(entry["bench_ab_exists"])
            self.assertFalse(entry["claude_md_exists"])
        for entry in off_logs:
            self.assertFalse(entry["kern_dir_exists"])
            self.assertFalse(entry["settings_exists"])
            self.assertFalse(entry["mcp_exists"])
            self.assertIsNone(entry["kern_which"])
        for entry in on_logs:
            self.assertTrue(entry["kern_dir_exists"])
            self.assertTrue(entry["settings_exists"])
            self.assertTrue(entry["mcp_exists"])
            self.assertIsNotNone(entry["kern_which"])
            self.assertTrue(
                run_ab._same_dir(str(Path(entry["kern_which"]).parent), str(self.kern_dir))
            )
            hooks = entry["settings"]["hooks"]["PreToolUse"][0]["hooks"][0]["command"]
            self.assertEqual(hooks, "kern hook claude-code")
            self.assertIn("kern", entry["mcp"]["mcpServers"])
            self.assertTrue(entry["kern_home"])

        kern_logs = read_jsonl(self.kern_log)
        self.assertEqual(len(kern_logs), 4)
        self.assertEqual(
            sorted(tuple(log["argv"]) for log in kern_logs),
            sorted(
                [
                    ("init",),
                    ("init",),
                    ("integrate", "claude-code", "--yes"),
                    ("integrate", "claude-code", "--yes"),
                ]
            ),
        )
        for log in kern_logs:
            self.assertTrue(log["kern_home"])
            self.assertTrue(
                run_ab._same_dir(str(Path(log["kern_which"]).parent), str(self.kern_dir))
            )

        # Resume: finished runs are skipped, nothing is re-executed or appended.
        self._run(self._args(tasks))
        self.assertEqual(len(read_jsonl(results_path)), 4)
        self.assertEqual(len(read_jsonl(self.claude_log)), 4)
        self.assertEqual(len(read_jsonl(self.kern_log)), 4)
        summary2 = json.loads(summary_path.read_text(encoding="utf-8"))
        self.assertEqual(summary2["counts"]["total_runs"], 4)
        self.assertTrue(summary2["paired"]["weighted_tokens"]["ci95_relative_includes_zero"])

    def test_timeout_is_recorded_as_failure(self) -> None:
        scenario = self.root / "timeout scenario.json"
        scenario.write_text(
            json.dumps({"default": {"answer": "too late", "sleep": 15}}),
            encoding="utf-8",
        )
        env = dict(self.env)
        env["FAKE_CLAUDE_SCENARIO"] = str(scenario)
        args = self._args("understand-hook-normalization", "--timeout", "0.5")
        result = subprocess.run(
            args,
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=30,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        records = read_jsonl(self.out / "results.jsonl")
        self.assertEqual(len(records), 2)
        for record in records:
            self.assertEqual(record["status"], "timeout")
            self.assertEqual(record["error"], "timeout")
            self.assertFalse(record["passed"])
            self.assertEqual(record["score"], 0.0)
            self.assertGreaterEqual(record["duration_ms"], 300)
        summary = json.loads((self.out / "summary.json").read_text(encoding="utf-8"))
        self.assertEqual(summary["counts"]["total_runs"], 2)
        self.assertEqual(summary["counts"]["errors"], 2)
        self.assertEqual(summary["by_arm"]["off"]["passed"], 0)
        self.assertEqual(summary["by_arm"]["on"]["passed"], 0)

    def test_failed_runs_do_not_make_an_arm_look_cheap(self) -> None:
        def run(arm, rep, status, tokens):
            return {
                "task": "t", "arm": arm, "rep": rep, "status": status,
                "passed": status == "ok", "weighted_tokens": tokens,
            }

        records = [
            run("off", 1, "ok", 100), run("on", 1, "ok", 90),
            run("off", 2, "ok", 100), run("on", 2, "timeout", 0),
        ]
        paired = run_ab.compute_paired(records, 1)
        self.assertEqual(paired["weighted_tokens"]["n_pairs"], 1)
        self.assertEqual(paired["pass_rate"]["n_pairs"], 2)
        stats = run_ab.compute_stats([r for r in records if r["arm"] == "on"])
        self.assertEqual(stats["metrics"]["weighted_tokens"]["mean"], 90)

    def test_dry_run_loads_mcp_unless_disabled(self) -> None:
        dry_out = self.root / "dry out"
        args = self._args("understand-hook-normalization", "--dry-run")
        # Replace --out with dry_out to ensure nothing is created.
        index = args.index("--out")
        args[index + 1] = str(dry_out)
        result = self._run(args)
        self.assertFalse(dry_out.exists())
        out = result.stdout
        self.assertIn("dry-run seed=", out)
        self.assertIn("init", out)
        self.assertIn("integrate", out)
        self.assertIn("claude-code", out)
        self.assertIn("--yes", out)
        self.assertIn("--strict-mcp-config", out)
        self.assertIn("--setting-sources", out)
        self.assertIn("prompt on stdin", out)
        self.assertIn("-p", out)
        self.assertIn("understand-hook-normalization", out)
        self.assertIn("--mcp-config .mcp.json", out)

        no_mcp = self._args(
            "understand-hook-normalization", "--dry-run", "--no-mcp"
        )
        index = no_mcp.index("--out")
        no_mcp[index + 1] = str(dry_out)
        result_mcp = self._run(no_mcp)
        self.assertNotIn("--mcp-config", result_mcp.stdout)
        self.assertFalse(dry_out.exists())

    def test_remove_tree_handles_read_only_git_files(self) -> None:
        repo = self.root / "clone for cleanup"
        subprocess.run(
            ["git", "clone", "-q", str(self.source), str(repo)],
            check=True,
            env=_git_env(),
            timeout=60,
        )
        read_only = repo / ".git" / "objects" / "readonly.bin"
        read_only.write_bytes(b"x")
        os.chmod(read_only, stat.S_IREAD)
        os.chmod(repo / ".git" / "HEAD", stat.S_IREAD)
        run_ab.remove_tree(repo)
        self.assertFalse(repo.exists())


class TaskDefinitionTests(unittest.TestCase):
    def test_tasks_file_has_expected_shape(self) -> None:
        tasks = run_ab.load_tasks(TASKS)
        self.assertEqual(len(tasks), 8)
        ids = [t["id"] for t in tasks]
        self.assertEqual(len(set(ids)), 8)
        understanding = [t for t in tasks if t["grade"]["type"].startswith("answer_")]
        changes = [t for t in tasks if t["grade"]["type"] == "command"]
        self.assertEqual(len(understanding), 5)
        self.assertEqual(len(changes), 3)
        for task in changes:
            for hidden in task["grade"]["hidden_files"]:
                self.assertTrue((HERE / hidden["src"]).is_file(), hidden["src"])
        # Prompts for code changes must not name the answer file path or crate
        # directory that would trivialize locating the change.
        for task in tasks:
            self.assertNotIn("crates/", task["prompt"])
            self.assertNotIn("benchmarks/", task["prompt"])
        self.assertTrue((HERE / "fake_claude.py").is_file())

    def test_tasks_file_option_selects_another_task_file(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "custom_tasks.json"
            path.write_text(
                json.dumps(
                    {
                        "tasks": [
                            {
                                "id": "custom-task",
                                "prompt": "Answer yes.",
                                "grade": {
                                    "type": "answer_regex_all",
                                    "checks": [{"name": "yes", "pattern": "(?i)\\byes\\b"}],
                                },
                            }
                        ]
                    }
                ),
                encoding="utf-8",
            )
            args = run_ab.parse_args(
                ["--kern", "kern", "--model", "m", "--tasks-file", str(path)]
            )
            self.assertEqual(Path(args.tasks_file), path)
            self.assertEqual(
                [t["id"] for t in run_ab.load_tasks(Path(args.tasks_file))],
                ["custom-task"],
            )

        default_args = run_ab.parse_args(["--kern", "kern", "--model", "m"])
        self.assertEqual(Path(default_args.tasks_file), TASKS)


if __name__ == "__main__":
    unittest.main(verbosity=2)
