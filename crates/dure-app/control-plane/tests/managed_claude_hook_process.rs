//! The managed Claude hook as Claude runs it: a non-zero exit is what Claude
//! shows as a failed hook. Each run has a disposable HOME and DURE_HOME, and
//! its report goes to a fixture runtime's broker, never a live Host.

#[path = "../src/fixture_executable.rs"]
pub mod fixture_executable;

use std::{
    io::Write,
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
#[cfg(unix)]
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
open({record}, "a").write(request["claudeHook"]["event"].get("hook_event_name", "<missing>") + "\n")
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
    let report = serde_json::json!({
        "hook_event_name": event, "source": source, "session_id": "fixture-conversation",
        "prompt_id": "fixture-prompt-0001", "background_tasks": [], "session_crons": [],
    });
    run_raw_hook(runtime, hold_input, report.to_string().as_bytes())
}

fn run_raw_hook(runtime: Runtime, hold_input: bool, report: &[u8]) -> Run {
    let scope = tempfile::tempdir().unwrap();
    let (home, dure) = (scope.path().join("home"), scope.path().join("dure"));
    for directory in [&home, &dure] {
        dure_private_files::create_private_directory(directory).unwrap();
    }
    let mut command = Command::new(env!("CARGO_BIN_EXE_dure-control-plane"));
    command
        .arg("managed-claude-hook")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &home)
        .env("USERPROFILE", &home)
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
        input.write_all(report).unwrap();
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
fn invalid_input_still_fails_with_the_lost_report_diagnostic() {
    let mut oversized =
        br#"{"hook_event_name":"PermissionRequest","tool_name":"Write","tool_input":{"content":""#
            .to_vec();
    let suffix = br#""}}"#;
    oversized.resize(8 * 1024 * 1024 + 1 - suffix.len(), b'x');
    oversized.extend_from_slice(suffix);
    for (name, raw) in [
        ("empty", b"".as_slice()),
        ("invalid", b"{"),
        ("cut off", br#"{"hook_event_name":"PermissionRequest","#),
        ("unquoted", b"PreCompact"),
        ("oversized", oversized.as_slice()),
    ] {
        let run = run_raw_hook(ANSWERING, false, raw);
        assert_eq!(run.output.status.code(), Some(1), "{name}");
        assert_eq!(
            stderr(&run.output),
            "dure-control-plane: managed_hook_input_invalid\n",
            "{name}"
        );
        assert!(
            run.output.stdout.is_empty() && run.reported.is_empty(),
            "{name}"
        );
    }
}

// The brokers below are Python scripts, which Windows doesn't start as programs.
#[cfg(unix)]
#[test]
fn a_nameless_object_still_reaches_the_broker() {
    let run = run_raw_hook(
        ANSWERING,
        false,
        br#"{"session_id":"fixture-conversation"}"#,
    );
    assert_eq!(run.reported, ["<missing>"]);
    assert_eq!(run.output.status.code(), Some(0));
    assert!(run.output.stdout.is_empty() && run.output.stderr.is_empty());
}

#[cfg(unix)]
#[test]
fn a_stop_the_broker_takes_is_reported_once() {
    let run = run_hook(ANSWERING, false);
    assert!(run.output.status.success(), "{}", stderr(&run.output));
    assert!(run.output.stderr.is_empty(), "{}", stderr(&run.output));
    assert_eq!(run.reported, ["Stop"]);
}

#[cfg(unix)]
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

#[cfg(unix)]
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

#[cfg(unix)]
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

#[cfg(unix)]
const DROPPED: &str = r#"{"state":"completed","payload":"dropped_exited"}"#;

/// Runs the hook once for `event` with a runtime that answers the report with
/// `answer`, and as the wait that may follow it records what it was started as
/// and handed, and prints `ANSWERS`. Returns the hook's output and that record.
#[cfg(unix)]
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

#[cfg(unix)]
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

#[cfg(unix)]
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

#[cfg(unix)]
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

#[cfg(unix)]
#[path = "../../../../src-tauri/src/managed_hook_rendering.rs"]
mod managed_hook_rendering;

#[test]
fn existing_claude_settings_still_load_without_pre_compact() {
    let mut settings = dure_app::claude_managed_hook_settings_v1("/managed/hook.sh");
    let hook = settings["hooks"]
        .as_object_mut()
        .unwrap()
        .remove("PreCompact")
        .unwrap();
    assert!(
        hook[0]["hooks"][0]["timeout"].as_u64().unwrap() * 1000
            > dure_app::CLAUDE_PRE_COMPACT_SEARCH_MS_V1
    );
    let old = dure_provider_profile::claude_settings::read(&settings.to_string()).unwrap();
    assert_eq!(old["hooks"], settings["hooks"]);
}

#[cfg(unix)]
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
    let broken =
        format!("{long}\n{{\"isCompactSummary\":true,}}\nordinary\n{{\"isCompactSummary\":");
    let sidechain = format!(
        "{long}\n{}",
        r#"{"type":"user","isCompactSummary":true,"isSidechain":true,"message":{"content":"short"}}"#
    );
    let invalid_text = format!(
        "{long}\n{}",
        r#"{"type":"user","isCompactSummary":true,"message":{"content":"\ud83d"}}"#
    );
    let invalid_long = long.replace("가\"", r#"\ud83d""#);
    // Put the middle of the key exactly one part from EOF.
    let split = format!(
        "{long}\n{}",
        "x".repeat(1024 * 1024 - (long.len() - long.find("isCompactSummary").unwrap() - 5) - 1)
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
        ("hanging broker", long.as_str(), json!({}), true),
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
        ("damaged and partial lines", &broken, json!({}), true),
        ("split key", &split, json!({}), true),
        ("missing instructions", &long, json!({}), false),
        ("broken input", &long, json!({}), false),
        ("unknown trigger", &long, json!({"trigger":"other"}), false),
        ("unreadable newest summary", &invalid_text, json!({}), false),
        ("unreadable long summary", &invalid_long, json!({}), false),
        ("child summary", &sidechain, json!({}), true),
        (
            "unreadable",
            "",
            json!({"transcript_path":"/nonexistent/record"}),
            false,
        ),
        ("without Host", &long, json!({}), true),
    ];
    let scope = tempfile::tempdir().unwrap();
    let root = scope.path();
    let transcript = root.join("current.jsonl");
    let runtime = root.join("hmux-runtime");
    write_fixture_executable(
        &runtime,
        // Withhold even the first read until the hook exits. The fallback
        // outlasts Claude's deadline but keeps a regression from hanging CI.
        r#"#!/bin/sh
i=0
while [ -f hold-broker ] && [ "$i" -lt 50 ]; do
    sleep 0.1
    i=$((i + 1))
done
cat > frame && mv frame broker-started
exit 1
"#,
    );
    let hook = root.join("managed-claude-hook.py");
    let rendered =
        managed_hook_rendering::render_managed_provider_hook_script(runtime.to_str().unwrap())
            .unwrap();
    write_fixture_executable(&hook, rendered);
    // The first tool after PreCompact must reach the Host even if another
    // tool was reported less than a minute earlier.
    use sha2::{Digest, Sha256};
    let stamps = root.join("hook-throttle");
    dure_private_files::create_private_directory(&stamps).unwrap();
    for (case, record, extra, ask) in cases {
        std::fs::write(&transcript, record).unwrap();
        let mut event = json!({"hook_event_name":"PreCompact","session_id":"current","trigger":"auto",
            "custom_instructions":null, "transcript_path":transcript});
        event
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        if case == "missing instructions" {
            event.as_object_mut().unwrap().remove("custom_instructions");
        }
        let input = if case == "broken input" {
            r#"{"hook_event_name":"PreCompact","#.to_owned()
        } else {
            event.to_string()
        };
        for form in ["native", "python", "remote"] {
            let stamp = stamps.join(if form == "native" {
                format!("pretooluse-{:x}.stamp", Sha256::digest(b"current"))
            } else {
                "pretooluse-fixture-session.stamp".to_owned()
            });
            std::fs::write(&stamp, b"prior").unwrap();
            let mut command = if form == "native" {
                let mut command = Command::new(env!("CARGO_BIN_EXE_dure-control-plane"));
                command.arg("managed-claude-hook");
                command
            } else {
                let mut command = if form == "remote" {
                    Command::new(&hook)
                } else {
                    let mut python = Command::new("python3");
                    python.arg(&hook);
                    python
                };
                command.args(["claude", "--managed-direct", "--terminal-events"]);
                command
            };
            command.env_clear();
            if case != "without Host" {
                command
                    .envs(FENCE)
                    .env("DURE_HMUX_RUNTIME_EXECUTABLE", &runtime);
            }
            let hold = root.join("hold-broker");
            if case == "hanging broker" {
                std::fs::write(&hold, b"").unwrap();
            }
            let started = Instant::now();
            let mut child = command
                .env("HOME", root)
                .env("DURE_HOME", root)
                .env("HMUX_DISCOVERY_ROOT", root.join("discovery"))
                .env("PATH", "/usr/bin:/bin")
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
                .write_all(input.as_bytes())
                .unwrap();
            let output = child.wait_with_output().unwrap();
            if case == "hanging broker" {
                let elapsed = started.elapsed();
                std::fs::remove_file(&hold).unwrap();
                assert!(elapsed < CLAUDE_HOOK_TIMEOUT, "{form}: {elapsed:?}");
            }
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
            let frame = root.join("broker-started");
            if matches!(
                case,
                "without Host" | "broken input" | "child" | "unknown trigger"
            ) {
                assert!(!frame.exists(), "{case} {form}");
                assert!(stamp.exists(), "{case} {form}");
            } else {
                let started = Instant::now();
                while !frame.exists() && started.elapsed() < Duration::from_secs(2) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                assert!(frame.exists(), "{case} {form}");
                assert!(!stamp.exists(), "{case} {form}");
                let bytes = std::fs::read(&frame).unwrap();
                let body = String::from_utf8_lossy(&bytes);
                assert!(
                    body.contains("PreCompact")
                        && body.contains(event["trigger"].as_str().unwrap()),
                    "{body}"
                );
                assert!(!body.contains("transcript_path") && !body.contains("custom_instructions"));
                std::fs::remove_file(frame).unwrap();
            }
        }
    }
}
