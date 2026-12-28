//! The hook hands each event to the broker of the runtime its publication
//! names (#1277). A fake runtime records what reached it and answers as the
//! broker does.

use super::*;
use crate::fixture_executable::write_fixture_executable;
use std::fs;

/// A runtime whose state-report broker appends each request to `record`, one
/// line each, and answers `response`.
fn fake_runtime(directory: &Path, response: Value) -> (PathBuf, PathBuf) {
    let runtime = directory.join("hmux-runtime");
    let record = directory.join("requests.jsonl");
    let answer = directory.join("response.json");
    fs::write(&answer, serde_json::to_vec(&response).unwrap()).unwrap();
    write_fixture_executable(
        &runtime,
        format!(
            r#"#!/usr/bin/env python3
import sys
assert sys.argv[1:] == ["--no-autostart", "internal-hmux-managed-agent-state-report"], sys.argv
size = int.from_bytes(sys.stdin.buffer.read(4), "big")
open({record}, "ab").write(sys.stdin.buffer.read(size) + b"\n")
body = open({answer}, "rb").read()
sys.stdout.buffer.write(len(body).to_bytes(4, "big") + body)
"#,
            record = serde_json::to_string(&record).unwrap(),
            answer = serde_json::to_string(&answer).unwrap(),
        ),
    );
    (runtime, record)
}

fn requests(record: &Path) -> Vec<Value> {
    fs::read_to_string(record)
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn applied() -> Value {
    serde_json::json!({ "state": "completed", "payload": "applied" })
}

/// Reports `event` from the generation whose terminal epoch is `epoch`,
/// keeping stamps under `root`.
async fn report_in(
    runtime: &Path,
    root: Option<PathBuf>,
    epoch: &str,
    event: &Value,
) -> Result<(), HookFailure> {
    let mut environment = environment();
    environment.insert("HMUX_TERMINAL_EPOCH".into(), epoch.into());
    report_to_broker(
        runtime.to_path_buf(),
        root,
        session_fence(&environment).unwrap(),
        17,
        Some(4242),
        serde_json::to_vec(event).unwrap(),
    )
    .await
    .map(drop)
}

async fn report(runtime: PathBuf, event: &Value) -> Result<(), HookFailure> {
    report_in(&runtime, None, "fixture-id", event).await
}

fn hook_event(name: &str) -> Value {
    serde_json::json!({
        "hook_event_name": name, "session_id": "conversation", "prompt": "fixture-prompt",
    })
}

/// The event goes to the broker as Claude delivered it, with its place in the
/// source order, the Claude process that ran the hook and the exact fence.
#[tokio::test]
async fn a_hook_with_a_runtime_hands_the_event_to_the_broker() {
    let directory = tempfile::tempdir().unwrap();
    let (runtime, record) = fake_runtime(
        directory.path(),
        serde_json::json!({ "state": "completed", "payload": "applied", "reportedConversationId": "c1" }),
    );
    let event = serde_json::json!({
        "hook_event_name": "SessionStart",
        "session_id": "c1",
        "source": "startup",
        "transcript_path": "/fixture/c1.jsonl",
    });

    assert_eq!(report(runtime, &event).await, Ok(()));
    let request = requests(&record).pop().unwrap();
    assert_eq!(request["schema"], "hmux-managed-agent-state-report-v1");
    assert_eq!(request["claudeHook"]["event"], event);
    assert_eq!(request["claudeHook"]["sourceSequence"], "17");
    assert_eq!(request["announcedByProcess"], 4242);
    assert_eq!(request["expectedFence"]["session_id"], "fixture-id");
    // As the script hook sends it.
    assert_eq!(request["expectedFence"]["channel_epoch"], "1");
}

/// A PreToolUse reported moments ago for the same conversation needs no
/// second report, but only within one generation; every other event is
/// reported each time, a prompt with its text.
#[tokio::test]
async fn only_tool_reports_coalesce_and_only_in_one_generation() {
    let directory = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let (runtime, record) = fake_runtime(directory.path(), applied());
    let events = [
        ("SessionStart", "epoch-1"),
        ("UserPromptSubmit", "epoch-1"),
        ("PreToolUse", "epoch-1"),
        ("PreToolUse", "epoch-1"),
        // A report besides a tool call ends the coalescing (below), so the
        // next generation's tool call comes before the Stop.
        ("PreToolUse", "epoch-2"),
        ("Stop", "epoch-2"),
    ];
    for (event, epoch) in events {
        report_in(
            &runtime,
            Some(state.path().into()),
            epoch,
            &hook_event(event),
        )
        .await
        .unwrap();
    }

    let reported = requests(&record);
    let events: Vec<_> = reported
        .iter()
        .map(|request| {
            let event = &request["claudeHook"]["event"];
            (
                event["hook_event_name"].as_str().unwrap().to_owned(),
                request["expectedFence"]["terminal_epoch"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
            )
        })
        .collect();
    assert_eq!(
        events,
        [
            ("SessionStart", "epoch-1"),
            ("UserPromptSubmit", "epoch-1"),
            ("PreToolUse", "epoch-1"),
            ("PreToolUse", "epoch-2"),
            ("Stop", "epoch-2"),
        ]
        .map(|(event, epoch)| (event.to_owned(), epoch.to_owned()))
    );
    assert_eq!(
        reported[1]["claudeHook"]["event"]["prompt"],
        "fixture-prompt"
    );
}

/// A turn its Stop hook keeps going: the tool call after the Stop reports,
/// though the turn's last one was reported moments before.
#[tokio::test]
async fn the_turns_stop_ends_the_coalescing_of_its_tool_calls() {
    let directory = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let (runtime, record) = fake_runtime(directory.path(), applied());
    for event in [
        "PreToolUse",
        "PreToolUse",
        "Stop",
        "PreToolUse",
        "PreToolUse",
    ] {
        report_in(
            &runtime,
            Some(state.path().into()),
            "epoch-1",
            &hook_event(event),
        )
        .await
        .unwrap();
    }
    let events: Vec<_> = requests(&record)
        .iter()
        .map(|request| request["claudeHook"]["event"]["hook_event_name"].clone())
        .collect();
    assert_eq!(events, ["PreToolUse", "Stop", "PreToolUse"]);
}

/// A stamp is written only after the Host took the report, and a hook with
/// no stamp root reports every tool call.
#[tokio::test]
async fn a_refused_report_or_no_stamp_root_suppresses_no_later_report() {
    let directory = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let (refusing, _) = fake_runtime(
        directory.path(),
        serde_json::json!({
            "state": "refused",
            "payload": { "code": "hmux_agent_state_report_source_mismatch", "message": "moved" },
        }),
    );
    assert_eq!(
        report_in(
            &refusing,
            Some(state.path().into()),
            "epoch-1",
            &hook_event("PreToolUse")
        )
        .await,
        Err(HookFailure::NotApplied)
    );
    assert!(!state.path().join("hook-throttle").exists());

    let accepting = tempfile::tempdir().unwrap();
    let (runtime, record) = fake_runtime(accepting.path(), applied());
    for _ in 0..2 {
        report_in(&runtime, None, "epoch-1", &hook_event("PreToolUse"))
            .await
            .unwrap();
    }
    assert_eq!(requests(&record).len(), 2);
    assert!(!state.path().join("hook-throttle").exists());
}

/// A Host that no longer runs the event's generation is nothing the person
/// can act on: the hook still succeeds and names why on stderr.
#[tokio::test]
async fn a_report_the_host_did_not_take_degrades() {
    let directory = tempfile::tempdir().unwrap();
    let (runtime, _) = fake_runtime(
        directory.path(),
        serde_json::json!({
            "state": "refused",
            "payload": { "code": "hmux_agent_state_report_source_mismatch", "message": "moved" },
        }),
    );
    let event = serde_json::json!({ "hook_event_name": "Stop", "session_id": "c1" });

    let refused = report(runtime, &event).await;
    assert_eq!(refused, Err(HookFailure::NotApplied));
    assert!(refused.unwrap_err().degrades());
}

/// A runtime that cannot run answers nothing; the hook degrades the same way.
#[tokio::test]
async fn a_runtime_that_cannot_run_is_unavailable() {
    let directory = tempfile::tempdir().unwrap();
    let event = serde_json::json!({ "hook_event_name": "Stop", "session_id": "c1" });

    assert_eq!(
        report(directory.path().join("missing-runtime"), &event).await,
        Err(HookFailure::Unavailable)
    );
}

#[cfg(unix)]
fn unix_process_alive(pid: u32) -> bool {
    let Ok(raw) = i32::try_from(pid) else {
        return false;
    };
    if raw <= 0 {
        return false;
    }
    // SAFETY: kill with signal 0 only checks process existence.
    if unsafe { libc::kill(raw, 0) } != 0 {
        return false;
    }
    #[cfg(target_os = "linux")]
    if let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat"))
        && let Some(end) = stat.rfind(')')
        && stat.as_bytes().get(end + 2) == Some(&b'Z')
    {
        return false;
    }
    true
}

#[cfg(unix)]
struct KillOnDrop(u32);

#[cfg(unix)]
impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if let Ok(raw) = i32::try_from(self.0)
            && raw > 0
        {
            // SAFETY: best-effort cleanup of the fixture process we spawned.
            unsafe {
                libc::kill(raw, libc::SIGKILL);
            }
        }
    }
}

/// When the hook's budget expires while waiting on `hmux-runtime`, the runtime
/// child must be terminated rather than left orphaned under PID 1 (#4912).
#[cfg(unix)]
#[tokio::test]
async fn a_timed_out_broker_report_kills_the_runtime_child() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = directory.path().join("hmux-runtime");
    let pid_file = directory.path().join("runtime.pid");
    let pid_tmp = directory.path().join("runtime.pid.tmp");
    write_fixture_executable(
        &runtime,
        format!(
            r#"#!/usr/bin/env python3
import os, sys, time
size = int.from_bytes(sys.stdin.buffer.read(4), "big")
sys.stdin.buffer.read(size)
with open({tmp}, "w") as f:
    f.write(str(os.getpid()))
os.replace({tmp}, {pid})
time.sleep(30)
"#,
            tmp = serde_json::to_string(&pid_tmp).unwrap(),
            pid = serde_json::to_string(&pid_file).unwrap(),
        ),
    );
    let event = serde_json::json!({ "hook_event_name": "Stop", "session_id": "c1" });
    let deadline = Instant::now() + Duration::from_millis(800);
    let result = tokio::time::timeout_at(
        tokio::time::Instant::from_std(deadline),
        report_to_broker(
            runtime,
            None,
            session_fence(&environment()).unwrap(),
            17,
            Some(4242),
            serde_json::to_vec(&event).unwrap(),
        ),
    )
    .await;
    assert!(
        matches!(result, Err(_) | Ok(Err(HookFailure::Timeout))),
        "expected timeout, got {result:?}"
    );
    let wait_until = Instant::now() + Duration::from_secs(2);
    while !pid_file.exists() && Instant::now() < wait_until {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let pid: u32 = fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
    let _guard = KillOnDrop(pid);
    let exit_deadline = Instant::now() + Duration::from_secs(2);
    while unix_process_alive(pid) && Instant::now() < exit_deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        !unix_process_alive(pid),
        "timed-out broker left hmux-runtime pid {pid} alive"
    );
}
