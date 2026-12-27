//! What `dure diagnostics` can count of a start or a message that a check
//! stopped (#2891).
use std::sync::Arc;
use std::time::Duration;

use dure_app::AgentSpawnJournalStore as _;
use serde_json::{Value, json};

use super::new_agent_tests::{backend_launching, start};
use super::*;
use crate::refusal_record::{Asked, AskedStart};

async fn ask(state: &Arc<ServiceState>, body: Value) -> Result<Value, BackendDispatchError> {
    let asked = AskedStart::of(agent_start::OPERATION, &body).unwrap();
    let answer = start(state, body).await;
    asked.answered(state, &answer);
    answer
}

/// The refusals written down, once there are `count`.
pub(super) async fn written(state: &ServiceState, count: usize) -> Vec<Value> {
    let root = state.canonical_descriptor_path.parent().unwrap();
    let path = root.join("logs/refusals.jsonl");
    for _ in 0..200 {
        let lines: Vec<Value> = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        if lines.len() >= count {
            return lines;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("no {count} refusals were written");
}

#[tokio::test]
async fn only_a_start_that_leaves_no_journaled_failure_is_written_down() {
    let (_root, state, _, _) = backend_launching(vec![LaunchOutcome::Succeed]).await;
    let state = Arc::new(state);
    let body = |key: &str, place: Value| {
        json!({"schemaVersion": 1, "idempotencyKey": key, "note": "Secret words",
            "providerId": "codex", "interactionPreference": "native_cli", "place": place,
            "worktree": {"kind": "project_root"}})
    };
    ask(&state, body("press-fine", json!({"kind": "no_project"})))
        .await
        .unwrap();
    let missing = json!({"kind": "project", "projectId": "secret-project"});
    // The Agent runs already: this replay in other words stops no start.
    let mut replay = body("press-fine", json!({"kind": "no_project"}));
    replay["note"] = json!("Other words");
    ask(&state, replay).await.unwrap_err();
    for _ in 0..2 {
        ask(&state, body("press-refused", missing.clone()))
            .await
            .unwrap_err();
    }
    let lines = written(&state, 2).await;
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(lines[0]["link"], lines[1]["link"]);
    assert_eq!(lines[0]["stage"], "plan");
    assert_eq!(lines[0]["askedBy"], "person");
    assert_ne!(lines[0]["reason"], "other", "{lines:?}");
    let text = format!("{lines:?}").to_lowercase();
    assert!(
        !text.contains("secret") && !text.contains("press-"),
        "{text}"
    );
}

/// A check can stop a start between the stages, or in one before the journal
/// says that it failed. Only the plan was asked for first.
#[tokio::test]
async fn a_start_stopped_in_a_stage_without_a_journaled_failure_is_written_down() {
    let (_root, state, _, _) = backend_launching(vec![LaunchOutcome::Succeed]).await;
    let state = Arc::new(state);
    let mut body = json!({"schemaVersion": 1, "idempotencyKey": "run-1", "note": "Work",
        "providerId": "codex", "interactionPreference": "native_cli",
        "place": {"kind": "no_project"}, "worktree": {"kind": "project_root"}, "prepareOnly": true});
    ask(&state, body.clone()).await.unwrap();
    let refused = Err(BackendDispatchError::from(
        "provider_credential_profile_unavailable",
    ));
    AskedStart::of(agent_start::OPERATION, &body)
        .unwrap()
        .answered(&state, &refused);
    assert_eq!(written(&state, 1).await[0]["stage"], "preview");

    body["prepareOnly"] = json!(false);
    let asked = AskedStart::of(agent_start::OPERATION, &body).unwrap();
    let run = state
        .store
        .agent_spawn_receipt_by_idempotency_key("run-1")
        .await
        .unwrap()
        .unwrap();
    let dure_app::AgentSpawnRecoveryDirectiveV1::Continue {
        stage,
        next_attempt,
    } = run.recovery
    else {
        panic!("a planned start goes on with its first stage")
    };
    agent_spawn_apply::prepare_stage(&state.store, &run, stage, next_attempt)
        .await
        .unwrap();
    asked.answered(&state, &refused);
    let lines = written(&state, 2).await;
    assert_eq!(lines[1]["stage"], "begun", "{lines:?}");
    assert_eq!(
        lines[1]["reason"],
        "provider_credential_profile_unavailable"
    );
    assert_eq!(lines[1]["askedBy"], "unknown");
}

/// The composer's text for a terminal: a refusal counts by itself, a lost
/// answer doesn't, and an answer to a question is no message.
#[tokio::test]
async fn a_message_refused_in_a_terminal_is_written_down_without_its_text() {
    let (_root, state, _, _) = backend_launching(vec![LaunchOutcome::Succeed]).await;
    let state = Arc::new(state);
    let mut request = orchestration_backend_request(&state, "send", "", Value::Null);
    request.operation = "agent_runtime.native.input".into();
    request.body = json!({"agentId": "secret-agent"});
    assert!(Asked::of(&request).is_none());
    request.body["text"] = json!("Secret words");
    for code in [
        "agent_runtime_native_input_unconfirmed",
        "agent_runtime_native_not_idle",
        "hmux_input_draft_pending",
    ] {
        let refused = Err(BackendDispatchError::from(code));
        Asked::of(&request).unwrap().answered(&state, &refused);
    }
    let mut lines = written(&state, 2).await;
    lines.sort_by_key(|line| line["reason"].to_string());
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(lines[0]["reason"], "agent_runtime_native_not_idle");
    assert_eq!(lines[1]["reason"], "hmux_input_draft_pending");
    for line in &lines {
        assert_eq!(line["operation"], "send");
        assert_eq!(line["askedBy"], "person");
        assert!(line.get("link").is_none());
    }
    let text = format!("{lines:?}").to_lowercase();
    assert!(!text.contains("secret"), "{text}");
}
