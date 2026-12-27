#!/usr/bin/env python3
"""Fake Claude Code CLI for self-testing the A/B harness (never calls a model).

Accepts the same relevant flags as `claude -p ... --output-format stream-json`,
reads the prompt from stdin, and emits deterministic stream-json events.

Behaviour is selected by the JSON file named in FAKE_CLAUDE_SCENARIO (optional):
{
  "cases": [
    {"match": "substring in prompt", "when_kern_home": true, "answer": "...",
     "tool_calls": ["Read"], "split": true,
     "usage": {"input_tokens": 100, "output_tokens": 20,
               "cache_read_input_tokens": 5, "cache_creation_input_tokens": 10},
     "cost_usd": 0.001, "duration_ms": 500, "num_turns": 2,
     "is_error": false, "exit_code": 0, "sleep": 0, "no_result": false,
     "write_files": {"relative/path": "contents"}, "stderr": ""}
  ],
  "default": {"answer": "fake answer"}
}

If FAKE_CLAUDE_LOG names a file, one JSON line per invocation is appended with
argv, prompt, cwd and environment/layout facts for harness tests.
"""

from __future__ import annotations

import json
import os
import shutil
import sys
import time
from pathlib import Path

DEFAULT_USAGE = {
    "input_tokens": 100,
    "output_tokens": 20,
    "cache_read_input_tokens": 30,
    "cache_creation_input_tokens": 10,
}


def _load_scenario() -> dict:
    path = os.environ.get("FAKE_CLAUDE_SCENARIO")
    if not path:
        return {}
    return json.loads(Path(path).read_text(encoding="utf-8"))


def _select_behavior(scenario: dict, prompt: str) -> dict:
    has_kern_home = bool(os.environ.get("KERN_HOME"))
    for case in scenario.get("cases", []):
        if not isinstance(case, dict):
            continue
        match = case.get("match")
        if isinstance(match, str) and match not in prompt:
            continue
        if "when_kern_home" in case and bool(case["when_kern_home"]) != has_kern_home:
            continue
        return case
    return scenario.get("default", {}) if isinstance(scenario.get("default"), dict) else {}


def _log_invocation(prompt: str) -> None:
    log_path = os.environ.get("FAKE_CLAUDE_LOG")
    if not log_path:
        return
    settings_path = Path(".claude/settings.json")
    settings = None
    try:
        if settings_path.is_file():
            settings = json.loads(settings_path.read_text(encoding="utf-8"))
    except Exception:
        settings = None
    mcp_path = Path(".mcp.json")
    mcp = None
    try:
        if mcp_path.is_file():
            mcp = json.loads(mcp_path.read_text(encoding="utf-8"))
    except Exception:
        mcp = None
    path_value = os.environ.get("PATH", "")
    first_path = path_value.split(os.pathsep)[0] if path_value else ""
    entry = {
        "argv": sys.argv[1:],
        "prompt": prompt,
        "cwd": os.getcwd(),
        "path_head": first_path,
        "kern_which": shutil.which("kern"),
        "has_kern_home": bool(os.environ.get("KERN_HOME")),
        "kern_home": os.environ.get("KERN_HOME"),
        "settings_exists": settings_path.is_file(),
        "settings": settings,
        "mcp_exists": mcp_path.is_file(),
        "mcp": mcp,
        "kern_dir_exists": Path(".kern").is_dir(),
        "bench_ab_exists": Path("benchmarks/ab").exists(),
        "claude_md_exists": Path("CLAUDE.md").exists(),
    }
    with open(log_path, "a", encoding="utf-8") as handle:
        handle.write(json.dumps(entry, ensure_ascii=False) + "\n")


def _emit(event: dict) -> None:
    data = json.dumps(event, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
    sys.stdout.buffer.write(data + b"\n")
    sys.stdout.buffer.flush()


def main() -> int:
    prompt = sys.stdin.read()
    _log_invocation(prompt)
    behavior = _select_behavior(_load_scenario(), prompt)

    answer = behavior.get("answer", "fake answer")
    usage = dict(DEFAULT_USAGE)
    if isinstance(behavior.get("usage"), dict):
        for key in DEFAULT_USAGE:
            if key in behavior["usage"]:
                usage[key] = int(behavior["usage"][key])
    cost = float(behavior.get("cost_usd", 0.001))
    duration_ms = int(behavior.get("duration_ms", 500))
    num_turns = int(behavior.get("num_turns", 2))
    exit_code = int(behavior.get("exit_code", 0))
    is_error = bool(behavior.get("is_error", False))
    split = bool(behavior.get("split", False))
    no_result = bool(behavior.get("no_result", False))
    stderr_text = str(behavior.get("stderr", ""))
    sleep_seconds = float(behavior.get("sleep", 0) or 0)

    for rel, content in (behavior.get("write_files") or {}).items():
        target = Path(rel)
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(str(content), encoding="utf-8")

    if sleep_seconds > 0:
        time.sleep(sleep_seconds)

    if stderr_text:
        sys.stderr.write(stderr_text)
        sys.stderr.flush()

    if no_result:
        _emit({"type": "system", "subtype": "init", "session_id": "fake-session"})
        return exit_code

    tool_calls = behavior.get("tool_calls", ["Read"])
    content = [{"type": "text", "text": answer}]
    if isinstance(tool_calls, list):
        for index, call in enumerate(tool_calls):
            if isinstance(call, str):
                name = call
                call_id = f"toolu_fake_{index + 1}"
            elif isinstance(call, dict):
                name = str(call.get("name", "unknown"))
                call_id = str(call.get("id", f"toolu_fake_{index + 1}"))
            else:
                continue
            content.append(
                {
                    "type": "tool_use",
                    "id": call_id,
                    "name": name,
                    "input": {},
                }
            )

    _emit({"type": "system", "subtype": "init", "session_id": "fake-session"})
    message = {
        "id": "msg_fake_1",
        "type": "message",
        "role": "assistant",
        "model": "fake-model",
        "content": content,
        "usage": usage,
    }
    _emit({"type": "assistant", "message": message, "session_id": "fake-session"})
    if split:
        # Repeated assistant event with the same message.id, as seen when a
        # response is split across multiple stream-json lines.
        _emit(
            {
                "type": "assistant",
                "message": dict(message),
                "session_id": "fake-session",
            }
        )

    result_usage = dict(usage)
    model_usage = {
        "fake-model": {
            "inputTokens": usage["input_tokens"],
            "outputTokens": usage["output_tokens"],
            "cacheReadInputTokens": usage["cache_read_input_tokens"],
            "cacheCreationInputTokens": usage["cache_creation_input_tokens"],
            "costUSD": cost,
        }
    }
    _emit(
        {
            "type": "result",
            "subtype": "error_during_execution" if is_error else "success",
            "is_error": is_error,
            "duration_ms": duration_ms,
            "duration_api_ms": duration_ms,
            "num_turns": num_turns,
            "result": answer,
            "session_id": "fake-session",
            "total_cost_usd": cost,
            "usage": result_usage,
            "modelUsage": model_usage,
        }
    )
    return exit_code


if __name__ == "__main__":
    raise SystemExit(main())
