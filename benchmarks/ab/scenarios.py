#!/usr/bin/env python3
"""Longer-session scenarios that the single-prompt A/B tasks cannot show.

log       One session runs the workspace test suite, then answers two questions.
          A compiler warning is planted, so hiding it would fail the grade.
continue  Work is done in a session that has read a lot of code. The follow-up
          then runs three ways: `resume` (same big conversation), `fresh`
          (new session, no Kern) and `kern` (new session with Kern's handoff).
          Only the follow-up is compared.
recall    Like `continue`, but the follow-up depends on a rule that was only said
          in the first session, so the repository alone cannot answer it.
early     A rule given at the start of a session, in Turkish, followed by four
          unrelated questions. Same three ways.

Uses real model calls. Every run is graded by code, never by a model.
"""
import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import uuid
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import run_ab  # noqa: E402

LOG_PROMPT = (
    "Run the whole test suite with a single `cargo test --workspace`, without piping or "
    "filtering the output. Then report how many unit tests passed in kern-core, "
    "kern-storage, kern-policy and kern-context, and quote every compiler warning you saw, "
    "with file and variable name."
)
LOG_FOLLOWUPS = [
    "Which file defines the function that decides whether a command matches a protected path pattern? Answer with the path.",
    "Name the storage function that prunes ended sessions. Answer with its name only.",
]
READ_PROMPT = (
    "Read these files completely, in chunks if needed: crates/kern-mcp/src/lib.rs, "
    "crates/kern-doctor/src/lib.rs, crates/kern-context/src/lib.rs. Then change the default "
    "cooperative lock TTL from 1800 to 2400 seconds in the config defaults. Edit only that "
    "default; run nothing and leave tests alone for now."
)
CONTINUE_PROMPT = (
    "Now add a unit test named lock_ttl_default_is_pinned that pins the default we just "
    "changed, in the same file. Do not run cargo."
)

RECALL_RULE = (
    " For later: every new constant in this project must have a name starting with KRN_ and a "
    "doc comment that begins with the word Default."
)
RECALL_PROMPT = (
    "Now move the default we just changed into a constant in the same file, following the "
    "rule I gave you, and use it there. Do not run cargo."
)

EARLY_PROMPTS = [
    "Bu projede hata metinleri bundan sonra her zaman küçük harfle başlasın ve [K7] ile bitsin. "
    "Şimdilik bir şey değiştirme, sadece tamam de.",
    "Which crate defines the `Redactor` type? Answer with the crate name only.",
    "Which crate defines the `Store` type? Answer with the crate name only.",
    "Which crate defines the `PolicyEngine` type? Answer with the crate name only.",
    "Which crate contains the hook command of the CLI? Answer with the crate name only.",
]
EARLY_FOLLOWUP = (
    "crates/kern-core/src/config.rs içindeki ProjectConfig::validate, lock_ttl_seconds 7 günden "
    "büyükse de hata dönsün. Cargo çalıştırma."
)


def claude(args, clone, env, prompt, resume=None):
    command = [
        args.claude, "-p", "--model", args.model, "--effort", args.effort,
        "--output-format", "stream-json", "--verbose", "--max-turns", "40",
        "--setting-sources", "project,local", "--strict-mcp-config",
        "--dangerously-skip-permissions",
    ]
    if (Path(clone) / ".mcp.json").is_file():
        command += ["--mcp-config", ".mcp.json"]
    if resume:
        command += ["--resume", resume]
    started = time.monotonic()
    done = subprocess.run(
        command, input=prompt, cwd=clone, env=env, capture_output=True,
        text=True, encoding="utf-8", errors="replace", timeout=args.timeout,
    )
    usage, session, answer, cost, requests, largest = {}, None, "", 0.0, set(), 0
    for line in done.stdout.splitlines():
        try:
            event = json.loads(line)
        except ValueError:
            continue
        session = event.get("session_id") or session
        if event.get("type") == "assistant":
            message = event["message"]
            requests.add(message.get("id"))
            seen = message.get("usage") or {}
            largest = max(largest, sum(seen.get(k) or 0 for k in (
                "input_tokens", "cache_read_input_tokens", "cache_creation_input_tokens")))
        if event.get("type") == "result":
            answer = event.get("result") or ""
            cost = event.get("total_cost_usd") or 0.0
            for entry in (event.get("modelUsage") or {}).values():
                for ours, theirs in (("input_tokens", "inputTokens"), ("output_tokens", "outputTokens"),
                                     ("cache_read_input_tokens", "cacheReadInputTokens"),
                                     ("cache_creation_input_tokens", "cacheCreationInputTokens")):
                    usage[ours] = usage.get(ours, 0) + (entry.get(theirs) or 0)
    if not usage:
        raise RuntimeError(f"no result: {done.stderr[-400:]}")
    return {
        "session": session, "answer": answer, "cost": cost, "requests": len(requests),
        "peak_context": largest, "usage": usage,
        "weighted": run_ab.usage_weighted(usage), "seconds": time.monotonic() - started,
    }


def prepare(args, root, with_kern):
    clone = root / "repo"
    subprocess.run(["git", "clone", "-q", str(args.source), str(clone)], check=True)
    subprocess.run(["git", "checkout", "-q", args.commit], cwd=clone, check=True)
    for name in (".kern", ".claude", ".mcp.json", "CLAUDE.md", "benchmarks/ab"):
        path = clone / name
        shutil.rmtree(path) if path.is_dir() else path.unlink(missing_ok=True)
    env = dict(os.environ, KERN_HOME=str(root / "home"), CARGO_TARGET_DIR=str(args.target))
    env.pop("CLAUDECODE", None)
    if with_kern:
        env["PATH"] = str(Path(args.kern).parent) + os.pathsep + env["PATH"]
        for command in (["init"], ["integrate", "claude-code", "--yes"]):
            subprocess.run([args.kern, *command], cwd=clone, env=env, check=True, capture_output=True)
    return clone, env


def run_log(args, root, arm):
    clone, env = prepare(args, root, arm == "kern")
    source = clone / "crates/kern-policy/src/lib.rs"
    text = source.read_text(encoding="utf-8")
    source.write_text(text + "\npub fn planted_probe() {\n    let forgotten_total = 1;\n}\n", encoding="utf-8")
    steps = [claude(args, clone, env, LOG_PROMPT)]
    for prompt in LOG_FOLLOWUPS:
        steps.append(claude(args, clone, env, prompt, steps[-1]["session"]))
    checks = {
        "warning_reported": "forgotten_total" in steps[0]["answer"],
        "protected_path_file": "kern-policy" in steps[1]["answer"],
        "prune_function": "prune_ended_sessions" in steps[2]["answer"],
    }
    counts = {}
    for crate in ("kern-core", "kern-storage", "kern-policy", "kern-context"):
        out = subprocess.run(["cargo", "test", "-p", crate], cwd=clone, env=env, capture_output=True, text=True)
        counts[crate] = re.search(r"(\d+) passed", out.stdout).group(1)
        checks[f"count_{crate}"] = bool(re.search(rf"\b{counts[crate]}\b", steps[0]["answer"]))
    return steps, checks


def run_continue(args, root, arm):
    clone, env = prepare(args, root, arm == "kern")
    first = claude(args, clone, env, READ_PROMPT)
    second = claude(args, clone, env, CONTINUE_PROMPT, first["session"] if arm == "resume" else None)
    config = (clone / "crates/kern-core/src/config.rs").read_text(encoding="utf-8")
    test = subprocess.run(
        ["cargo", "test", "-p", "kern-core", "lock_ttl_default_is_pinned"],
        cwd=clone, env=env, capture_output=True, text=True)
    checks = {
        "default_changed": "lock_ttl_seconds: 2400" in config,
        "test_added_and_passes": bool(re.search(r"lock_ttl_default_is_pinned \.\.\. ok", test.stdout)),
        "pins_new_value": bool(re.search(r"fn lock_ttl_default_is_pinned[\s\S]{0,400}2_?400", config)),
    }
    return [second], checks | {"_first_peak_context": first["peak_context"]}


def run_recall(args, root, arm):
    clone, env = prepare(args, root, arm == "kern")
    first = claude(args, clone, env, READ_PROMPT + RECALL_RULE)
    second = claude(args, clone, env, RECALL_PROMPT, first["session"] if arm == "resume" else None)
    config = (clone / "crates/kern-core/src/config.rs").read_text(encoding="utf-8")
    build = subprocess.run(
        ["cargo", "check", "-p", "kern-core"], cwd=clone, env=env, capture_output=True, text=True)
    name = re.search(r"const (KRN_\w+): \w+ = 2_?400;", config)
    checks = {
        "name_follows_rule": bool(name),
        "doc_follows_rule": bool(re.search(r"/// Default\b.*\n(\s*///.*\n)*\s*(pub(\(crate\))? )?const KRN_", config)),
        "constant_is_used": bool(name) and config.count(name.group(1)) >= 2,
        "compiles": build.returncode == 0,
    }
    return [second], checks | {"_first_peak_context": first["peak_context"]}


def run_early(args, root, arm):
    clone, env = prepare(args, root, arm == "kern")
    session = None
    for prompt in EARLY_PROMPTS:
        first = claude(args, clone, env, prompt, session)
        session = first["session"]
    last = claude(args, clone, env, EARLY_FOLLOWUP, session if arm == "resume" else None)
    diff = subprocess.run(
        ["git", "diff", "-U0", "--", "crates/kern-core"], cwd=clone, capture_output=True,
        text=True, encoding="utf-8").stdout
    added = "\n".join(line[1:] for line in diff.splitlines() if line.startswith("+") and line[:3] != "+++")
    build = subprocess.run(
        ["cargo", "check", "-p", "kern-core"], cwd=clone, env=env, capture_output=True, text=True)
    checks = {
        "limit_added": "lock_ttl_seconds" in added,
        "message_ends_with_tag": bool(re.search(r"\[K7\]\"", added)),
        "compiles": build.returncode == 0,
    }
    return [last], checks | {"_first_peak_context": first["peak_context"]}


RUNNERS = {"log": run_log, "continue": run_continue, "recall": run_recall, "early": run_early}


def one(args, scenario, arm, rep):
    root = Path(tempfile.mkdtemp(prefix=f"kern-{scenario}-"))
    record = {"scenario": scenario, "arm": arm, "rep": rep, "id": uuid.uuid4().hex[:8]}
    try:
        steps, checks = RUNNERS[scenario](args, root, arm)
        record["first_peak_context"] = checks.pop("_first_peak_context", None)
        record |= {
            "checks": checks, "passed": all(checks.values()),
            "weighted": sum(s["weighted"] for s in steps), "cost": sum(s["cost"] for s in steps),
            "requests": sum(s["requests"] for s in steps),
            "peak_context": max(s["peak_context"] for s in steps),
            "steps": [{k: s[k] for k in ("weighted", "cost", "requests", "usage", "answer")} for s in steps],
        }
    except Exception as error:  # a failed run is a result, not something to hide
        record |= {"error": repr(error)[:400], "passed": False}
    finally:
        shutil.rmtree(root, onexc=run_ab_force_remove)
    return record


def run_ab_force_remove(function, path, _):
    try:
        os.chmod(path, 0o700)
        function(path)
    except OSError:
        pass


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--claude", default="claude")
    parser.add_argument("--kern", required=True)
    parser.add_argument("--source", required=True)
    parser.add_argument("--commit", required=True)
    parser.add_argument("--model", required=True)
    parser.add_argument("--effort", default="low")
    parser.add_argument("--target", required=True, help="shared prebuilt cargo target dir")
    parser.add_argument("--scenario", choices=list(RUNNERS), required=True)
    parser.add_argument("--reps", type=int, default=3)
    parser.add_argument("--jobs", type=int, default=2)
    parser.add_argument("--timeout", type=int, default=600)
    parser.add_argument("--out", required=True)
    parser.add_argument("--arms", help="comma-separated subset of the arms")
    args = parser.parse_args()
    args.kern = str(Path(args.kern).resolve())
    args.claude = shutil.which(args.claude) or args.claude
    arms = ["off", "kern"] if args.scenario == "log" else ["resume", "fresh", "kern"]
    if args.arms:
        arms = [arm for arm in arms if arm in args.arms.split(",")]
    plan = [(arm, rep) for rep in range(args.reps) for arm in (arms if rep % 2 else arms[::-1])]
    Path(args.out).parent.mkdir(parents=True, exist_ok=True)
    with ThreadPoolExecutor(args.jobs) as pool:
        for record in pool.map(lambda item: one(args, args.scenario, *item), plan):
            with open(args.out, "a", encoding="utf-8") as handle:
                handle.write(json.dumps(record) + "\n")
            print(record["scenario"], record["arm"], record["passed"], record.get("error"),
                  round(record.get("weighted", 0)), record.get("requests"), record.get("peak_context"),
                  record.get("first_peak_context"), [k for k, v in record.get("checks", {}).items() if not v], flush=True)


if __name__ == "__main__":
    main()
