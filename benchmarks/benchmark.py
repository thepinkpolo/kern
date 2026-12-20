#!/usr/bin/env python3
"""Reproducible measurement harness for Kern (standard library only).

Measures CLI startup, initialization/indexing, context-pack efficiency and
framing overhead, hook latency, database/export size and usage accounting on a
generated realistic project. Publishes no numbers by itself; run it on your
machine to obtain measured values.

Usage:
    python benchmarks/benchmark.py --kern /path/to/kern [--out results.json]
"""

from __future__ import annotations

import argparse
import json
import os
import platform
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

MODULES = [
    "auth", "orders", "billing", "inventory", "search",
    "notifications", "reports", "analytics", "users", "catalog",
]

TOPICS = [
    ("architecture", "Orders service owns order lifecycle and totals",
     "Orders are created by the orders service and persisted via pg in the orders table. Totals are numeric and never edited directly."),
    ("decision", "Use zod for request validation",
     "All external input is validated with zod schemas at the module boundary before reaching services. Rationale: consistent error shapes and type inference."),
    ("convention", "API handlers return JSON objects",
     "Handlers return plain JSON and map errors to HTTP status codes in the middleware layer."),
    ("rejected_approach", "Rejected MongoDB migration",
     "Rejected because reporting queries rely on relational joins across users, orders and billing."),
    ("constraint", "Never store raw card numbers",
     "Card data must never be persisted; billing only stores provider tokens."),
    ("issue", "Billing retries duplicate invoices",
     "When the payment provider times out the retry worker may create two invoices; tracked in JIRA-142."),
    ("feature", "Inventory reservations expire after 15 minutes",
     "Stock is reserved on checkout and released by a scheduled worker after 15 minutes."),
    ("status", "Auth module migration in progress",
     "Auth is being migrated from session cookies to short-lived JWTs; search module is stable."),
]

QUERIES = [
    "billing invoice retry timeout",
    "auth jwt migration",
    "inventory reservation expiry",
    "orders schema validation",
    "",
]


def generate_project(root: Path) -> None:
    for directory in ["src/modules", "src/services", "src/utils", "tests", "migrations", "scripts", "config"]:
        (root / directory).mkdir(parents=True, exist_ok=True)
    (root / "package.json").write_text(json.dumps({
        "name": "bigapp",
        "version": "1.2.3",
        "scripts": {"build": "tsc", "test": "vitest"},
        "dependencies": {"express": "^4", "pg": "^8", "zod": "^3"},
        "devDependencies": {"vitest": "^2", "typescript": "^5"},
    }), encoding="utf-8")
    for index in range(120):
        module = MODULES[index % len(MODULES)]
        ext = "ts" if index % 3 else "js"
        sub = "src/modules" if index % 2 else "src/services"
        (root / sub / f"{module}_{index}.{ext}").write_text(
            f"// module {module} #{index}\nexport function {module}Handler{index}(input) {{\n"
            "  // validated with zod and persisted through pg\n  return input;\n}\n",
            encoding="utf-8",
        )
    for index in range(20):
        (root / "tests" / f"{MODULES[index % len(MODULES)]}.test.ts").write_text(
            f"import {{ describe, it, expect }} from 'vitest';\n"
            f"describe('{MODULES[index % len(MODULES)]}', () => {{ it('works', () => expect({index}).toBe({index})); }});\n",
            encoding="utf-8",
        )
    (root / "migrations" / "001_init.sql").write_text(
        "CREATE TABLE users (id SERIAL PRIMARY KEY, email TEXT UNIQUE);\n"
        "CREATE TABLE orders (id SERIAL PRIMARY KEY, user_id INT REFERENCES users(id), total NUMERIC);\n",
        encoding="utf-8",
    )
    (root / "config" / "production.yml").write_text("db_host: db.prod.internal\ncache: redis\n", encoding="utf-8")
    (root / "scripts" / "deploy.sh").write_text("#!/bin/sh\nnpm run build && docker compose up -d\n", encoding="utf-8")
    (root / ".env").write_text("DATABASE_URL=postgres://admin:supersecret@db/bigapp\n", encoding="utf-8")


class Runner:
    def __init__(self, kern: Path, project: Path, home: Path):
        self.kern = str(kern)
        self.project = str(project)
        self.env = dict(os.environ, KERN_HOME=str(home))

    def run(self, *args: str, stdin: str | None = None):
        start = time.perf_counter()
        proc = subprocess.run(
            [self.kern, *args],
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            env=self.env,
            cwd=self.project,
            input=stdin,
        )
        elapsed = time.perf_counter() - start
        return elapsed, proc

    def run_json(self, *args: str):
        elapsed, proc = self.run(*args, "--json")
        if proc.returncode not in (0, 10, 20):
            raise RuntimeError(f"command failed: {args}\n{proc.stdout}\n{proc.stderr}")
        return elapsed, json.loads(proc.stdout) if proc.stdout.strip().startswith(("{", "[")) else proc.stdout


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--kern", required=True)
    parser.add_argument("--out")
    args = parser.parse_args()

    kern = Path(args.kern).resolve()
    if not kern.is_file():
        print(f"error: kern binary not found: {kern}", file=sys.stderr)
        return 2

    with tempfile.TemporaryDirectory(prefix="kern-bench-") as tmp:
        base = Path(tmp)
        project = base / "bigapp"
        home = base / "kern-home"
        generate_project(project)
        runner = Runner(kern, project, home)

        startup = []
        for _ in range(15):
            elapsed, _ = runner.run("--version")
            startup.append(elapsed * 1000.0)

        init_elapsed, init_report = runner.run_json("init")
        reindex_elapsed, reindex_report = runner.run_json("index")

        for index in range(32):
            kind, title, content = TOPICS[index % len(TOPICS)]
            _, proc = runner.run(
                "knowledge", "add", "--kind", kind,
                "--title", f"{title} ({index // len(TOPICS) + 1})",
                "--content", content, "--json",
            )
            if proc.returncode != 0:
                raise RuntimeError(proc.stderr)
        runner.run(
            "knowledge", "add", "--kind", "constraint",
            "--title", "Never edit generated migrations",
            "--content", "Files under migrations/ are append-only; add a new numbered migration instead of editing old ones.",
            "--critical", "--json",
        )

        status_elapsed, status = runner.run_json("status")
        knowledge_total = status["knowledge"]["total"]
        db_bytes = status["project"]["db_bytes"]

        exports_dir = project / ".kern" / "exports"
        export_files = sorted(exports_dir.iterdir())
        exports_bytes = sum(path.stat().st_size for path in export_files)

        context_results = []
        for budget in (800, 1200, 4000):
            for query in QUERIES:
                elapsed, pack = runner.run_json(
                    "context", "--query", query, "--max-tokens", str(budget)
                )
                baseline = pack["baseline_tokens"]
                saved = pack["estimated_tokens_saved"]
                context_results.append({
                    "budget_tokens": budget,
                    "query": query or "(general)",
                    "latency_ms": round(elapsed * 1000.0, 1),
                    "estimated_tokens": pack["estimated_tokens"],
                    "baseline_tokens": baseline,
                    "estimated_tokens_saved": saved,
                    "saved_percent_of_baseline": round(saved * 100.0 / baseline, 1) if baseline else 0.0,
                    "overhead_bytes": pack["overhead_bytes"],
                    "text_bytes": len(pack["text"]),
                    "included": len(pack["included"]),
                    "omitted": len(pack["omitted"]),
                })

        # v0.2.0 workflows: configured local gate evidence, measured usage
        # ingestion and a redacted session recovery bundle.
        config_path = project / ".kern" / "config.toml"
        config_text = config_path.read_text(encoding="utf-8")
        if "gates = []" not in config_text:
            raise RuntimeError("expected default empty checks.gates in generated config")
        config_path.write_text(
            config_text.replace(
                "gates = []",
                '[[checks.gates]]\nname = "smoke"\ncommand = "echo bench-smoke-ok"\n',
                1,
            ),
            encoding="utf-8",
        )
        _, bench_session = runner.run_json(
            "sessions", "register", "--harness", "bench", "--external-id", "benchmark"
        )
        bench_session_id = bench_session["id"]
        _, bench_task = runner.run_json(
            "tasks",
            "add",
            "Benchmark gated task",
            "--file",
            "src/modules/auth_0.ts",
            "--session",
            bench_session_id,
        )
        bench_task_id = bench_task["task"]["id"]
        runner.run_json("tasks", "claim", bench_task_id, "--session", bench_session_id)
        check_elapsed, check_report = runner.run_json(
            "check", "run", "--task", bench_task_id, "--session", bench_session_id
        )
        complete_elapsed, complete_report = runner.run_json(
            "tasks",
            "complete",
            bench_task_id,
            "--evidence",
            "benchmark smoke gate passed",
            "--session",
            bench_session_id,
        )
        usage_elapsed, usage_event = runner.run_json(
            "usage",
            "record",
            "--operation",
            "benchmark.turn",
            "--session",
            bench_session_id,
            "--input-tokens",
            "1200",
            "--output-tokens",
            "300",
            "--source",
            "benchmark wrapper simulation",
        )

        _, peer_session = runner.run_json(
            "sessions", "register", "--harness", "bench-peer", "--external-id", "benchmark-peer"
        )
        _, recovery_task = runner.run_json(
            "tasks",
            "add",
            "Benchmark recovery task",
            "--file",
            "src/services/orders_1.ts",
            "--session",
            bench_session_id,
        )
        recovery_task_id = recovery_task["task"]["id"]
        runner.run_json(
            "tasks", "claim", recovery_task_id, "--session", bench_session_id
        )
        runner.run_json(
            "messages",
            "send",
            "--from",
            peer_session["id"],
            "--to",
            bench_session_id,
            "--task",
            recovery_task_id,
            "--kind",
            "handoff",
            "Continue the benchmark recovery task",
        )
        recovery_elapsed, recovery_pack = runner.run_json(
            "context",
            "--recover",
            "--session",
            bench_session_id,
            "--query",
            "benchmark recovery",
        )

        session_payload = json.dumps({
            "hook_event_name": "SessionStart", "session_id": "bench",
            "cwd": str(project), "source": "startup",
        })
        hook_start_elapsed, hook_start_proc = runner.run("hook", "claude-code", stdin=session_payload)
        pre_payload = json.dumps({
            "hook_event_name": "PreToolUse", "session_id": "bench",
            "cwd": str(project), "tool_name": "Bash",
            "tool_input": {"command": "npm test"},
        })
        pre_times = []
        pre_bytes = 0
        for _ in range(10):
            elapsed, proc = runner.run("hook", "claude-code", stdin=pre_payload)
            pre_times.append(elapsed * 1000.0)
            pre_bytes = len(proc.stdout)

        _, usage = runner.run_json("usage", "summary")
        # Summarize average savings on bounded packs (excluding the large-budget
        # case where nearly the whole knowledge base fits and savings approach 0).
        bounded = [row for row in context_results if row["budget_tokens"] <= 1200]
        average_bounded_savings = round(statistics.mean(r["estimated_tokens_saved"] for r in bounded), 1)

        results = {
            "environment": {
                "os": platform.platform(),
                "python": platform.python_version(),
                "kern_binary_bytes": kern.stat().st_size,
            },
            "startup_ms": {
                "avg": round(statistics.mean(startup), 1),
                "median": round(statistics.median(startup), 1),
                "min": round(min(startup), 1),
                "max": round(max(startup), 1),
            },
            "project": {
                "files_indexed": init_report["files_indexed"],
                "files_skipped": init_report["files_skipped"],
                "initial_knowledge": init_report["knowledge_created"],
                "unknown_gaps": init_report["unknown_gaps"],
                "knowledge_total_after_notes": knowledge_total,
                "db_bytes": db_bytes,
                "export_files": len(export_files),
                "exports_bytes": exports_bytes,
            },
            "timings_ms": {
                "init": round(init_elapsed * 1000.0, 1),
                "reindex_unchanged": round(reindex_elapsed * 1000.0, 1),
                "status": round(status_elapsed * 1000.0, 1),
                "hook_session_start": round(hook_start_elapsed * 1000.0, 1),
                "hook_session_start_payload_bytes": len(hook_start_proc.stdout),
                "hook_pre_tool_allow_avg": round(statistics.mean(pre_times), 1),
                "hook_pre_tool_allow_payload_bytes": pre_bytes,
            },
            "context": {
                "results": context_results,
                "average_estimated_tokens_saved_budgets_le_1200": average_bounded_savings,
            },
            "v0_2_workflows": {
                "check_run_ms": round(check_elapsed * 1000.0, 1),
                "gate_passed": check_report["passed"],
                "gated_task_complete_ms": round(complete_elapsed * 1000.0, 1),
                "gated_task_status": complete_report["status"],
                "usage_record_ms": round(usage_elapsed * 1000.0, 1),
                "usage_measured_tokens": usage_event["measured_tokens"],
                "recovery_ms": round(recovery_elapsed * 1000.0, 1),
                "recovery_text_bytes": len(recovery_pack["text"]),
                "recovery_handoff_messages": len(recovery_pack["handoff_messages"]),
                "recovery_owned_tasks": len(recovery_pack["owned_tasks"]),
                "recovery_context_included": len(recovery_pack["context"]["included"]),
            },
            "usage_summary": usage,
            "notes": [
                "Token counts are estimates at 4 bytes per token; measured_tokens is populated only by explicit `kern usage record` / MCP ingestion.",
                "estimated_tokens_saved is net of Kern framing overhead (overhead_bytes reported separately).",
                "Results depend on hardware, filesystem cache and project/knowledge size.",
                "The benchmark runs local commands and simulated hooks only; no model or API requests are made.",
            ],
        }
        text = json.dumps(results, indent=2, ensure_ascii=False)
        if args.out:
            Path(args.out).write_text(text + "\n", encoding="utf-8")
        print(text)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
