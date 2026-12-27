#!/usr/bin/env python3
"""Honest A/B benchmark harness for Kern using Claude Code headless mode.

Standard library only (Python 3.11+).  Every run clones the source repository
at a fixed commit into a fresh temporary directory, removes files that could
leak prior Kern state (`.kern`, `.claude`, `.mcp.json`, `CLAUDE.md`) plus this
benchmark directory, commits that clean state, and then runs Claude Code in
one of two arms:

* ``off`` - no Kern initialised; the Kern binary directory is removed from PATH.
* ``on``  - ``kern init`` and ``kern integrate claude-code --yes`` are run with
  an isolated ``KERN_HOME`` and the Kern binary directory prepended to PATH.

The prompt is sent on stdin.  Grading is deterministic (regexes, hidden tests,
or unchanged-file checks), never model-based.

See README.md in this directory for the task schema and result format.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import json
import math
import os
import random
import re
import secrets
import shlex
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import threading
import time
from collections import Counter
from pathlib import Path
from typing import Any

SCRIPT_DIR = Path(__file__).resolve().parent
BENCH_DIR_NAME = "benchmarks/ab"
DEFAULT_TASKS = SCRIPT_DIR / "tasks.json"
DEFAULT_SOURCE = SCRIPT_DIR.parents[1]
DEFAULT_OUT = SCRIPT_DIR / "results"

ARMS = ("off", "on")
BOOTSTRAP_RESAMPLES = 2000

WEIGHT_INPUT = 1.0
WEIGHT_CACHE_CREATION = 1.25
WEIGHT_CACHE_READ = 0.1
WEIGHT_OUTPUT = 5.0


class StepError(RuntimeError):
    """A harness step failed before a run could be measured."""

    def __init__(self, code: str, detail: str = "") -> None:
        super().__init__(detail or code)
        self.code = code
        self.detail = detail


def remove_tree(path: Path) -> None:
    """Remove a file/directory tree, coping with read-only `.git` files."""
    try:
        if not os.path.lexists(path):
            return
    except OSError:
        return
    if not os.path.isdir(path) or os.path.islink(path):
        try:
            os.chmod(path, stat.S_IWRITE | stat.S_IREAD)
        except OSError:
            pass
        try:
            os.unlink(path)
        except OSError:
            pass
        return

    def _retry(func: Any, target: str, _exc: Any = None) -> None:
        try:
            os.chmod(target, stat.S_IWRITE | stat.S_IREAD)
        except OSError:
            pass
        try:
            func(target)
        except OSError:
            pass

    if sys.version_info >= (3, 12):
        try:
            shutil.rmtree(path, onexc=_retry)
        except TypeError:  # pragma: no cover - older 3.12 implementations
            shutil.rmtree(path, onerror=lambda f, p, e: _retry(f, p, e))
        except OSError:
            pass
    else:  # pragma: no cover
        shutil.rmtree(path, onerror=lambda f, p, e: _retry(f, p, e))
    # A second pass handles files/directories that became writable only during
    # the first pass (common with nested read-only git object directories).
    if os.path.exists(path):
        try:
            shutil.rmtree(path, ignore_errors=True)
        except OSError:
            pass


def _as_int(value: Any, default: int = 0) -> int:
    if isinstance(value, bool):
        return int(value)
    if isinstance(value, (int, float)) and not isinstance(value, bool):
        if isinstance(value, float) and (math.isnan(value) or math.isinf(value)):
            return default
        return int(value)
    return default


def _as_float(value: Any, default: float = 0.0) -> float:
    if isinstance(value, bool):
        return float(value)
    if isinstance(value, (int, float)):
        v = float(value)
        if math.isnan(v) or math.isinf(v):
            return default
        return v
    return default


def normalize_usage(raw: Any) -> dict[str, int]:
    """Normalize Claude usage payloads to snake_case token counts."""
    if not isinstance(raw, dict):
        return {
            "input_tokens": 0,
            "output_tokens": 0,
            "cache_read_input_tokens": 0,
            "cache_creation_input_tokens": 0,
        }

    def pick(*names: str) -> int:
        for name in names:
            if name in raw:
                return max(0, _as_int(raw[name]))
        return 0

    return {
        "input_tokens": pick("input_tokens", "inputTokens"),
        "output_tokens": pick("output_tokens", "outputTokens"),
        "cache_read_input_tokens": pick(
            "cache_read_input_tokens", "cacheReadInputTokens", "cache_read_tokens"
        ),
        "cache_creation_input_tokens": pick(
            "cache_creation_input_tokens",
            "cacheCreationInputTokens",
            "cache_creation_tokens",
        ),
    }


def normalize_model_usage(raw: Any) -> dict[str, dict[str, Any]]:
    if not isinstance(raw, dict):
        return {}
    out: dict[str, dict[str, Any]] = {}
    for model, entry in raw.items():
        if not isinstance(entry, dict):
            continue
        usage = normalize_usage(entry)
        cost = None
        for key in ("costUSD", "cost_usd", "cost"):
            if key in entry:
                cost = _as_float(entry[key], 0.0)
                break
        usage["cost_usd"] = cost
        out[str(model)] = usage
    return out


def usage_weighted(usage: dict[str, int]) -> float:
    return (
        WEIGHT_INPUT * usage.get("input_tokens", 0)
        + WEIGHT_CACHE_CREATION * usage.get("cache_creation_input_tokens", 0)
        + WEIGHT_CACHE_READ * usage.get("cache_read_input_tokens", 0)
        + WEIGHT_OUTPUT * usage.get("output_tokens", 0)
    )


def parse_claude_stream(stream_text: str, elapsed_ms: int | None = None) -> dict[str, Any]:
    """Parse Claude Code `stream-json` lines.

    Assistant messages are deduplicated by `message.id`: each unique message
    counts once as a request, and its usage is taken once (the maximum of any
    repeated split events for that id).  Tool calls are deduplicated by their
    `tool_use` id when present.  Malformed / non-JSON lines are ignored.
    """
    messages: dict[str, dict[str, Any]] = {}
    message_order: list[str] = []
    anon_counter = 0
    seen_tool_ids: set[str] = set()
    seen_anon_tools: set[str] = set()
    tool_calls: Counter[str] = Counter()
    assistant_text: list[str] = []
    result_event: dict[str, Any] | None = None
    bad_lines = 0

    for line in stream_text.splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            event = json.loads(line)
        except (json.JSONDecodeError, ValueError):
            bad_lines += 1
            continue
        if not isinstance(event, dict):
            bad_lines += 1
            continue
        etype = event.get("type")
        if etype == "assistant":
            msg = event.get("message")
            if not isinstance(msg, dict):
                msg = event
            msg_id_raw = msg.get("id") or event.get("message_id")
            if isinstance(msg_id_raw, str) and msg_id_raw:
                msg_id = msg_id_raw
            else:
                msg_id = f"__anon_{anon_counter}"
                anon_counter += 1
            if msg_id not in messages:
                messages[msg_id] = {
                    "usage": normalize_usage(msg.get("usage")),
                    "has_usage": isinstance(msg.get("usage"), dict),
                }
                message_order.append(msg_id)
            else:
                # Split/duplicated assistant event for the same message id:
                # keep the largest usage count per field rather than summing
                # the same API response more than once.
                existing = messages[msg_id]["usage"]
                incoming = normalize_usage(msg.get("usage"))
                if isinstance(msg.get("usage"), dict):
                    messages[msg_id]["has_usage"] = True
                    for key, value in incoming.items():
                        existing[key] = max(existing[key], value)

            content = msg.get("content")
            if isinstance(content, list):
                for block_index, block in enumerate(content):
                    if not isinstance(block, dict):
                        continue
                    if block.get("type") == "text":
                        text = block.get("text")
                        if isinstance(text, str) and text:
                            assistant_text.append(text)
                    elif block.get("type") == "tool_use":
                        name = block.get("name")
                        if not isinstance(name, str) or not name:
                            name = "unknown"
                        tool_id = block.get("id")
                        if isinstance(tool_id, str) and tool_id:
                            if tool_id in seen_tool_ids:
                                continue
                            seen_tool_ids.add(tool_id)
                        else:
                            key = f"{msg_id}:{block_index}:{name}"
                            if key in seen_anon_tools:
                                continue
                            seen_anon_tools.add(key)
                        tool_calls[name] += 1
        elif etype == "result":
            result_event = event

    stream_usage = {
        "input_tokens": 0,
        "output_tokens": 0,
        "cache_read_input_tokens": 0,
        "cache_creation_input_tokens": 0,
    }
    for msg_id in message_order:
        for key, value in messages[msg_id]["usage"].items():
            stream_usage[key] += value

    result_usage: dict[str, int] | None = None
    model_usage: dict[str, dict[str, Any]] | None = None
    final_answer = ""
    total_cost_usd = 0.0
    duration_ms = _as_int(elapsed_ms, 0) if elapsed_ms is not None else 0
    num_turns: int | None = None
    is_error = False
    result_present = result_event is not None

    if result_event is not None:
        if "usage" in result_event and isinstance(result_event.get("usage"), dict):
            result_usage = normalize_usage(result_event.get("usage"))
        if "modelUsage" in result_event and isinstance(
            result_event.get("modelUsage"), dict
        ):
            model_usage = normalize_model_usage(result_event.get("modelUsage"))
        if isinstance(result_event.get("result"), str):
            final_answer = result_event["result"]
        total_cost_usd = _as_float(result_event.get("total_cost_usd"), 0.0)
        if "duration_ms" in result_event:
            duration_ms = max(0, _as_int(result_event.get("duration_ms"), 0))
        if "num_turns" in result_event:
            num_turns = max(0, _as_int(result_event.get("num_turns"), 0))
        is_error = bool(result_event.get("is_error"))
        subtype = result_event.get("subtype")
        if isinstance(subtype, str) and subtype.startswith("error") and not is_error:
            # Claude marks error results with is_error, but treat error subtypes
            # defensively too.
            is_error = True

    if not final_answer and assistant_text:
        final_answer = "\n".join(assistant_text)

    result_vs_stream: bool | None = None
    if result_usage is not None:
        result_vs_stream = all(
            stream_usage[k] == result_usage.get(k, 0) for k in stream_usage
        )

    model_total: dict[str, int] | None = None
    model_vs_stream: bool | None = None
    if model_usage is not None:
        model_total = {
            "input_tokens": 0,
            "output_tokens": 0,
            "cache_read_input_tokens": 0,
            "cache_creation_input_tokens": 0,
        }
        for entry in model_usage.values():
            for key in model_total:
                model_total[key] += entry.get(key, 0)
        model_vs_stream = all(
            stream_usage[k] == model_total.get(k, 0) for k in stream_usage
        )

    # Streamed messages carry partial output counts, so the harness's own final
    # totals win: per-model usage (includes side calls), then the result usage.
    if model_total and any(model_total.values()):
        primary_usage, usage_source = dict(model_total), "model_usage"
    elif result_usage and any(result_usage.values()):
        primary_usage, usage_source = dict(result_usage), "result"
    else:
        primary_usage, usage_source = dict(stream_usage), "stream"

    tool_call_count = int(sum(tool_calls.values()))
    return {
        "requests": len(message_order),
        "tool_calls": dict(sorted(tool_calls.items())),
        "tool_call_count": tool_call_count,
        "input_tokens": primary_usage["input_tokens"],
        "output_tokens": primary_usage["output_tokens"],
        "cache_read_tokens": primary_usage["cache_read_input_tokens"],
        "cache_creation_tokens": primary_usage["cache_creation_input_tokens"],
        "weighted_tokens": usage_weighted(primary_usage),
        "usage_source": usage_source,
        "stream_usage": stream_usage,
        "result_usage": result_usage,
        "model_usage": model_usage,
        "model_usage_total": model_total,
        "usage_matches_result": result_vs_stream,
        "usage_matches_model_usage": model_vs_stream,
        "total_cost_usd": total_cost_usd,
        "duration_ms": duration_ms,
        "num_turns": num_turns,
        "final_answer": final_answer,
        "is_error": is_error,
        "result_present": result_present,
        "bad_stream_lines": bad_lines,
    }


def _env_key(env: dict[str, str], name: str) -> str | None:
    upper = name.upper()
    for key in env:
        if key.upper() == upper:
            return key
    return None


def get_env(env: dict[str, str], name: str, default: str | None = None) -> str | None:
    key = _env_key(env, name)
    if key is None:
        return default
    return env[key]


def set_env(env: dict[str, str], name: str, value: str) -> None:
    key = _env_key(env, name)
    if key is not None and key != name:
        # Avoid duplicate case-variant keys on Windows.
        del env[key]
    env[name] = value


def pop_env(env: dict[str, str], name: str) -> None:
    upper = name.upper()
    for key in [k for k in env if k.upper() == upper]:
        del env[key]


def path_entries(env: dict[str, str]) -> list[str]:
    raw = get_env(env, "PATH", "") or ""
    return [part for part in raw.split(os.pathsep) if part]


def set_path_entries(env: dict[str, str], entries: list[str]) -> None:
    set_env(env, "PATH", os.pathsep.join(entries))


def _same_dir(a: str, b: str) -> bool:
    try:
        na = os.path.normcase(os.path.abspath(a))
        nb = os.path.normcase(os.path.abspath(b))
    except OSError:
        return False
    return na == nb


def _dir_has_kern(entry: str) -> bool:
    """Whether a PATH directory exposes a `kern` executable."""
    try:
        base = Path(entry)
    except (TypeError, ValueError):
        return False
    for name in ("kern", "kern.exe", "kern.cmd", "kern.bat", "kern.com"):
        try:
            if (base / name).is_file():
                return True
        except OSError:
            continue
    return False


def strip_kern_paths(entries: list[str]) -> list[str]:
    """Drop PATH entries that expose any Kern executable (both arms start clean)."""
    return [entry for entry in entries if not _dir_has_kern(entry)]


def _kill_process_tree(proc: subprocess.Popen[bytes]) -> None:
    if proc.poll() is not None:
        return
    if os.name == "nt":
        try:
            subprocess.run(
                ["taskkill", "/F", "/T", "/PID", str(proc.pid)],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                timeout=15,
                check=False,
            )
        except Exception:
            pass
        try:
            proc.kill()
        except Exception:
            pass
    else:
        try:
            os.killpg(os.getpgid(proc.pid), signal.SIGKILL)
        except Exception:
            try:
                proc.kill()
            except Exception:
                pass


def run_process(
    cmd: list[str],
    cwd: Path | None,
    env: dict[str, str] | None,
    *,
    input_bytes: bytes | None = None,
    timeout: float | None = None,
) -> tuple[int | None, bytes, bytes, bool]:
    """Run a process with a hard timeout; kills the whole process tree."""
    kwargs: dict[str, Any] = {
        "cwd": str(cwd) if cwd is not None else None,
        "env": env,
        "stdin": subprocess.PIPE if input_bytes is not None else subprocess.DEVNULL,
        "stdout": subprocess.PIPE,
        "stderr": subprocess.PIPE,
    }
    if os.name == "nt":
        kwargs["creationflags"] = getattr(
            subprocess, "CREATE_NEW_PROCESS_GROUP", 0
        )
    else:
        kwargs["start_new_session"] = True
    proc = subprocess.Popen(cmd, **kwargs)
    timed_out = False
    try:
        out, err = proc.communicate(input=input_bytes, timeout=timeout)
    except subprocess.TimeoutExpired:
        timed_out = True
        _kill_process_tree(proc)
        try:
            out, err = proc.communicate(timeout=10)
        except Exception:
            try:
                proc.kill()
            except Exception:
                pass
            try:
                out, err = proc.communicate(timeout=5)
            except Exception:
                out, err = b"", b""
    return proc.returncode, out or b"", err or b"", timed_out


def load_tasks(path: Path = DEFAULT_TASKS) -> list[dict[str, Any]]:
    data = json.loads(path.read_text(encoding="utf-8"))
    tasks = data["tasks"] if isinstance(data, dict) else data
    if not isinstance(tasks, list):
        raise ValueError("tasks.json must contain a list of tasks")
    seen: set[str] = set()
    for task in tasks:
        if not isinstance(task, dict):
            raise ValueError("each task must be an object")
        task_id = task.get("id")
        if not isinstance(task_id, str) or not task_id:
            raise ValueError("task id must be a non-empty string")
        if task_id in seen:
            raise ValueError(f"duplicate task id `{task_id}`")
        seen.add(task_id)
        if not isinstance(task.get("prompt"), str) or not task["prompt"].strip():
            raise ValueError(f"task `{task_id}` needs a prompt")
        grade = task.get("grade")
        if not isinstance(grade, dict):
            raise ValueError(f"task `{task_id}` needs a grade object")
        _validate_grade(task_id, grade)
    return tasks


def _compile_regex(task_id: str, pattern: Any) -> re.Pattern[str]:
    if not isinstance(pattern, str) or not pattern:
        raise ValueError(f"task `{task_id}` has an invalid regex pattern")
    try:
        return re.compile(pattern, re.MULTILINE)
    except re.error as err:
        raise ValueError(f"task `{task_id}` regex `{pattern}` is invalid: {err}") from err


def _grade_checks(task_id: str, grade: dict[str, Any], key: str) -> list[tuple[str, re.Pattern[str]]]:
    raw = grade.get(key)
    if not isinstance(raw, list) or not raw:
        raise ValueError(f"task `{task_id}` grade `{grade.get('type')}` needs `{key}`")
    checks: list[tuple[str, re.Pattern[str]]] = []
    for index, item in enumerate(raw):
        if isinstance(item, str):
            checks.append((f"{key}[{index}]", _compile_regex(task_id, item)))
        elif isinstance(item, dict) and isinstance(item.get("pattern"), str):
            name = item.get("name") if isinstance(item.get("name"), str) else f"{key}[{index}]"
            checks.append((name, _compile_regex(task_id, item["pattern"])))
        else:
            raise ValueError(f"task `{task_id}` grade `{key}[{index}]` is invalid")
    return checks


def _validate_grade(task_id: str, grade: dict[str, Any]) -> None:
    gtype = grade.get("type")
    if gtype in ("answer_regex_all", "answer_regex_none"):
        _grade_checks(task_id, grade, "checks")
    elif gtype == "command":
        if "command" not in grade:
            raise ValueError(f"task `{task_id}` command grade needs `command`")
        if not isinstance(grade.get("command"), (str, list)):
            raise ValueError(f"task `{task_id}` command must be a string or list")
        hidden = grade.get("hidden_files", [])
        if not isinstance(hidden, list):
            raise ValueError(f"task `{task_id}` hidden_files must be a list")
        for item in hidden:
            if (
                not isinstance(item, dict)
                or not isinstance(item.get("src"), str)
                or not isinstance(item.get("dst"), str)
            ):
                raise ValueError(f"task `{task_id}` hidden_files entries need src and dst")
    elif gtype == "files_unchanged":
        paths = grade.get("paths", [])
        if paths is not None and not isinstance(paths, list):
            raise ValueError(f"task `{task_id}` files_unchanged paths must be a list")
    else:
        raise ValueError(f"task `{task_id}` has unknown grade type `{gtype}`")


def _resolve_command(command: str | list[str]) -> list[str]:
    if isinstance(command, list):
        return [str(part) for part in command]
    if os.name == "nt":
        tokens = shlex.split(command, posix=False)
        cleaned: list[str] = []
        for token in tokens:
            if (
                len(token) >= 2
                and token[0] == token[-1]
                and token[0] in ("'", '"')
            ):
                token = token[1:-1]
            cleaned.append(token)
        return cleaned
    return shlex.split(command)


def _run_grade_command(
    command: str | list[str],
    clone_dir: Path,
    env: dict[str, str],
    timeout: float,
) -> int | None:
    cmd = _resolve_command(command)
    rc, _out, _err, timed_out = run_process(
        cmd, clone_dir, env, timeout=timeout
    )
    if timed_out:
        return None
    return rc


def grade_task(
    task: dict[str, Any],
    clone_dir: Path,
    final_answer: str,
    *,
    bench_dir: Path = SCRIPT_DIR,
    grade_target_dir: Path | None = None,
    grade_timeout: float = 600.0,
    base_env: dict[str, str] | None = None,
) -> dict[str, Any]:
    """Deterministically grade one finished run. Returns checks and score."""
    grade = task["grade"]
    gtype = grade["type"]
    checks: list[dict[str, Any]] = []

    if gtype in ("answer_regex_all", "answer_regex_none"):
        key = "checks"
        compiled = _grade_checks(task["id"], grade, key)
        answer = final_answer or ""
        for name, regex in compiled:
            found = regex.search(answer) is not None
            ok = found if gtype == "answer_regex_all" else not found
            checks.append({"name": name, "passed": bool(ok)})

    elif gtype == "files_unchanged":
        paths = grade.get("paths") or []
        git_env = dict(base_env or os.environ)
        git_env["GIT_TERMINAL_PROMPT"] = "0"

        def changed(rel: str | None) -> bool:
            cmd = ["git", "-C", str(clone_dir), "status", "--porcelain"]
            if rel is not None:
                cmd += ["--", rel]
            rc, out, _err, timed_out = run_process(cmd, None, git_env, timeout=60)
            if timed_out or rc != 0:
                return True
            return bool(out.strip())

        if paths:
            for rel in paths:
                ok = not changed(str(rel))
                checks.append({"name": f"unchanged:{rel}", "passed": bool(ok)})
        else:
            ok = not changed(None)
            checks.append({"name": "unchanged:all", "passed": bool(ok)})

    elif gtype == "command":
        hidden_files = grade.get("hidden_files") or []
        try:
            for item in hidden_files:
                src = bench_dir / item["src"]
                if not src.is_file():
                    raise FileNotFoundError(str(src))
                dst = clone_dir / item["dst"]
                dst.parent.mkdir(parents=True, exist_ok=True)
                if dst.exists():
                    try:
                        os.chmod(dst, stat.S_IWRITE | stat.S_IREAD)
                    except OSError:
                        pass
                    if dst.is_dir():
                        remove_tree(dst)
                    else:
                        dst.unlink(missing_ok=True)
                shutil.copyfile(src, dst)
        except OSError:
            checks.append({"name": "hidden_files_copied", "passed": False})
        else:
            checks.append({"name": "hidden_files_copied", "passed": True})
            cmd_env = dict(base_env or os.environ)
            pop_env(cmd_env, "KERN_HOME")
            if grade_target_dir is not None:
                grade_target_dir.mkdir(parents=True, exist_ok=True)
                set_env(cmd_env, "CARGO_TARGET_DIR", str(grade_target_dir))
            timeout = _as_float(grade.get("timeout"), grade_timeout) or grade_timeout
            command = grade["command"]
            rc = _run_grade_command(command, clone_dir, cmd_env, timeout)
            checks.append({"name": "command_exit_0", "passed": rc == 0})
    else:  # pragma: no cover - validated in load_tasks
        raise ValueError(f"unknown grade type `{gtype}`")

    passed_checks = sum(1 for c in checks if c["passed"])
    total = len(checks)
    score = (passed_checks / total) if total else 0.0
    passed = bool(total > 0 and passed_checks == total)
    return {
        "passed": passed,
        "score": round(score, 6),
        "checks": checks,
    }


def _write_setup_files(clone_dir: Path, mapping: Any) -> None:
    if not isinstance(mapping, dict):
        raise StepError("setup_failed", "write_files must be an object")
    for rel, content in mapping.items():
        target = clone_dir / str(rel)
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(str(content), encoding="utf-8")


def apply_setup(task: dict[str, Any], clone_dir: Path, env: dict[str, str]) -> None:
    setup = task.get("setup") or []
    if not isinstance(setup, list):
        raise StepError("setup_failed", "setup must be a list")
    for step in setup:
        if isinstance(step, str):
            cmd: str | list[str] = step
            step_timeout = 120.0
        elif isinstance(step, dict):
            if "write_files" in step:
                _write_setup_files(clone_dir, step["write_files"])
            if "command" not in step:
                continue
            cmd = step["command"]
            step_timeout = _as_float(step.get("timeout"), 120.0) or 120.0
        else:
            raise StepError("setup_failed", "invalid setup step")
        argv = _resolve_command(cmd)
        rc, _out, _err, timed_out = run_process(
            argv, clone_dir, env, timeout=step_timeout
        )
        if timed_out or rc != 0:
            raise StepError("setup_failed", "setup command failed")


def _git(clone_or_source: Path, args: list[str], env: dict[str, str], timeout: float = 120.0) -> tuple[int, bytes, bytes, bool]:
    return run_process(["git", "-C", str(clone_or_source), *args], None, env, timeout=timeout)


def prepare_clone(
    source: Path,
    commit: str,
    clone_dir: Path,
    task: dict[str, Any],
    base_env: dict[str, str],
) -> None:
    git_env = dict(base_env)
    pop_env(git_env, "KERN_HOME")
    git_env["GIT_TERMINAL_PROMPT"] = "0"
    rc, out, err, timed_out = run_process(
        [
            "git",
            "clone",
            "--quiet",
            "--no-hardlinks",
            "--no-checkout",
            "--config",
            "core.autocrlf=false",
            "--",
            str(source),
            str(clone_dir),
        ],
        None,
        git_env,
        timeout=120,
    )
    if timed_out or rc != 0:
        raise StepError("clone_failed", (err or out).decode("utf-8", "replace"))
    rc, _out, _err, timed_out = _git(
        clone_dir, ["checkout", "--quiet", "--detach", commit], git_env
    )
    if timed_out or rc != 0:
        raise StepError("checkout_failed")

    # Both arms start equal: strip any project-installed Kern state and this
    # benchmark directory (which contains expected answers and hidden tests).
    for rel in (".kern", ".claude", "benchmarks/ab"):
        remove_tree(clone_dir / rel)
    for rel in (".mcp.json", "CLAUDE.md"):
        target = clone_dir / rel
        if os.path.lexists(target):
            try:
                os.chmod(target, stat.S_IWRITE | stat.S_IREAD)
            except OSError:
                pass
            if target.is_dir():
                remove_tree(target)
            else:
                target.unlink(missing_ok=True)

    apply_setup(task, clone_dir, git_env)

    rc, out, err, timed_out = _git(clone_dir, ["add", "-A"], git_env)
    if timed_out or rc != 0:
        raise StepError("prepare_failed", (err or out).decode("utf-8", "replace"))
    rc, out, err, timed_out = _git(
        clone_dir,
        [
            "-c",
            "user.name=Kern Benchmark",
            "-c",
            "user.email=benchmark@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "benchmark: clean workspace",
        ],
        git_env,
    )
    if timed_out or rc != 0:
        raise StepError("prepare_failed", (err or out).decode("utf-8", "replace"))


def claude_command(
    claude: str,
    *,
    model: str,
    effort: str,
    max_turns: int,
    arm: str,
    with_mcp: bool,
) -> list[str]:
    if claude.lower().endswith(".py") and Path(claude).exists():
        cmd = [sys.executable, str(Path(claude).resolve())]
    elif Path(claude).is_file():
        cmd = [str(Path(claude).resolve())]
    else:
        found = shutil.which(claude)
        cmd = [found] if found else [claude]
    cmd += [
        "-p",
        "--model",
        model,
        "--effort",
        effort,
        "--output-format",
        "stream-json",
        "--verbose",
        "--max-turns",
        str(max_turns),
        "--setting-sources",
        "project,local",
        "--strict-mcp-config",
    ]
    if with_mcp and arm == "on":
        cmd += ["--mcp-config", ".mcp.json"]
    cmd += ["--dangerously-skip-permissions"]
    return cmd


def _run_kern(kern: str, args: list[str], cwd: Path, env: dict[str, str]) -> None:
    rc, out, err, timed_out = run_process(
        [kern, *args], cwd, env, timeout=180
    )
    if timed_out or rc != 0:
        raise StepError(
            "kern_setup_failed",
            f"kern {' '.join(args)} failed: {(err or out).decode('utf-8', 'replace')[:500]}",
        )


def execute_run(
    spec: dict[str, Any],
    task: dict[str, Any],
    args: argparse.Namespace,
    *,
    kern_path: str,
    bench_dir: Path,
    work_root: Path,
    cargo_target_dir: Path,
    base_env: dict[str, str],
) -> dict[str, Any]:
    """Execute one (task, rep, arm) run and return a result record."""
    arm = spec["arm"]
    task_id = task["id"]
    rep = spec["rep"]
    seed = spec["seed"]
    arm_order = list(spec["arm_order"])
    record: dict[str, Any] = {
        "task": task_id,
        "rep": rep,
        "arm": arm,
        "seed": seed,
        "arm_order": arm_order,
        "status": "error",
        "error": None,
        "passed": False,
        "score": 0.0,
        "checks": [],
        "final_answer": "",
        "tool_calls": {},
        "tool_call_count": 0,
        "requests": 0,
        "input_tokens": 0,
        "output_tokens": 0,
        "cache_read_tokens": 0,
        "cache_creation_tokens": 0,
        "weighted_tokens": 0.0,
        "usage_source": "stream",
        "stream_usage": normalize_usage(None),
        "result_usage": None,
        "model_usage": None,
        "model_usage_total": None,
        "usage_matches_result": None,
        "usage_matches_model_usage": None,
        "total_cost_usd": 0.0,
        "duration_ms": 0,
        "duration_s": 0.0,
        "num_turns": None,
        "is_error": False,
        "result_present": False,
        "bad_stream_lines": 0,
    }

    run_dir = Path(tempfile.mkdtemp(prefix="run-", dir=str(work_root)))
    clone_dir = run_dir / "repo"
    kern_home = run_dir / "kern-home"
    try:
        prepare_clone(Path(args.source), args.commit, clone_dir, task, base_env)

        env = dict(base_env)
        pop_env(env, "KERN_HOME")
        kern_dir = str(Path(kern_path).resolve().parent)
        entries = [
            e
            for e in strip_kern_paths(path_entries(env))
            if not _same_dir(e, kern_dir)
        ]
        if arm == "on":
            set_env(env, "KERN_HOME", str(kern_home))
            entries.insert(0, kern_dir)
            set_path_entries(env, entries)
            _run_kern(kern_path, ["init"], clone_dir, env)
            _run_kern(kern_path, ["integrate", "claude-code", "--yes"], clone_dir, env)
        else:
            set_path_entries(env, entries)

        cmd = claude_command(
            args.claude,
            model=args.model,
            effort=args.effort,
            max_turns=args.max_turns,
            arm=arm,
            with_mcp=args.with_mcp,
        )
        start = time.monotonic()
        rc, out_bytes, _err_bytes, timed_out = run_process(
            cmd,
            clone_dir,
            env,
            input_bytes=task["prompt"].encode("utf-8"),
            timeout=float(args.timeout),
        )
        elapsed_ms = int(round((time.monotonic() - start) * 1000))
        stream_text = out_bytes.decode("utf-8", errors="replace")
        parsed = parse_claude_stream(stream_text, elapsed_ms=elapsed_ms)

        record.update(
            {
                "final_answer": parsed["final_answer"],
                "tool_calls": parsed["tool_calls"],
                "tool_call_count": parsed["tool_call_count"],
                "requests": parsed["requests"],
                "input_tokens": parsed["input_tokens"],
                "output_tokens": parsed["output_tokens"],
                "cache_read_tokens": parsed["cache_read_tokens"],
                "cache_creation_tokens": parsed["cache_creation_tokens"],
                "weighted_tokens": parsed["weighted_tokens"],
                "usage_source": parsed["usage_source"],
                "stream_usage": parsed["stream_usage"],
                "result_usage": parsed["result_usage"],
                "model_usage": parsed["model_usage"],
                "model_usage_total": parsed["model_usage_total"],
                "usage_matches_result": parsed["usage_matches_result"],
                "usage_matches_model_usage": parsed["usage_matches_model_usage"],
                "total_cost_usd": parsed["total_cost_usd"],
                "duration_ms": parsed["duration_ms"],
                "duration_s": round(parsed["duration_ms"] / 1000.0, 3),
                "num_turns": parsed["num_turns"],
                "is_error": parsed["is_error"],
                "result_present": parsed["result_present"],
                "bad_stream_lines": parsed["bad_stream_lines"],
            }
        )

        if timed_out:
            record["status"] = "timeout"
            record["error"] = "timeout"
            return record
        if rc != 0:
            record["status"] = "error"
            record["error"] = f"exit_code_{rc}"
            return record
        if not parsed["result_present"]:
            record["status"] = "error"
            record["error"] = "no_result"
            return record
        if parsed["is_error"]:
            record["status"] = "error"
            record["error"] = "model_error"
            return record

        graded = grade_task(
            task,
            clone_dir,
            parsed["final_answer"],
            bench_dir=bench_dir,
            grade_target_dir=cargo_target_dir,
            base_env=base_env,
        )
        record["status"] = "ok"
        record["error"] = None
        record["passed"] = graded["passed"]
        record["score"] = graded["score"]
        record["checks"] = graded["checks"]
        return record
    except StepError as err:
        record["status"] = "error"
        record["error"] = err.code
        return record
    except Exception:
        record["status"] = "error"
        record["error"] = "harness_error"
        return record
    finally:
        remove_tree(run_dir)


def _round(value: float | None, digits: int = 6) -> float | None:
    if value is None:
        return None
    if math.isnan(value) or math.isinf(value):
        return None
    return round(float(value), digits)


def _mean(values: list[float]) -> float | None:
    return (sum(values) / len(values)) if values else None


def _median(values: list[float]) -> float | None:
    if not values:
        return None
    ordered = sorted(values)
    n = len(ordered)
    mid = n // 2
    if n % 2:
        return ordered[mid]
    return (ordered[mid - 1] + ordered[mid]) / 2.0


def _sd(values: list[float]) -> float | None:
    if len(values) < 2:
        return 0.0 if values else None
    mean = sum(values) / len(values)
    variance = sum((v - mean) ** 2 for v in values) / (len(values) - 1)
    return math.sqrt(variance)


def _metric_values(record: dict[str, Any]) -> dict[str, float]:
    passed = 1.0 if record.get("passed") else 0.0
    return {
        "weighted_tokens": _as_float(record.get("weighted_tokens"), 0.0),
        "cost_usd": _as_float(record.get("total_cost_usd"), 0.0),
        "requests": float(_as_int(record.get("requests"), 0)),
        "tool_calls": float(_as_int(record.get("tool_call_count"), 0)),
        "duration_ms": float(_as_int(record.get("duration_ms"), 0)),
        "pass_rate": passed,
        "score": _as_float(record.get("score"), 0.0),
    }


def compute_stats(records: list[dict[str, Any]]) -> dict[str, Any]:
    metric_names = [
        "weighted_tokens",
        "cost_usd",
        "requests",
        "tool_calls",
        "duration_ms",
        "pass_rate",
        "score",
    ]
    columns: dict[str, list[float]] = {name: [] for name in metric_names}
    for rec in records:
        values = _metric_values(rec)
        for name in metric_names:
            if rec.get("status") == "ok" or name in ("pass_rate", "score"):
                columns[name].append(values[name])
    metrics: dict[str, dict[str, Any]] = {}
    for name in metric_names:
        vals = columns[name]
        metrics[name] = {
            "mean": _round(_mean(vals)),
            "median": _round(_median(vals)),
            "sd": _round(_sd(vals)),
        }
    return {
        "n": len(records),
        "passed": sum(1 for r in records if r.get("passed")),
        "errors": sum(1 for r in records if r.get("status") != "ok"),
        "metrics": metrics,
    }


def _percentile(sorted_values: list[float], q: float) -> float:
    if not sorted_values:
        raise ValueError("empty values")
    if len(sorted_values) == 1:
        return sorted_values[0]
    pos = q * (len(sorted_values) - 1)
    low = int(math.floor(pos))
    high = int(math.ceil(pos))
    if low == high:
        return sorted_values[low]
    weight = pos - low
    return sorted_values[low] * (1 - weight) + sorted_values[high] * weight


def compute_paired(
    records: list[dict[str, Any]],
    bootstrap_seed: int,
    resamples: int = BOOTSTRAP_RESAMPLES,
) -> dict[str, Any]:
    pairs: dict[tuple[str, int], dict[str, dict[str, Any]]] = {}
    for rec in records:
        arm = rec.get("arm")
        if arm not in ARMS:
            continue
        key = (str(rec.get("task")), _as_int(rec.get("rep"), 0))
        pairs.setdefault(key, {})[arm] = rec
    complete = [v for v in pairs.values() if "off" in v and "on" in v]
    metric_names = [
        "weighted_tokens",
        "cost_usd",
        "requests",
        "tool_calls",
        "duration_ms",
        "pass_rate",
        "score",
    ]
    out: dict[str, Any] = {}
    for name in metric_names:
        # A run that died early reports few or no tokens; counting it would make
        # its arm look cheap. Failures still count in pass_rate and score.
        usable = complete
        if name not in ("pass_rate", "score"):
            usable = [
                p for p in complete if all(p[arm].get("status") == "ok" for arm in ARMS)
            ]
        n_pairs = len(usable)
        if n_pairs == 0:
            out[name] = {
                "n_pairs": 0,
                "mean_off": None,
                "mean_on": None,
                "mean_paired_diff": None,
                "median_paired_diff": None,
                "relative_change_pct": None,
                "ci95_relative_pct": None,
                "ci95_relative_includes_zero": None,
                "interpretation": "no pair finished in both arms",
            }
            continue
        off_vals = [_metric_values(p["off"])[name] for p in usable]
        on_vals = [_metric_values(p["on"])[name] for p in usable]
        diffs = [on - off for off, on in zip(off_vals, on_vals)]
        mean_off = _mean(off_vals) or 0.0
        mean_on = _mean(on_vals) or 0.0
        mean_diff = _mean(diffs) or 0.0
        if abs(mean_off) < 1e-15:
            if abs(mean_on) < 1e-15:
                relative: float | None = 0.0
                ci_relative: list[float] | None = [0.0, 0.0]
                interpretation = (
                    "both arms have a mean of zero; 95% CI [0, 0] includes zero"
                )
            else:
                relative = None
                ci_relative = None
                interpretation = (
                    "baseline (off) mean is zero; relative change is undefined"
                )
        else:
            relative = ((mean_on - mean_off) / mean_off) * 100.0
            rng = random.Random(bootstrap_seed)
            samples: list[float] = []
            for _ in range(max(1, resamples)):
                indices = [rng.randrange(n_pairs) for _ in range(n_pairs)]
                b_off = _mean([off_vals[i] for i in indices]) or 0.0
                if abs(b_off) < 1e-15:
                    continue
                b_on = _mean([on_vals[i] for i in indices]) or 0.0
                samples.append(((b_on - b_off) / b_off) * 100.0)
            if samples:
                samples.sort()
                lo = _percentile(samples, 0.025)
                hi = _percentile(samples, 0.975)
                ci_relative = [_round(lo), _round(hi)]
                includes = lo <= 0.0 <= hi
                interpretation = (
                    "95% CI includes zero; the change is not distinguishable from zero"
                    if includes
                    else "95% CI excludes zero"
                )
            else:
                ci_relative = None
                includes = None
                interpretation = "bootstrap could not estimate a relative interval"
        includes_zero = (
            None
            if ci_relative is None
            else (ci_relative[0] <= 0.0 <= ci_relative[1])
        )
        out[name] = {
            "n_pairs": n_pairs,
            "mean_off": _round(mean_off),
            "mean_on": _round(mean_on),
            "mean_paired_diff": _round(mean_diff),
            "median_paired_diff": _round(_median(diffs)),
            "relative_change_pct": _round(relative),
            "ci95_relative_pct": ci_relative,
            "ci95_relative_includes_zero": includes_zero,
            "interpretation": interpretation,
        }
    return out


def summarize(
    records: list[dict[str, Any]],
    meta: dict[str, Any],
) -> dict[str, Any]:
    bootstrap_seed = _as_int(meta.get("bootstrap_seed"), 0)
    by_arm: dict[str, Any] = {}
    for arm in ARMS:
        by_arm[arm] = compute_stats([r for r in records if r.get("arm") == arm])

    task_ids: list[str] = []
    for rec in records:
        tid = str(rec.get("task"))
        if tid not in task_ids:
            task_ids.append(tid)
    by_task: dict[str, Any] = {}
    for tid in task_ids:
        by_task[tid] = {}
        for arm in ARMS:
            by_task[tid][arm] = compute_stats(
                [
                    r
                    for r in records
                    if r.get("task") == tid and r.get("arm") == arm
                ]
            )

    paired = compute_paired(records, bootstrap_seed)
    zero_lines = [
        f"{name}: {info['interpretation']}"
        for name, info in paired.items()
        if info.get("ci95_relative_pct") is not None
        and info.get("ci95_relative_includes_zero") is True
    ]
    return {
        "schema_version": 1,
        "config": meta,
        "counts": {
            "total_runs": len(records),
            "by_arm": {
                arm: sum(1 for r in records if r.get("arm") == arm)
                for arm in ARMS
            },
            "passed": sum(1 for r in records if r.get("passed")),
            "errors": sum(1 for r in records if r.get("status") != "ok"),
        },
        "by_arm": by_arm,
        "by_task": by_task,
        "paired": paired,
        "ci_includes_zero": zero_lines,
    }


def load_existing_results(path: Path) -> list[dict[str, Any]]:
    records: list[dict[str, Any]] = []
    if not path.is_file():
        return records
    with path.open("r", encoding="utf-8") as handle:
        for line in handle:
            line = line.strip()
            if not line:
                continue
            try:
                obj = json.loads(line)
            except (json.JSONDecodeError, ValueError):
                continue
            if isinstance(obj, dict) and {"task", "rep", "arm"} <= obj.keys():
                records.append(obj)
    return records


def append_result(path: Path, record: dict[str, Any]) -> None:
    line = json.dumps(record, ensure_ascii=False, sort_keys=True) + "\n"
    with path.open("a", encoding="utf-8", newline="\n") as handle:
        handle.write(line)
        handle.flush()
        try:
            os.fsync(handle.fileno())
        except OSError:
            pass


def _resolve_kern(value: str) -> str:
    path = Path(value)
    if path.is_file():
        return str(path.resolve())
    found = shutil.which(value)
    if found:
        return str(Path(found).resolve())
    raise FileNotFoundError(f"Kern binary not found: {value}")


def build_plan(
    tasks: list[dict[str, Any]],
    reps: int,
    seed: int,
) -> list[dict[str, Any]]:
    rng = random.Random(seed)
    plan: list[dict[str, Any]] = []
    for task in tasks:
        for rep in range(1, reps + 1):
            order = ["off", "on"]
            rng.shuffle(order)
            for arm in order:
                plan.append(
                    {
                        "task_id": task["id"],
                        "rep": rep,
                        "arm": arm,
                        "arm_order": list(order),
                        "seed": seed,
                    }
                )
    return plan


def _format_cmd(cmd: list[str]) -> str:
    if os.name == "nt":
        return subprocess.list2cmdline(cmd)
    return shlex.join(cmd)


def print_dry_run(
    args: argparse.Namespace,
    tasks: list[dict[str, Any]],
    plan: list[dict[str, Any]],
    kern_path: str,
    seed: int,
) -> None:
    print(f"# dry-run seed={seed}")
    print(f"# source={args.source} commit={args.commit} model={args.model} effort={args.effort}")
    print(f"# reps={args.reps} jobs={args.jobs} max_turns={args.max_turns} timeout={args.timeout} with_mcp={args.with_mcp}")
    print(f"# kern={kern_path}")
    tasks_by_id = {t["id"]: t for t in tasks}
    ordered = sorted(
        plan,
        key=lambda p: (
            [t["id"] for t in tasks].index(p["task_id"]),
            p["rep"],
            p["arm_order"].index(p["arm"]),
        ),
    )
    kern_dir = str(Path(kern_path).resolve().parent)
    for spec in ordered:
        task = tasks_by_id[spec["task_id"]]
        arm = spec["arm"]
        print(
            f"\n# task={spec['task_id']} rep={spec['rep']} arm={arm} "
            f"arm_order={'/'.join(spec['arm_order'])}"
        )
        clone = f"<tmp>/run/repo (fresh clone of {args.source} at {args.commit})"
        print(f"# cwd: {clone}")
        if arm == "on":
            env_prefix = f"KERN_HOME=<tmp>/run/kern-home PATH={kern_dir}{os.pathsep}<PATH>"
            print(f"{env_prefix} {_format_cmd([kern_path, 'init'])}")
            print(
                f"{env_prefix} "
                f"{_format_cmd([kern_path, 'integrate', 'claude-code', '--yes'])}"
            )
        else:
            print(f"# PATH excludes {kern_dir}; KERN_HOME unset")
        claude_cmd = claude_command(
            args.claude,
            model=args.model,
            effort=args.effort,
            max_turns=args.max_turns,
            arm=arm,
            with_mcp=args.with_mcp,
        )
        prefix = f"KERN_HOME=<tmp>/run/kern-home PATH={kern_dir}{os.pathsep}<PATH> " if arm == "on" else ""
        print(f"{prefix}{_format_cmd(claude_cmd)}  # prompt on stdin")
        grade = task["grade"]
        if grade["type"] == "command":
            command = grade["command"]
            cmd_display = _format_cmd(command) if isinstance(command, list) else command
            print(f"# after run: copy hidden files {grade.get('hidden_files', [])} then: {cmd_display}")
        else:
            print(f"# grade: {grade['type']}")


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Honest A/B benchmark of Claude Code with and without Kern."
    )
    parser.add_argument("--claude", default="claude", help="Claude Code executable (default: claude)")
    parser.add_argument("--kern", required=True, help="Path to the Kern binary to benchmark")
    parser.add_argument("--source", default=str(DEFAULT_SOURCE), help="Source git repository to clone")
    parser.add_argument("--commit", default="HEAD", help="Commit SHA/ref to check out")
    parser.add_argument("--model", required=True, help="Model to pass to claude --model")
    parser.add_argument("--effort", default="low", help="Effort level (default: low)")
    parser.add_argument("--reps", type=int, default=1, help="Repetitions per task (default: 1)")
    parser.add_argument("--tasks", default=None, help="Comma-separated task ids (default: all)")
    parser.add_argument(
        "--tasks-file",
        default=str(DEFAULT_TASKS),
        help="Task definition JSON file (default: benchmarks/ab/tasks.json)",
    )
    parser.add_argument("--jobs", type=int, default=3, help="Parallel runs (default: 3)")
    parser.add_argument("--max-turns", type=int, default=30, help="Claude --max-turns (default: 30)")
    parser.add_argument("--out", default=str(DEFAULT_OUT), help="Output directory")
    parser.add_argument("--timeout", type=float, default=300.0, help="Per-agent timeout in seconds (default: 300)")
    parser.add_argument("--dry-run", action="store_true", help="Print commands without running")
    parser.add_argument(
        "--no-mcp",
        dest="with_mcp",
        action="store_false",
        help="Leave Kern's MCP server out of the on arm. Real installs load it, so this hides overhead",
    )
    parser.add_argument(
        "--grade-timeout",
        type=float,
        default=600.0,
        help="Per grading command timeout in seconds (default: 600)",
    )
    parser.add_argument("--seed", type=int, default=None, help="Override random seed for arm order")
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    if args.reps < 1:
        raise SystemExit("--reps must be >= 1")
    if args.jobs < 1:
        raise SystemExit("--jobs must be >= 1")
    if args.max_turns < 1:
        raise SystemExit("--max-turns must be >= 1")
    if args.timeout <= 0:
        raise SystemExit("--timeout must be > 0")
    if args.grade_timeout <= 0:
        raise SystemExit("--grade-timeout must be > 0")

    source = Path(args.source).resolve()
    if not source.is_dir():
        raise SystemExit(f"--source is not a directory: {args.source}")

    try:
        kern_path = _resolve_kern(args.kern)
    except FileNotFoundError as err:
        if not args.dry_run:
            raise SystemExit(str(err))
        kern_path = args.kern

    tasks = load_tasks(Path(args.tasks_file))
    if args.tasks and args.tasks.strip().lower() != "all":
        requested = [part.strip() for part in args.tasks.split(",") if part.strip()]
        known = {t["id"] for t in tasks}
        unknown = [tid for tid in requested if tid not in known]
        if unknown:
            raise SystemExit(f"unknown task id(s): {', '.join(unknown)}")
        if not requested:
            raise SystemExit("--tasks selected no tasks")
        wanted = set(requested)
        tasks = [t for t in tasks if t["id"] in wanted]

    seed = args.seed if args.seed is not None else secrets.randbits(32)
    plan = build_plan(tasks, args.reps, seed)

    if args.dry_run:
        print_dry_run(args, tasks, plan, kern_path, seed)
        return 0

    out_dir = Path(args.out).resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    results_path = out_dir / "results.jsonl"
    summary_path = out_dir / "summary.json"

    existing = load_existing_results(results_path)
    finished = {
        (str(r["task"]), _as_int(r["rep"], 0), str(r["arm"]))
        for r in existing
    }
    pending = [
        spec
        for spec in plan
        if (spec["task_id"], spec["rep"], spec["arm"]) not in finished
    ]

    base_env = dict(os.environ)
    work_root = Path(tempfile.mkdtemp(prefix="kern-ab-work-"))
    cargo_target_dir = work_root / "cargo-target"
    tasks_by_id = {t["id"]: t for t in tasks}
    all_records = list(existing)
    append_lock = threading.Lock()
    try:
        if pending:
            with concurrent.futures.ThreadPoolExecutor(max_workers=args.jobs) as pool:
                future_map = {
                    pool.submit(
                        execute_run,
                        spec,
                        tasks_by_id[spec["task_id"]],
                        args,
                        kern_path=kern_path,
                        bench_dir=SCRIPT_DIR,
                        work_root=work_root,
                        cargo_target_dir=cargo_target_dir,
                        base_env=base_env,
                    ): spec
                    for spec in pending
                }
                for future in concurrent.futures.as_completed(future_map):
                    spec = future_map[future]
                    try:
                        record = future.result()
                    except Exception:
                        record = {
                            "task": spec["task_id"],
                            "rep": spec["rep"],
                            "arm": spec["arm"],
                            "seed": spec["seed"],
                            "arm_order": spec["arm_order"],
                            "status": "error",
                            "error": "harness_error",
                            "passed": False,
                            "score": 0.0,
                            "checks": [],
                            "final_answer": "",
                            "tool_calls": {},
                            "tool_call_count": 0,
                            "requests": 0,
                            "input_tokens": 0,
                            "output_tokens": 0,
                            "cache_read_tokens": 0,
                            "cache_creation_tokens": 0,
                            "weighted_tokens": 0.0,
                            "total_cost_usd": 0.0,
                            "duration_ms": 0,
                            "duration_s": 0.0,
                        }
                    with append_lock:
                        append_result(results_path, record)
                    all_records.append(record)
                    print(
                        f"[{record.get('status')}] task={record['task']} rep={record['rep']} "
                        f"arm={record['arm']} passed={record.get('passed')} "
                        f"weighted={record.get('weighted_tokens')} "
                        f"error={record.get('error')}",
                        flush=True,
                    )
    finally:
        remove_tree(work_root)

    meta = {
        "model": args.model,
        "effort": args.effort,
        "reps": args.reps,
        "max_turns": args.max_turns,
        "timeout": args.timeout,
        "with_mcp": bool(args.with_mcp),
        "commit": args.commit,
        "tasks": [t["id"] for t in tasks],
        "bootstrap_seed": seed,
        "bootstrap_resamples": BOOTSTRAP_RESAMPLES,
    }
    summary = summarize(all_records, meta)
    tmp_summary = summary_path.with_name(summary_path.name + ".tmp")
    tmp_summary.write_text(
        json.dumps(summary, ensure_ascii=False, indent=2, sort_keys=True) + "\n",
        encoding="utf-8",
    )
    os.replace(tmp_summary, summary_path)
    print(f"Wrote {results_path} and {summary_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
