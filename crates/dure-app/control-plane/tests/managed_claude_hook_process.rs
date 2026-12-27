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
            "hook_event_name": event, "source": source, "session_id": "fixture-conversation",
            "prompt_id": "fixture-prompt-0001", "background_tasks": [], "session_crons": [],
        });
        input.write_all(report.to_string().as_bytes()).unwrap();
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

const DROPPED: &str = r#"{"state":"completed","payload":"dropped_exited"}"#;

/// Runs the hook once for `event` with a runtime that answers the report with
/// `answer`, and as the wait that may follow it records what it was started as
/// and handed, and prints `ANSWERS`. Returns the hook's output and that record.
fn run_asking_hook(event: &serde_json::Value, answer: &str) -> (Output, u32, Vec<String>) {
    let scope = tempfile::tempdir().unwrap();
    let runtime = scope.path().join("hmux-runtime");
    let record = scope.path().join("runs");
    write_fixture_executable(
        &runtime,
        format!(
            r#"#!/usr/bin/env python3
import json, os, sys
run = {{"arguments": sys.argv[1:], "process": os.getpid(), "parent": os.getppid()}}
size = int.from_bytes(sys.stdin.buffer.read(4), "big")
run["request"] = json.loads(sys.stdin.buffer.read(size))
run["input_ends"] = sys.stdin.buffer.read() == b""
open({record}, "a").write(json.dumps(run) + "\n")
if sys.argv[2] == "internal-hmux-managed-question-wait":
    print("ANSWERS")
else:
    body = {answer}.encode()
    sys.stdout.buffer.write(len(body).to_bytes(4, "big") + body)
"#,
            record = serde_json::to_string(&record).unwrap(),
            answer = serde_json::to_string(answer).unwrap(),
        ),
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_dure-control-plane"))
        .arg("managed-claude-hook")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", scope.path())
        .env("DURE_HOME", scope.path().join("dure"))
        .env("HMUX_DISCOVERY_ROOT", scope.path().join("discovery"))
        .env("DURE_HMUX_RUNTIME_EXECUTABLE", &runtime)
        .envs(FENCE)
        .current_dir(scope.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let process = child.id();
    let mut input = child.stdin.take().unwrap();
    input.write_all(event.to_string().as_bytes()).unwrap();
    drop(input);
    let output = child.wait_with_output().unwrap();
    let runs = std::fs::read_to_string(&record).unwrap();
    (output, process, runs.lines().map(str::to_owned).collect())
}

fn asked_question() -> serde_json::Value {
    serde_json::json!({
        "hook_event_name": "PermissionRequest",
        "session_id": "fixture-conversation",
        "tool_name": "AskUserQuestion",
        "tool_input": { "questions": [{
            "question": "Which?",
            "header": "Choice",
            "options": [{ "label": "One" }, { "label": "Two" }],
            "multiSelect": false,
        }] },
    })
}

#[test]
fn the_hook_of_a_question_goes_on_as_the_wait_for_exactly_its_report() {
    let event = asked_question();
    let (output, process, runs) = run_asking_hook(&event, APPLIED);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(output.stderr.is_empty(), "{}", stderr(&output));
    // What the wait prints is the hook's own output.
    assert_eq!(output.stdout, b"ANSWERS\n");

    let runs: Vec<serde_json::Value> = runs
        .iter()
        .map(|run| serde_json::from_str(run).unwrap())
        .collect();
    let [report, wait] = &runs[..] else {
        panic!("one report and one wait: {runs:?}");
    };
    // The process Claude started waits itself, and no other beside it.
    assert_eq!(wait["process"], process);
    assert_eq!(wait["parent"], std::process::id());
    assert_eq!(
        wait["arguments"],
        serde_json::json!(["--no-autostart", "internal-hmux-managed-question-wait"])
    );
    assert_eq!(wait["input_ends"], true);
    let reported = &report["request"];
    assert_eq!(reported["claudeHook"]["event"], event);
    assert_eq!(
        wait["request"],
        serde_json::json!({
            "schema": "hmux-managed-question-wait-v1",
            "expectedFence": reported["expectedFence"],
            "sourceSequence": reported["claudeHook"]["sourceSequence"],
            "event": event,
        })
    );
}

#[test]
fn a_hook_with_nothing_to_wait_for_ends_with_its_report() {
    let asked = asked_question();
    let with = |field: &str, value: serde_json::Value| {
        let mut event = asked.clone();
        event[field] = value;
        event
    };
    let mut previewed = asked.clone();
    previewed["tool_input"]["questions"][0]["options"][0]["preview"] = "mockup".into();
    for (event, answer) in [
        (with("tool_name", "Bash".into()), APPLIED),
        (with("hook_event_name", "PreToolUse".into()), APPLIED),
        (previewed, APPLIED),
        (asked.clone(), REFUSED),
        (asked.clone(), DROPPED),
        (asked.clone(), "{}"),
        (asked.clone(), "not JSON"),
    ] {
        let (output, _, runs) = run_asking_hook(&event, answer);
        assert!(output.status.success(), "{}", stderr(&output));
        assert!(output.stdout.is_empty(), "{answer}: {event}");
        assert_eq!(runs.len(), 1, "{answer}: {event}");
    }
}
