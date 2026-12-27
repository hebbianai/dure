//! The managed Claude hook as Claude runs it: a non-zero exit is what Claude
//! shows as a failed hook. Each run has a disposable HOME and DURE_HOME, and
//! its report goes to a fixture runtime's broker, never a live Host.

#[path = "../src/fixture_executable.rs"]
mod fixture_executable;

use std::{
    io::Write,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

use fixture_executable::write_fixture_executable;

/// Claude's own limit for the managed hook, for every event but SessionStart.
const CLAUDE_HOOK_TIMEOUT: Duration = Duration::from_secs(dure_app::CLAUDE_HOOK_TIMEOUT_SECONDS_V1);
const FENCE: [(&str, &str); 7] = [
    ("HMUX_SESSION_ID", "fixture-session"),
    ("HMUX_WORKSPACE_ID", "fixture-workspace"),
    ("HMUX_RUNNER_PRINCIPAL", "fixture-principal"),
    ("HMUX_RUNNER_INSTANCE", "fixture-runner"),
    ("HMUX_CHANNEL_EPOCH", "1"),
    ("HMUX_HOST_INSTANCE_ID", "fixture-host"),
    ("HMUX_TERMINAL_EPOCH", "fixture-terminal"),
];
const APPLIED: &str = r#"{"state":"completed","payload":"applied"}"#;
const REFUSED: &str = r#"{"state":"refused","payload":{"code":"hmux_agent_state_report_source_mismatch","message":"moved"}}"#;

/// How the hook is published: whether it names a runtime, and how that
/// runtime's broker answers, `answer` after `delay`.
#[derive(Clone, Copy)]
enum Runtime {
    Unnamed,
    Missing,
    Broker {
        delay: Duration,
        answer: &'static str,
    },
}

const ANSWERING: Runtime = Runtime::Broker {
    delay: Duration::ZERO,
    answer: APPLIED,
};

/// A broker that records the event it was handed in `record`, then answers.
fn fake_runtime(directory: &Path, delay: Duration, answer: &str) -> (PathBuf, PathBuf) {
    let runtime = directory.join("hmux-runtime");
    let record = directory.join("reported-events");
    write_fixture_executable(
        &runtime,
        format!(
            r#"#!/usr/bin/env python3
import json, sys, time
assert sys.argv[1:] == ["--no-autostart", "internal-hmux-managed-agent-state-report"], sys.argv
size = int.from_bytes(sys.stdin.buffer.read(4), "big")
request = json.loads(sys.stdin.buffer.read(size))
open({record}, "a").write(request["claudeHook"]["event"]["hook_event_name"] + "\n")
time.sleep({delay})
body = {answer}.encode()
sys.stdout.buffer.write(len(body).to_bytes(4, "big") + body)
"#,
            record = serde_json::to_string(&record).unwrap(),
            delay = delay.as_secs_f64(),
            answer = serde_json::to_string(answer).unwrap(),
        ),
    );
    (runtime, record)
}

struct Run {
    output: Output,
    elapsed: Duration,
    /// The events the broker was handed.
    reported: Vec<String>,
}

/// Runs the hook once for a Stop; with `hold_input` stdin is never closed, as
/// if the caller never finished writing the event.
fn run_hook(runtime: Runtime, hold_input: bool) -> Run {
    run_hook_for("Stop", "", runtime, hold_input)
}

fn run_hook_for(event: &str, source: &str, runtime: Runtime, hold_input: bool) -> Run {
    let scope = tempfile::tempdir().unwrap();
    let (home, dure) = (scope.path().join("home"), scope.path().join("dure"));
    for directory in [&home, &dure] {
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(directory)
            .unwrap();
    }
    let mut command = Command::new(env!("CARGO_BIN_EXE_dure-control-plane"));
    command
        .arg("managed-claude-hook")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &home)
        .env("DURE_HOME", &dure)
        .env("HMUX_DISCOVERY_ROOT", scope.path().join("discovery"))
        .envs(FENCE)
        .current_dir(scope.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let record = match runtime {
        Runtime::Unnamed => None,
        Runtime::Missing => {
            command.env(
                "DURE_HMUX_RUNTIME_EXECUTABLE",
                scope.path().join("missing-runtime"),
            );
            None
        }
        Runtime::Broker { delay, answer } => {
            let (runtime, record) = fake_runtime(scope.path(), delay, answer);
            command.env("DURE_HMUX_RUNTIME_EXECUTABLE", runtime);
            Some(record)
        }
    };
    let started = Instant::now();
    let mut child = command.spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let held = if hold_input {
        Some(input)
    } else {
        let report = serde_json::json!({
            "hook_event_name": event, "source": source, "trigger": source, "session_id": "fixture-conversation",
            "prompt_id": "fixture-prompt-0001", "background_tasks": [], "session_crons": [],
        });
        if source == "broken" {
            input.write_all(b"{").unwrap();
        } else {
            input.write_all(report.to_string().as_bytes()).unwrap();
        }
        // Closing stdin ends the event, as Claude does.
        drop(input);
        None
    };
    let output = child.wait_with_output().unwrap();
    let elapsed = started.elapsed();
    drop(held);
    let reported = record
        .and_then(|record| std::fs::read_to_string(record).ok())
        .map(|events| events.lines().map(str::to_owned).collect())
        .unwrap_or_default();
    Run {
        output,
        elapsed,
        reported,
    }
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Claude sees no failed hook, and the stderr diagnostic names why.
fn assert_degraded(run: &Run, code: &str) {
    assert!(run.output.status.success(), "{}", stderr(&run.output));
    assert!(
        stderr(&run.output).contains(code),
        "{}",
        stderr(&run.output)
    );
    assert!(run.output.stdout.is_empty());
    assert!(run.elapsed < CLAUDE_HOOK_TIMEOUT, "{:?}", run.elapsed);
}

/// Claude shows a failed hook naming the misconfiguration.
fn assert_failed(run: &Run, code: &str) {
    assert!(!run.output.status.success(), "{}", stderr(&run.output));
    assert!(
        stderr(&run.output).contains(code),
        "{}",
        stderr(&run.output)
    );
    assert!(run.elapsed < CLAUDE_HOOK_TIMEOUT, "{:?}", run.elapsed);
}

#[test]
fn a_stop_the_broker_takes_is_reported_once() {
    let run = run_hook(ANSWERING, false);
    assert!(run.output.status.success(), "{}", stderr(&run.output));
    assert!(run.output.stderr.is_empty(), "{}", stderr(&run.output));
    assert_eq!(run.reported, ["Stop"]);
}

#[test]
fn a_stop_the_broker_confirms_too_late_is_not_a_failed_hook_and_the_broker_holds_it() {
    // #822: a loaded machine answered after the 2.4 s budget, and Claude showed
    // "Stop hook failed" for a report that had already been received.
    let run = run_hook(
        Runtime::Broker {
            delay: Duration::from_secs(5),
            answer: APPLIED,
        },
        false,
    );
    assert_degraded(&run, "managed_hook_report_timeout");
    assert_eq!(run.reported, ["Stop"]);
}

#[test]
fn a_session_start_waits_for_a_broker_that_a_stop_would_not_wait_for() {
    // #3458: Claude reports its start once. A resumed Claude whose report was
    // given up on never got the messages that waited for it.
    let delay = Duration::from_secs(5);
    let run = run_hook_for(
        "SessionStart",
        "resume",
        Runtime::Broker {
            delay,
            answer: APPLIED,
        },
        false,
    );
    assert!(run.output.status.success(), "{}", stderr(&run.output));
    assert!(run.output.stderr.is_empty(), "{}", stderr(&run.output));
    assert!(run.elapsed >= delay, "{:?}", run.elapsed);
    assert_eq!(run.reported, ["SessionStart"]);

    // A compaction reports a start too, but can come inside a turn.
    let compacted = run_hook_for(
        "SessionStart",
        "compact",
        Runtime::Broker {
            delay,
            answer: APPLIED,
        },
        false,
    );
    assert!(compacted.elapsed < delay, "{:?}", compacted.elapsed);
    assert_degraded(&compacted, "managed_hook_report_timeout");
}

#[test]
fn a_report_the_host_did_not_take_is_not_a_failed_hook() {
    let run = run_hook(
        Runtime::Broker {
            delay: Duration::ZERO,
            answer: REFUSED,
        },
        false,
    );
    assert_degraded(&run, "managed_hook_report_not_applied");
}

#[test]
fn a_runtime_that_cannot_run_is_not_a_failed_hook() {
    let run = run_hook(Runtime::Missing, false);
    assert_degraded(&run, "managed_hook_report_unavailable");
}

#[test]
fn a_hook_that_names_no_runtime_is_a_failed_hook() {
    let run = run_hook(Runtime::Unnamed, false);
    assert_failed(&run, "managed_hook_runtime_missing");
}

#[test]
fn input_that_never_arrives_is_still_a_failed_hook() {
    let run = run_hook(ANSWERING, true);
    assert_failed(&run, "managed_hook_input_unavailable");
    assert!(run.reported.is_empty());
}

#[test]
fn pre_compact_without_a_readable_summary_is_silent_even_for_a_slow_host() {
    for (source, runtime) in [
        ("auto", ANSWERING),
        ("manual", Runtime::Unnamed),
        ("manual", Runtime::Missing),
        ("broken", ANSWERING),
        (
            "auto",
            Runtime::Broker {
                delay: Duration::from_secs(5),
                answer: REFUSED,
            },
        ),
    ] {
        let run = run_hook_for("PreCompact", source, runtime, false);
        assert!(run.output.status.success(), "{}", stderr(&run.output));
        assert!(run.output.stdout.is_empty() && run.output.stderr.is_empty());
        assert!(run.elapsed < Duration::from_secs(1), "{:?}", run.elapsed);
        if source == "auto" {
            assert_eq!(run.reported, ["PreCompact"]);
        }
    }
}

#[path = "../../../../src-tauri/src/managed_hook_rendering.rs"]
mod managed_hook_rendering;

#[test]
fn all_three_pre_compact_hooks_only_ask_after_a_long_summary() {
    use serde_json::json;
    let instruction = include_str!("../../resources/claude-compact-instruction.txt").trim();
    assert!(!instruction.is_empty() && instruction.chars().count() < 10_000);
    let summary = |n| {
        json!({"type":"user", "sessionId":"current", "isCompactSummary":true,
        "message":{"role":"user", "content":"가".repeat(n)}})
        .to_string()
    };
    let long = summary(100_001);
    let exact = summary(100_000);
    let old = format!("{long}\n{exact}\n");
    let broken = format!("{long}\n{{\"isCompactSummary\":");
    let far = format!(
        "{long}\n{}",
        json!({"type":"assistant","message":{"content":"x".repeat(5*1024*1024)}})
    );
    let other = long.replace("current", "other");
    let tail = format!(
        "{long}\n{}\n",
        json!({"type":"assistant","message":{"content":"y".repeat(80_000)}})
    );
    let blocks = json!({"type":"user","isCompactSummary":true,"message":{"content":[
        {"type":"text","text":"👋".repeat(100_001)}]}})
    .to_string();
    let cases = [
        ("automatic", long.as_str(), json!({}), true),
        (
            "manual",
            &tail,
            json!({"trigger":"manual","custom_instructions":""}),
            true,
        ),
        ("blocks", &blocks, json!({}), true),
        ("exact", &exact, json!({}), false),
        ("latest", &old, json!({}), false),
        (
            "own words",
            &long,
            json!({"custom_instructions":"keep this"}),
            false,
        ),
        ("spaces", &long, json!({"custom_instructions":" "}), false),
        (
            "invalid instructions",
            &long,
            json!({"custom_instructions":false}),
            false,
        ),
        ("child", &long, json!({"agent_id":"sub"}), false),
        ("other session", &other, json!({}), false),
        (
            "no flag",
            r#"{"type":"user","message":{"content":"ordinary"}}"#,
            json!({}),
            false,
        ),
        ("broken", &broken, json!({}), false),
        ("over budget", &far, json!({}), false),
        (
            "unreadable",
            "",
            json!({"transcript_path":"/nonexistent/record"}),
            false,
        ),
        ("refused", &long, json!({}), false),
    ];
    let scope = tempfile::tempdir().unwrap();
    let root = scope.path();
    let transcript = root.join("current.jsonl");
    for (case, record, extra, ask) in cases {
        std::fs::write(&transcript, record).unwrap();
        let (runtime, _) = fake_runtime(
            root,
            Duration::ZERO,
            if case == "refused" { REFUSED } else { APPLIED },
        );
        let mut event = json!({"hook_event_name":"PreCompact","session_id":"current","trigger":"auto",
            "custom_instructions":null, "transcript_path":transcript});
        event
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        for form in ["native", "python", "remote"] {
            let mut command = if form == "native" {
                let mut command = Command::new(env!("CARGO_BIN_EXE_dure-control-plane"));
                command.arg("managed-claude-hook");
                command
            } else {
                let hook = root.join(if form == "remote" {
                    "remote-exact.py"
                } else {
                    "managed-claude-hook.py"
                });
                let rendered = managed_hook_rendering::render_managed_provider_hook_script(
                    runtime.to_str().unwrap(),
                )
                .unwrap();
                write_fixture_executable(&hook, String::from_utf8(rendered).unwrap());
                let mut command = if form == "remote" {
                    Command::new(hook)
                } else {
                    let mut python = Command::new("python3");
                    python.arg(hook);
                    python
                };
                command.args(["claude", "--managed-direct", "--terminal-events"]);
                command
            };
            let started = Instant::now();
            let mut child = command
                .env_clear()
                .envs(FENCE)
                .env("HOME", root)
                .env("DURE_HOME", root)
                .env("HMUX_DISCOVERY_ROOT", root.join("discovery"))
                .env("PATH", "/usr/bin:/bin")
                .env("DURE_HMUX_RUNTIME_EXECUTABLE", &runtime)
                .current_dir(root)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(event.to_string().as_bytes())
                .unwrap();
            let output = child.wait_with_output().unwrap();
            assert_eq!(output.status.code(), Some(0), "{case} {form}");
            assert!(
                output.stderr.is_empty(),
                "{case} {form}: {}",
                stderr(&output)
            );
            assert_eq!(
                String::from_utf8(output.stdout).unwrap(),
                if ask {
                    format!("{instruction}\n")
                } else {
                    String::new()
                },
                "{case} {form}"
            );
            assert!(started.elapsed() < Duration::from_secs(1), "{case} {form}");
        }
    }
}
