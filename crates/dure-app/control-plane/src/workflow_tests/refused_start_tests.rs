//! What `dure diagnostics` can count of a start that a check stopped (#2891).
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use super::new_agent_tests::{backend_launching, start};
use super::*;
use crate::refusal_record::AskedStart;

async fn ask(state: &Arc<ServiceState>, body: Value) -> Result<Value, BackendDispatchError> {
    let asked = AskedStart::of(agent_start::OPERATION, &body).unwrap();
    let answer = start(state, body).await;
    asked.answered(state, &answer);
    answer
}

/// The refusals written down, once there are `count`.
async fn written(state: &ServiceState, count: usize) -> Vec<Value> {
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
