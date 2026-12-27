//! Progress is decided by the schedule tick, including after a restart.
use super::*;
use schedule_runtime::{ScheduleForm, tick};
use std::path::PathBuf;

const MINUTE: i64 = 60_000;

fn schedule(id: &str) -> SchedulePutRequestV1 {
    serde_json::from_value(json!({
        "schemaVersion": 1, "scheduleId": id, "expectedRevision": 0,
        "idempotencyKey": format!("create-{id}"), "name": id, "enabled": true,
        // Admit the exact minutes below. No extra launches from a tick.
        "expression": "0 0 31 2 *", "timezone": "UTC",
        "runTemplate": {"projectId":"project-1","providerId":"codex","prompt":"Review"}
    }))
    .unwrap()
}

async fn claim(state: &ServiceState, id: &str, minute: i64) -> String {
    let id = ScheduleIdV1::new(id).unwrap();
    let revision = state.store.schedule(&id).await.unwrap().unwrap().revision;
    let key = format!("run-{id}-{minute}");
    state
        .store
        .claim_schedule_occurrence(&id, revision, minute * MINUTE, &key, minute * MINUTE)
        .await
        .unwrap()
        .unwrap();
    key
}

async fn failed(state: &ServiceState, id: &str, minute: i64, error: &str) {
    let key = claim(state, id, minute).await;
    state
        .store
        .finish_schedule_launch(&key, None, Some(error), minute * MINUTE)
        .await
        .unwrap();
}

async fn read(state: &ServiceState, operation: &str, body: Value, current: bool) -> Value {
    let form = if current {
        ScheduleForm::of(&["schedule.progress_v1".into()])
    } else {
        ScheduleForm::default()
    };
    schedule_runtime::invoke(state, form, operation, &body)
        .await
        .unwrap()
}

async fn reason(state: &ServiceState, key: &str) -> Value {
    let body = json!({"schemaVersion":1,"idempotencyKey":key,"includeRuntime":true});
    let older = read(state, "schedule.inspect", body.clone(), false).await;
    assert!(older["occurrence"].get("blockedReason").is_none());
    read(state, "schedule.inspect", body, true).await["occurrence"]["blockedReason"].clone()
}

async fn shown(state: &ServiceState, id: &str) -> Value {
    let body = json!({"schemaVersion":1,"scheduleId":id});
    let older = read(state, "schedule.show", body.clone(), false).await;
    assert!(older["schedule"].get("autoPause").is_none());
    read(state, "schedule.show", body, true).await["schedule"].clone()
}

#[tokio::test]
async fn three_due_launches_pause_before_the_next_admission_even_across_a_restart_and_manual_run() {
    let (root, state, _, _) = fixture(vec![]).await;
    let mut request = schedule("daily");
    request.expression = "24 * * * *".into();
    state.store.put_schedule(&request, 0).await.unwrap();
    failed(&state, "daily", 1, "start_refused").await;
    failed(&state, "daily", 2, "start_refused").await;
    state
        .store
        .run_schedule_once(&request.schedule_id, 1, "by-hand", 3 * MINUTE)
        .await
        .unwrap();
    state
        .store
        .finish_schedule_launch("by-hand", None, Some("refused"), 3 * MINUTE)
        .await
        .unwrap();
    tick(&state, 13 * MINUTE).await.unwrap();
    assert_eq!(shown(&state, "daily").await["enabled"], true);
    let (state, _) = reopen_fixture_service_state(&state, &root.path().join("domain.sqlite")).await;
    tick(&state, 13 * MINUTE).await.unwrap();
    assert_eq!(shown(&state, "daily").await["enabled"], true);
    failed(
        &state,
        "daily",
        14,
        "codex_app_server_credential_unavailable",
    )
    .await;
    tick(&state, 24 * MINUTE - 1).await.unwrap();
    assert_eq!(shown(&state, "daily").await["enabled"], true);
    tick(&state, 24 * MINUTE).await.unwrap();
    tick(&state, 25 * MINUTE).await.unwrap();
    let paused = shown(&state, "daily").await;
    assert_eq!(paused["enabled"], false);
    assert_eq!(
        state
            .store
            .schedule_occurrences(None, 10)
            .await
            .unwrap()
            .len(),
        4
    );
    assert_eq!(paused["revision"], 2);
    assert_eq!(
        paused["autoPause"],
        json!({"atMs":24*MINUTE,"reason":"sign_in"})
    );
    for (operation, key, field) in [
        ("schedule.list", "schedules", "autoPause"),
        ("schedule.occurrences", "occurrences", "blockedReason"),
    ] {
        let body = json!({"schemaVersion":1,"maxItems":10});
        let old = read(&state, operation, body.clone(), false).await;
        assert!(old[key][0].get(field).is_none());
        assert!(
            read(&state, operation, body, true).await[key][0]
                .get(field)
                .is_some()
        );
    }
    request.enabled = false;
    request.name = "Renamed".into();
    request.expected_revision = 2;
    request.idempotency_key = "rename".into();
    state
        .store
        .put_schedule(&request, 25 * MINUTE)
        .await
        .unwrap();
    assert_eq!(
        shown(&state, "daily").await["autoPause"],
        paused["autoPause"]
    );
    request.enabled = true;
    request.expected_revision = 3;
    request.idempotency_key = "resume".into();
    state
        .store
        .put_schedule(&request, 26 * MINUTE)
        .await
        .unwrap();
    failed(&state, "daily", 27, "start_refused").await;
    tick(&state, 37 * MINUTE).await.unwrap();
    let resumed = shown(&state, "daily").await;
    assert_eq!(resumed["enabled"], true);
    assert!(resumed.get("autoPause").is_none());
    assert_eq!(reason(&state, "run-daily-1").await, "start_failed");
}

#[tokio::test]
async fn two_schedules_count_separately_and_an_existing_agents_prompts_never_count() {
    let (_root, state, _, _) = fixture(vec![]).await;
    for id in ["first", "second", "prompt"] {
        let mut request = schedule(id);
        if id == "prompt" {
            request.target =
                dure_app::ScheduleTargetV1::AgentPrompt(dure_app::ScheduleAgentPromptV1 {
                    agent_id: AgentIdV1::new("existing").unwrap(),
                    prompt: "Continue".into(),
                });
        }
        state.store.put_schedule(&request, 0).await.unwrap();
        for minute in 1..=3 {
            if id == "second" && minute == 3 {
                break;
            }
            failed(&state, id, minute, "start_refused").await;
        }
    }
    tick(&state, 13 * MINUTE).await.unwrap();
    assert_eq!(shown(&state, "first").await["enabled"], false);
    assert_eq!(shown(&state, "second").await["enabled"], true);
    let prompt = state
        .store
        .schedule(&ScheduleIdV1::new("prompt").unwrap())
        .await
        .unwrap()
        .unwrap();
    assert!(prompt.enabled);
    assert_eq!(reason(&state, "run-first-3").await, "start_failed");
}

// The fixture Host for one scheduled terminal. Time starts at launch acceptance.
async fn started() -> (TempDir, ServiceState, i64, PathBuf, Value) {
    let (root, state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    prepare_project(&root, &state).await;
    state
        .store
        .put_schedule(&schedule("daily"), 0)
        .await
        .unwrap();
    failed(&state, "daily", 1, "start_refused").await;
    let key = claim(&state, "daily", 2).await;
    tick(&state, 2 * MINUTE).await.unwrap();
    let (run, _) = state
        .store
        .schedule_occurrence(&key)
        .await
        .unwrap()
        .unwrap();
    let spawn = state
        .store
        .agent_spawn_receipt_by_idempotency_key(&key)
        .await
        .unwrap()
        .unwrap();
    let session = spawn
        .completed
        .iter()
        .find_map(|stage| match &stage.evidence {
            dure_app::AgentSpawnStageEvidenceV1::RuntimeLaunch { session, .. } => Some(session),
            _ => None,
        })
        .unwrap();
    let path = state
        .hmux_identity
        .discovery_root
        .join("current-session.json");
    let mut host = runtime_native_rehost_tests::ready_hmux_session_json(
        session,
        "conversation",
        None,
        Some(1),
    );
    host["agentRuntimeState"]["turn_completed_count"] = json!("0");
    (root, state, run.updated_at_ms, path, host)
}

#[tokio::test]
async fn an_unreadable_host_is_asked_again_and_a_turn_at_eleven_minutes_clears_the_mark() {
    let (_root, state, start, path, mut host) = started().await;
    let key = "run-daily-2";
    failed(&state, "daily", 3, "start_refused").await;
    tick(&state, start + 10 * MINUTE).await.unwrap();
    assert_eq!(reason(&state, key).await, Value::Null);
    assert_eq!(shown(&state, "daily").await["enabled"], true);
    fs::write(&path, host.to_string()).unwrap();
    tick(&state, start + 10 * MINUTE + 1).await.unwrap();
    assert_eq!(reason(&state, key).await, "no_turn");
    let paused = shown(&state, "daily").await;
    assert_eq!(paused["enabled"], false);
    host["agentRuntimeState"]["activity"] = json!("working");
    fs::write(path, host.to_string()).unwrap();
    tick(&state, start + 11 * MINUTE).await.unwrap();
    assert_eq!(reason(&state, key).await, Value::Null);
    assert_eq!(shown(&state, "daily").await, paused);
}

#[tokio::test]
async fn a_turn_at_nine_minutes_breaks_the_streak_even_if_the_provider_asks_later() {
    let (_root, state, start, path, mut host) = started().await;
    host["agentRuntimeState"]["activity"] = json!("working");
    fs::write(&path, host.to_string()).unwrap();
    tick(&state, start + 9 * MINUTE).await.unwrap();
    tick(&state, start + 10 * MINUTE).await.unwrap();
    host["agentRuntimeState"]["activity"] = json!("waiting");
    host["agentRuntimeState"]["attention"] = json!("input_required");
    host["agentRuntimeState"]["attention_id"] = json!("later");
    fs::write(path, host.to_string()).unwrap();
    failed(&state, "daily", 3, "start_refused").await;
    failed(&state, "daily", 4, "start_refused").await;
    tick(&state, start + 11 * MINUTE).await.unwrap();
    assert_eq!(reason(&state, "run-daily-3").await, "start_failed");
    assert_eq!(reason(&state, "run-daily-2").await, Value::Null);
    assert_eq!(shown(&state, "daily").await["enabled"], true);
}

#[tokio::test]
async fn a_gate_at_ten_minutes_takes_precedence_and_keeps_its_original_reason() {
    for (attention, gate, failure, expected) in [
        ("input_required", Some("login"), None, "sign_in"),
        ("approval_required", None, None, "question"),
        ("input_required", None, None, "question"),
        ("error", None, Some("usage_limit"), "usage_limit"),
        ("error", None, Some("rate_limit"), "usage_limit"),
    ] {
        let (_root, state, start, path, mut host) = started().await;
        let runtime = &mut host["agentRuntimeState"];
        runtime["attention"] = json!(attention);
        runtime["attention_id"] = json!("open");
        runtime["startup_gate"] = json!(gate);
        runtime["turn_failure"] = json!(failure);
        runtime["turn_completed_count"] = json!("1");
        fs::write(&path, host.to_string()).unwrap();
        tick(&state, start + 10 * MINUTE - 1).await.unwrap();
        assert_eq!(reason(&state, "run-daily-2").await, Value::Null);
        tick(&state, start + 10 * MINUTE).await.unwrap();
        assert_eq!(reason(&state, "run-daily-2").await, expected);
        host["agentRuntimeState"]["attention"] = json!("none");
        host["agentRuntimeState"]["attention_id"] = Value::Null;
        fs::write(&path, host.to_string()).unwrap();
        tick(&state, start + 11 * MINUTE).await.unwrap();
        assert_eq!(reason(&state, "run-daily-2").await, expected);
        host["agentRuntimeState"]["turn_completed_count"] = json!("2");
        fs::write(&path, host.to_string()).unwrap();
        tick(&state, start + 12 * MINUTE).await.unwrap();
        assert_eq!(reason(&state, "run-daily-2").await, Value::Null);
    }
}
