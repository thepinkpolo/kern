//! Local quality gates: configured commands executed locally with bounded
//! timeouts, recorded as durable evidence and optionally required before a
//! task can be marked done.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::json;

use kern_core::config::{CheckGate, ProjectConfig};
use kern_core::ids::sha256_hex;
use kern_core::models::{AuditOutcome, CheckRun, CheckStatus, NewCheckRun};
use kern_core::paths::ProjectPaths;
use kern_core::{KernError, Result};
use kern_security::Redactor;
use kern_storage::Store;

use crate::args::CheckCommand;
use crate::util;

const SUMMARY_MAX_CHARS: usize = 1000;

struct GateExecution {
    status: CheckStatus,
    exit_code: Option<i32>,
    duration_ms: i64,
    raw_output: String,
}

#[derive(Debug, Serialize)]
struct CheckRunReport {
    task_id: Option<String>,
    session_id: Option<String>,
    passed: bool,
    gates: Vec<CheckRun>,
}

fn tail_chars(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        return value.to_string();
    }
    let skip = value
        .chars()
        .count()
        .saturating_sub(max_chars.saturating_sub(1));
    let mut out = String::from("\u{2026}");
    out.extend(value.chars().skip(skip));
    out
}

fn execute_gate(root: &Path, gate: &CheckGate, timeout: Duration) -> GateExecution {
    let started = Instant::now();
    let mut command = if cfg!(windows) {
        let mut command = Command::new("cmd");
        command.arg("/C").arg(&gate.command);
        command
    } else {
        let mut command = Command::new("sh");
        command.arg("-c").arg(&gate.command);
        command
    };
    command
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) => {
            return GateExecution {
                status: CheckStatus::Failed,
                exit_code: None,
                duration_ms: i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX),
                raw_output: format!("failed to start command: {err}"),
            };
        }
    };
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let stdout_reader = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        if let Some(pipe) = stdout.as_mut() {
            let _ = pipe.read_to_end(&mut buffer);
        }
        buffer
    });
    let stderr_reader = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        if let Some(pipe) = stderr.as_mut() {
            let _ = pipe.read_to_end(&mut buffer);
        }
        buffer
    });

    let mut timed_out = false;
    let mut spawn_wait_failed = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if started.elapsed() >= timeout {
                    timed_out = true;
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                spawn_wait_failed = true;
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let stdout = stdout_reader.join().unwrap_or_default();
    let stderr = stderr_reader.join().unwrap_or_default();
    let duration_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);

    let mut combined = stdout;
    if !combined.is_empty() && !stderr.is_empty() {
        combined.push(b'\n');
    }
    combined.extend_from_slice(&stderr);
    if timed_out {
        if !combined.is_empty() {
            combined.push(b'\n');
        }
        combined
            .extend_from_slice(format!("[kern] timed out after {}s", timeout.as_secs()).as_bytes());
    }
    let raw_output = String::from_utf8_lossy(&combined).into_owned();

    let (status, exit_code) = if timed_out {
        (CheckStatus::TimedOut, None)
    } else if spawn_wait_failed {
        (CheckStatus::Failed, None)
    } else {
        let passed = status.as_ref().is_some_and(|status| status.success());
        let exit_code = status.as_ref().and_then(|status| status.code());
        (
            if passed {
                CheckStatus::Passed
            } else {
                CheckStatus::Failed
            },
            exit_code,
        )
    };

    GateExecution {
        status,
        exit_code,
        duration_ms,
        raw_output,
    }
}

#[allow(clippy::too_many_arguments)]
fn run_gates(
    json: bool,
    project: &ProjectPaths,
    config: &ProjectConfig,
    store: &Store,
    redactor: &Redactor,
    gate_name: Option<&str>,
    task_id: Option<&str>,
    session_id: Option<&str>,
) -> Result<i32> {
    if let Some(task_id) = task_id {
        if store.get_task(task_id)?.is_none() {
            return Err(KernError::NotFound(format!("task `{task_id}`")));
        }
    }
    if let Some(session_id) = session_id {
        if store.get_session(session_id)?.is_none() {
            return Err(KernError::NotFound(format!("session `{session_id}`")));
        }
    }
    let gates: Vec<&CheckGate> = match gate_name.map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => vec![config
            .checks
            .gates
            .iter()
            .find(|gate| gate.name == name)
            .ok_or_else(|| KernError::NotFound(format!("check gate `{name}`")))?],
        None => {
            if config.checks.gates.is_empty() {
                return Err(KernError::InvalidInput(
                    "no quality gates configured; add [[checks.gates]] entries in .kern/config.toml"
                        .into(),
                ));
            }
            config.checks.gates.iter().collect()
        }
    };
    let timeout = Duration::from_secs(config.checks.timeout_seconds);
    let mut runs = Vec::new();
    for gate in gates {
        let execution = execute_gate(&project.root, gate, timeout);
        let redacted_command = redactor.redact(gate.command.trim()).text;
        let redacted_output = redactor.redact(&execution.raw_output).text;
        let output_digest = if execution.raw_output.is_empty() {
            None
        } else {
            Some(sha256_hex(execution.raw_output.as_bytes()))
        };
        let output_summary = {
            let trimmed = redacted_output.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(tail_chars(trimmed, SUMMARY_MAX_CHARS))
            }
        };
        let run = store.record_check_run(&NewCheckRun {
            gate: gate.name.trim().to_string(),
            command: redacted_command,
            status: execution.status,
            exit_code: execution.exit_code,
            duration_ms: execution.duration_ms,
            output_digest,
            output_summary,
            task_id: task_id.map(str::to_string),
            session_id: session_id.map(str::to_string),
        })?;
        let outcome = if run.status == CheckStatus::Passed {
            AuditOutcome::Info
        } else {
            AuditOutcome::Error
        };
        let audit_details = redactor.redact_json(&json!({
            "check_id": run.id,
            "gate": run.gate,
            "status": run.status.as_str(),
            "exit_code": run.exit_code,
            "duration_ms": run.duration_ms,
            "task_id": run.task_id,
            "session_id": run.session_id,
            "output_digest": run.output_digest,
        }));
        util::audit(
            store,
            session_id.or(Some("user")),
            "check.run",
            Some(&format!("{}:{}", run.gate, run.status)),
            outcome,
            audit_details,
            None,
        )?;
        runs.push(run);
    }
    let passed = runs.iter().all(|run| run.status == CheckStatus::Passed);
    let report = CheckRunReport {
        task_id: task_id.map(str::to_string),
        session_id: session_id.map(str::to_string),
        passed,
        gates: runs,
    };
    if json {
        util::print_json(&report)?;
    } else {
        for run in &report.gates {
            let exit = run
                .exit_code
                .map(|code| format!(", exit {code}"))
                .unwrap_or_default();
            println!(
                "[{}] {} ({} ms{exit}){}",
                run.status,
                run.gate,
                run.duration_ms,
                if run.task_id.is_some() {
                    " [task evidence]"
                } else {
                    ""
                }
            );
            if run.status != CheckStatus::Passed {
                if let Some(summary) = &run.output_summary {
                    for line in summary
                        .lines()
                        .rev()
                        .take(8)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                    {
                        println!("  {line}");
                    }
                }
            }
        }
        let passed_count = report
            .gates
            .iter()
            .filter(|run| run.status == CheckStatus::Passed)
            .count();
        println!(
            "Quality gates {}: {}/{} passed",
            if passed { "passed" } else { "failed" },
            passed_count,
            report.gates.len()
        );
    }
    Ok(if passed { 0 } else { 1 })
}

fn list_runs(
    json: bool,
    store: &Store,
    gate_name: Option<&str>,
    task_id: Option<&str>,
    limit: usize,
) -> Result<i32> {
    let runs = store.list_check_runs(gate_name, task_id, limit.clamp(1, 500))?;
    if json {
        util::print_json(&runs)?;
    } else if runs.is_empty() {
        println!("No check runs recorded.");
    } else {
        let rows: Vec<Vec<String>> = runs
            .iter()
            .map(|run| {
                vec![
                    run.id.to_string(),
                    run.ts.clone(),
                    run.gate.clone(),
                    run.status.to_string(),
                    run.exit_code
                        .map(|code| code.to_string())
                        .unwrap_or_else(|| "-".into()),
                    run.duration_ms.to_string(),
                    run.task_id.clone().unwrap_or_else(|| "-".into()),
                    util::truncate(&run.command, 40),
                ]
            })
            .collect();
        util::print_table(
            &[
                "ID", "TIME", "GATE", "STATUS", "EXIT", "MS", "TASK", "COMMAND",
            ],
            &rows,
        );
    }
    Ok(0)
}

pub fn cmd_check(json: bool, dir: Option<&Path>, command: CheckCommand) -> Result<i32> {
    let project = util::discover_project(dir)?;
    let config = kern_core::config::load_project_config(&project)?;
    let store = util::open_store(&project)?;
    let redactor = util::cli_redactor()?;
    match command {
        CheckCommand::Run {
            gate,
            task,
            session,
        } => run_gates(
            json,
            &project,
            &config,
            &store,
            &redactor,
            gate.as_deref(),
            task.as_deref(),
            session.as_deref(),
        ),
        CheckCommand::List { gate, task, limit } => {
            list_runs(json, &store, gate.as_deref(), task.as_deref(), limit)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate(command: &str) -> CheckGate {
        CheckGate {
            name: "test".into(),
            command: command.into(),
        }
    }

    #[test]
    fn executes_passing_failing_and_timed_out_commands() {
        let tmp = tempfile::tempdir().unwrap();
        let passed = execute_gate(tmp.path(), &gate("echo hello"), Duration::from_secs(10));
        assert_eq!(passed.status, CheckStatus::Passed);
        assert_eq!(passed.exit_code, Some(0));
        assert!(passed.raw_output.contains("hello"));

        let failed = execute_gate(tmp.path(), &gate("exit 3"), Duration::from_secs(10));
        assert_eq!(failed.status, CheckStatus::Failed);
        assert_eq!(failed.exit_code, Some(3));

        let slow = if cfg!(windows) {
            "ping -n 4 127.0.0.1 >nul"
        } else {
            "sleep 3"
        };
        let timed_out = execute_gate(tmp.path(), &gate(slow), Duration::from_millis(150));
        assert_eq!(timed_out.status, CheckStatus::TimedOut);
        assert!(timed_out.raw_output.contains("timed out"));
    }
}
