//! The hook hands each event to the broker of the runtime its publication
//! names (#1277). A fake runtime records what reached it and answers as the
//! broker does.

use super::*;
use crate::fixture_executable::write_fixture_executable;
use std::fs;

/// A runtime whose state-report broker records the request in `record` and
/// answers `response`.
fn fake_runtime(directory: &Path, response: Value) -> (PathBuf, PathBuf) {
    let runtime = directory.join("hmux-runtime");
    let record = directory.join("request.json");
    let answer = directory.join("response.json");
    fs::write(&answer, serde_json::to_vec(&response).unwrap()).unwrap();
    write_fixture_executable(
        &runtime,
        format!(
            r#"#!/usr/bin/env python3
import sys
assert sys.argv[1:] == ["--no-autostart", "internal-hmux-managed-agent-state-report"], sys.argv
size = int.from_bytes(sys.stdin.buffer.read(4), "big")
open({record}, "wb").write(sys.stdin.buffer.read(size))
body = open({answer}, "rb").read()
sys.stdout.buffer.write(len(body).to_bytes(4, "big") + body)
"#,
            record = serde_json::to_string(&record).unwrap(),
            answer = serde_json::to_string(&answer).unwrap(),
        ),
    );
    (runtime, record)
}

async fn report(runtime: PathBuf, event: &Value) -> Result<(), HookFailure> {
    let environment = environment();
    report_to_broker(
        runtime,
        None,
        session_fence(&environment).unwrap(),
        report_headers(&environment, 17, Some(4242)).unwrap(),
        17,
        Some(4242),
        serde_json::to_vec(event).unwrap(),
    )
    .await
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
    let request: Value = serde_json::from_slice(&fs::read(record).unwrap()).unwrap();
    assert_eq!(request["schema"], "hmux-managed-agent-state-report-v1");
    assert_eq!(request["claudeHook"]["event"], event);
    assert_eq!(request["claudeHook"]["sourceSequence"], "17");
    assert_eq!(request["announcedByProcess"], 4242);
    assert_eq!(request["expectedFence"]["session_id"], "fixture-id");
    // As the script hook sends it.
    assert_eq!(request["expectedFence"]["channel_epoch"], "1");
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
