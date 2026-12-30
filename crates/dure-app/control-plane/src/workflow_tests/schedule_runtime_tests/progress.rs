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
    tick(&state, 23 * MINUTE).await.unwrap();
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
    started_on("codex").await
}

async fn database(state: &ServiceState) -> sqlx::SqlitePool {
    sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap()
}

async fn started_on(provider: &str) -> (TempDir, ServiceState, i64, PathBuf, Value) {
    let (root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let mut request = schedule("daily");
    if provider != "codex" {
        state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
            provider,
            root.path().join("codex-fixture").to_str().unwrap(),
            false,
        ));
        let dure_app::ScheduleTargetV1::RunTemplate(template) = &mut request.target else {
            unreachable!()
        };
        template.provider_id = ProviderIdV1::new(provider).unwrap();
        trust_in_claude(root.path(), root.path());
    }
    prepare_project(&root, &state).await;
    state.store.put_schedule(&request, 0).await.unwrap();
    failed(&state, "daily", 1, "start_refused").await;
    let key = claim(&state, "daily", 2).await;
    tick(&state, 2 * MINUTE).await.unwrap();
    // Bring the launcher's wall clock onto the fixture clock.
    sqlx::query(
        "UPDATE schedule_occurrences SET updated_at_ms = 180000 WHERE scheduled_for_ms = 120000",
    )
    .execute(&database(&state).await)
    .await
    .unwrap();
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
    let mut host = crate::service_fixture::rehost::ready_hmux_session_json(
        session,
        "conversation",
        None,
        Some(1),
    );
    host["agentRuntimeState"]["turn_completed_count"] = json!("0");
    (root, state, run.updated_at_ms, path, host)
}

#[tokio::test]
async fn an_unreadable_host_is_asked_again_and_a_paused_run_only_checked_on_request() {
    let (_root, state, start, path, mut host) = started().await;
    host["providerConversationIdentity"] = Value::Null;
    let key = "run-daily-2";
    failed(&state, "daily", 3, "start_refused").await;
    tick(&state, start + 10 * MINUTE).await.unwrap();
    assert_eq!(reason(&state, key).await, Value::Null);
    assert_eq!(shown(&state, "daily").await["enabled"], true);
    fs::write(&path, host.to_string()).unwrap();
    tick(&state, start + 10 * MINUTE + 1).await.unwrap();
    assert_eq!(reason(&state, key).await, Value::Null);
    tick(&state, start + 11 * MINUTE).await.unwrap();
    assert_eq!(reason(&state, key).await, "no_turn");
    let paused = shown(&state, "daily").await;
    assert_eq!(paused["enabled"], false);
    host["agentRuntimeState"]["activity"] = json!("working");
    fs::write(path, host.to_string()).unwrap();
    tick(&state, start + 12 * MINUTE).await.unwrap();
    assert!(
        matches!(
            state
                .store
                .schedule_occurrence(key)
                .await
                .unwrap()
                .unwrap()
                .0
                .progress,
            Some(dure_app::ScheduleProgressV1::Blocked { .. })
        ),
        "a paused schedule is not polled"
    );
    assert_eq!(reason(&state, key).await, Value::Null);
    assert_eq!(shown(&state, "daily").await, paused);
}

#[tokio::test]
async fn a_turn_at_eleven_minutes_clears_the_stored_mark() {
    let (_root, state, start, path, mut host) = started().await;
    host["providerConversationIdentity"] = Value::Null;
    host["agentRuntimeState"]["source"] = Value::Null;
    fs::write(&path, host.to_string()).unwrap();
    tick(&state, start + 10 * MINUTE).await.unwrap();
    assert_eq!(reason(&state, "run-daily-2").await, "no_turn");
    host["agentRuntimeState"]["activity"] = json!("working");
    fs::write(path, host.to_string()).unwrap();
    tick(&state, start + 11 * MINUTE).await.unwrap();
    let run = state
        .store
        .schedule_occurrence("run-daily-2")
        .await
        .unwrap()
        .unwrap()
        .0;
    assert_eq!(run.progress, Some(dure_app::ScheduleProgressV1::Progressed));
    assert_eq!(reason(&state, "run-daily-2").await, Value::Null);
}

#[tokio::test]
async fn a_turn_at_nine_minutes_breaks_the_streak_even_if_the_provider_asks_later() {
    let (_root, state, start, path, mut host) = started().await;
    host["providerConversationIdentity"] = Value::Null;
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
async fn only_sign_in_and_usage_limits_override_a_turn_at_ten_minutes() {
    for (attention, gate, failure, expected) in [
        ("input_required", Some("login"), None, json!("sign_in")),
        ("approval_required", None, None, Value::Null),
        ("input_required", None, None, Value::Null),
        ("error", None, Some("usage_limit"), json!("usage_limit")),
        ("error", None, Some("rate_limit"), json!("usage_limit")),
    ] {
        let (_root, state, start, path, mut host) = started().await;
        let runtime = &mut host["agentRuntimeState"];
        runtime["attention"] = json!(attention);
        runtime["attention_id"] = json!("open");
        runtime["startup_gate"] = json!(gate);
        runtime["turn_failure"] = json!(failure);
        runtime["turn_completed_count"] = json!("1");
        fs::write(&path, host.to_string()).unwrap();
        tick(&state, start + 9 * MINUTE).await.unwrap();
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

#[tokio::test]
async fn a_terminal_question_blocks_only_until_a_turn_starts() {
    for attention in ["input_required", "approval_required"] {
        let (_root, state, start, path, mut host) = started().await;
        host["providerConversationIdentity"] = Value::Null;
        host["agentRuntimeState"]["attention"] = json!(attention);
        host["agentRuntimeState"]["attention_id"] = json!("open");
        fs::write(&path, host.to_string()).unwrap();
        tick(&state, start + 10 * MINUTE).await.unwrap();
        assert_eq!(reason(&state, "run-daily-2").await, "question");
        host["agentRuntimeState"]["turn_completed_count"] = json!("1");
        fs::write(&path, host.to_string()).unwrap();
        tick(&state, start + 11 * MINUTE).await.unwrap();
        assert_eq!(reason(&state, "run-daily-2").await, Value::Null);
    }
}

#[tokio::test]
async fn claudes_terminal_dialog_needs_its_own_limit_reading_to_override_a_turn() {
    for (reading, expected) in [
        (None, Value::Null),
        (Some(72), Value::Null),
        (Some(100), json!("usage_limit")),
    ] {
        let (root, state, start, path, mut host) = started_on("claude").await;
        let runtime = &mut host["agentRuntimeState"];
        runtime["attention"] = json!("input_required");
        runtime["attention_id"] = json!("dialog");
        runtime["input_reason"] = json!("terminal_dialog");
        runtime["turn_completed_count"] = json!("1");
        fs::write(path, host.to_string()).unwrap();
        if let Some(used) = reading {
            let now = now_ms().unwrap() / 1000;
            fs::write(
                root.path().join("claude-usage-snapshots.json"),
                json!({"schemaVersion":1,"snapshots":[{"credentialId":null,
                    "capturedAt":now,"attemptedAt":now,"error":null,
                    "windows":[{"id":"week","kind":"weekly","model":null,
                        "usedPercent":used,"resetsAt":now+3600}]}]})
                .to_string(),
            )
            .unwrap();
        }
        tick(&state, start + 10 * MINUTE).await.unwrap();
        assert_eq!(reason(&state, "run-daily-2").await, expected);
    }
}

async fn check_terminal(provider: &str, evidence: &str) {
    let (_root, state, start, path, mut host) = started_on(provider).await;
    if evidence != "conversation" {
        host["providerConversationIdentity"] = Value::Null;
    }
    let runtime = &mut host["agentRuntimeState"];
    match evidence {
        "background" => {
            runtime["activity"] = json!("working");
            runtime["background_work"] = json!(true);
        }
        "failure" => {
            runtime["attention"] = json!("error");
            runtime["attention_id"] = json!("failed");
            runtime["turn_failure"] = json!("context_window_exceeded");
        }
        _ => {}
    }
    fs::write(path, host.to_string()).unwrap();
    tick(&state, start + 10 * MINUTE).await.unwrap();
    let run = state
        .store
        .schedule_occurrence("run-daily-2")
        .await
        .unwrap()
        .unwrap()
        .0;
    assert_eq!(reason(&state, "run-daily-2").await, Value::Null);
    assert_eq!(run.progress, Some(dure_app::ScheduleProgressV1::Progressed));
}

#[tokio::test]
async fn a_provider_conversation_is_progress_before_the_first_completion() {
    check_terminal("codex", "conversation").await;
}

#[tokio::test]
async fn claude_background_work_is_progress_after_stop() {
    check_terminal("claude", "background").await;
}

#[tokio::test]
async fn a_failed_terminal_turn_is_progress() {
    check_terminal("codex", "failure").await;
}

#[tokio::test]
async fn a_terminal_without_hooks_is_undecided() {
    let (_root, _state, _, _, mut host) = started().await;
    host["providerConversationIdentity"] = Value::Null;
    host["agentRuntimeState"]["source"] = Value::Null;
    for provider in ["kimi", "grok", "copilot", "amp", "opencode", "gemini"] {
        host["provider_id"] = json!(provider);
        let observed = serde_json::from_value(host.clone()).unwrap();
        assert!(
            schedule_runtime::observation::terminal_turn(&observed).is_none(),
            "{provider}"
        );
    }
    host["agentRuntimeState"]["source"] = json!("provider_event");
    for provider in ["opencode", "gemini"] {
        host["provider_id"] = json!(provider);
        let observed = serde_json::from_value(host.clone()).unwrap();
        assert!(schedule_runtime::observation::terminal_turn(&observed).is_some());
    }
}

async fn chat_turn(end: Option<dure_app::AgentTimelineLifecycleStateV1>) {
    use child_result_delivery_tests::{ChatConversation, move_child_to_chat};
    let (_root, state, start, _, _) = started().await;
    let agent = state
        .store
        .agent_spawn_receipt_by_idempotency_key("run-daily-2")
        .await
        .unwrap()
        .unwrap()
        .plan
        .agent_id;
    let mut chat = ChatConversation {
        binding: move_child_to_chat(&state, &agent).await,
        sequence: 0,
    };
    let events = vec![
        chat.lifecycle(
            "start",
            dure_app::AgentTimelineLifecycleStateV1::TurnStarted,
        ),
        match end {
            Some(end) => chat.lifecycle("end", end),
            None => chat.ask("question", dure_app::AgentPendingRequestKindV1::Question),
        },
    ];
    chat.commit(&state, events).await;
    tick(&state, start + 10 * MINUTE).await.unwrap();
    assert_eq!(reason(&state, "run-daily-2").await, Value::Null);
    assert_eq!(
        state
            .store
            .schedule_occurrence("run-daily-2")
            .await
            .unwrap()
            .unwrap()
            .0
            .progress,
        Some(dure_app::ScheduleProgressV1::Progressed)
    );
}

#[tokio::test]
async fn a_chat_question_comes_from_a_turn() {
    chat_turn(None).await;
}

#[tokio::test]
async fn a_failed_chat_turn_was_started() {
    chat_turn(Some(dure_app::AgentTimelineLifecycleStateV1::TurnFailed)).await;
}

#[tokio::test]
async fn a_canceled_chat_turn_was_started() {
    chat_turn(Some(dure_app::AgentTimelineLifecycleStateV1::TurnCanceled)).await;
}

async fn recovery_before_ten_minutes(evidence: &str) {
    let (_root, state, _, path, mut host) = started().await;
    failed(&state, "daily", 3, "refused").await;
    failed(&state, "daily", 4, "refused").await;
    // The successful run came after all three failures, before another
    // launch that is still too young to judge.
    sqlx::query("UPDATE schedule_occurrences SET scheduled_for_ms = 300000, created_at_ms = 300000, updated_at_ms = 300000 WHERE scheduled_for_ms = 120000")
        .execute(&database(&state).await).await.unwrap();
    failed(&state, "daily", 7, "refused").await;
    host["providerConversationIdentity"] = Value::Null;
    if evidence == "running" {
        host["agentRuntimeState"]["activity"] = json!("working");
    } else if evidence == "report" {
        let spawn = state
            .store
            .agent_spawn_receipt_by_idempotency_key("run-daily-2")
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
        fs::write(&path, host.to_string()).unwrap();
        let mut body = existing_session_run_body();
        body["session"] = json!(session);
        let created =
            invoke_orchestration(&state, "scheduled-report-enroll", "run.create", body).await;
        complete_report(
            &state,
            &created["receipt"]["context"],
            "scheduled-report-complete",
            "Done",
        )
        .await;
        state.phone_hub.host(std::sync::Weak::new()).await.unwrap();
        let form = ScheduleForm::of(&["schedule.cleanup_v1".into()]);
        let body = json!({"schemaVersion":1,"idempotencyKey":"run-daily-2","includeRuntime":true});
        let result = schedule_runtime::invoke(&state, form, "schedule.inspect", &body)
            .await
            .unwrap();
        let run = &result["occurrence"];
        assert_eq!(run["run"]["completed"], true);
        assert_eq!(run["cleanup"]["reason"], "history");
        assert!(run["cleanup"].get("revision").is_none());
    } else {
        host["agentRuntimeState"]["turn_completed_count"] = json!("1");
    }
    fs::write(path, host.to_string()).unwrap();
    tick(&state, 14 * MINUTE).await.unwrap();
    assert_eq!(shown(&state, "daily").await["enabled"], true);
    tick(&state, 17 * MINUTE).await.unwrap();
    assert_eq!(shown(&state, "daily").await["enabled"], true);
}

#[tokio::test]
async fn a_newer_report_prevents_a_pause() {
    recovery_before_ten_minutes("report").await;
}

#[tokio::test]
async fn a_newer_running_turn_prevents_a_pause() {
    recovery_before_ten_minutes("running").await;
}

#[tokio::test]
async fn a_newer_finished_turn_prevents_a_pause() {
    recovery_before_ten_minutes("finished").await;
}

async fn spaced_failures(expression: &str, interval: i64) {
    let (_root, state, _, _) = fixture(vec![]).await;
    let mut request = schedule("spaced");
    request.expression = expression.into();
    state.store.put_schedule(&request, 0).await.unwrap();
    for n in 1..=3 {
        let at = n * interval;
        failed(&state, "spaced", at, "refused").await;
        tick(&state, (at + 10) * MINUTE).await.unwrap();
        assert_eq!(shown(&state, "spaced").await["enabled"], n < 3);
    }
}

#[tokio::test]
async fn daily_runs_count_past_the_probe_window() {
    spaced_failures("0 0 * * *", 1440).await;
}

#[tokio::test]
async fn weekly_runs_count_past_the_probe_window() {
    spaced_failures("0 0 * * 4", 7 * 1440).await;
}

#[tokio::test]
async fn an_hourly_run_at_its_limit_still_counts_after_the_host_exits() {
    let (_root, state, start, path, mut host) = started().await;
    host["agentRuntimeState"]["attention"] = json!("error");
    host["agentRuntimeState"]["attention_id"] = json!("limit");
    host["agentRuntimeState"]["turn_failure"] = json!("usage_limit");
    fs::write(&path, host.to_string()).unwrap();
    tick(&state, start + 10 * MINUTE).await.unwrap();
    assert_eq!(reason(&state, "run-daily-2").await, "usage_limit");
    fs::remove_file(path).unwrap();
    failed(&state, "daily", 62, "refused").await;
    tick(&state, 72 * MINUTE).await.unwrap();
    assert_eq!(
        shown(&state, "daily").await["autoPause"]["reason"],
        "start_failed"
    );
}

#[tokio::test]
async fn a_failed_start_after_folder_trust_does_not_replace_the_decision() {
    let (_root, state, _, _) = fixture(vec![]).await;
    state
        .store
        .put_schedule(&schedule("daily"), 0)
        .await
        .unwrap();
    let key = claim(&state, "daily", 1).await;
    let (run, _) = state
        .store
        .schedule_occurrence(&key)
        .await
        .unwrap()
        .unwrap();
    state
        .store
        .record_schedule_progress(
            &run,
            dure_app::ScheduleProgressV1::Blocked {
                reason: dure_app::ScheduleBlockReasonV1::FolderTrust,
                turn: 0,
            },
        )
        .await
        .unwrap();
    state
        .store
        .finish_schedule_launch(
            &key,
            None,
            Some("codex_app_server_credential_unavailable"),
            12 * MINUTE,
        )
        .await
        .unwrap();
    failed(&state, "daily", 13, "refused").await;
    failed(&state, "daily", 14, "refused").await;
    tick(&state, 24 * MINUTE).await.unwrap();
    assert_eq!(reason(&state, &key).await, "folder_trust");
    assert_eq!(
        shown(&state, "daily").await["autoPause"]["reason"],
        "start_failed"
    );
}

#[tokio::test]
async fn a_provider_without_hooks_never_starts_a_background_hmux_query() {
    let (root, mut state, start, _, _) = started().await;
    // The runtime selection, which can change after launch, names the provider.
    sqlx::query("UPDATE agent_runtime_selections SET provider_id = 'kimi', selection_json = json_set(selection_json, '$.providerId', 'kimi')")
        .execute(&database(&state).await).await.unwrap();
    let probe = root.path().join("probe");
    let hmux = root.path().join("log-query");
    write_fixture_executable(&hmux, format!("#!/bin/sh\ntouch '{}'\n", probe.display()));
    state.hmux_identity = resolve_hmux_toolchain_identity(
        &hmux,
        &state.hmux_identity.runtime_executable_path,
        &state.hmux_identity.discovery_root,
    )
    .unwrap();
    tick(&state, start + 10 * MINUTE).await.unwrap();
    assert!(!probe.exists());
    assert_eq!(reason(&state, "run-daily-2").await, Value::Null);
    assert!(
        probe.exists(),
        "an explicit inspection still reads the terminal"
    );
}

#[tokio::test]
async fn a_review_resumes_after_the_last_slow_schedule() {
    let (root, state, _, _) = fixture(vec![LaunchOutcome::Succeed; 8]).await;
    prepare_project(&root, &state).await;
    for index in 0..8 {
        let id = format!("slow-{index}");
        state.store.put_schedule(&schedule(&id), 0).await.unwrap();
        claim(&state, &id, 1).await;
    }
    // Include the tail in the setup pass so the next review starts at slow-0.
    three_failures(&state, "tail").await;
    tick(&state, 3 * MINUTE).await.unwrap();
    let agents = state.store.scheduled_agents().await.unwrap();
    assert_eq!(agents.len(), 8);
    sqlx::query("UPDATE schedule_occurrences SET updated_at_ms = 180000 WHERE state = 'started'")
        .execute(&database(&state).await)
        .await
        .unwrap();
    let _guard = crate::HMUX_TEST_QUERY_LOCK.lock().await;
    for minute in [13, 14] {
        let work = tick(&state, minute * MINUTE);
        tokio::pin!(work);
        tokio::select! {
            _ = &mut work => panic!("the Hosts were never inspected"),
            _ = async {
                while !agents.iter().all(|agent| state.agent_operations.in_use(agent)) {
                    tokio::task::yield_now().await;
                }
            } => {}
        }
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(4)).await;
        tokio::time::resume();
        work.await.unwrap();
        assert_eq!(shown(&state, "tail").await["enabled"], minute == 13);
    }
}

async fn three_failures(state: &ServiceState, id: &str) {
    state.store.put_schedule(&schedule(id), 0).await.unwrap();
    for minute in 1..=3 {
        failed(state, id, minute, "refused").await;
    }
}

/// v0.3.84 may write to this store. It turns a paused schedule on and leaves
/// the pause, which it doesn't know, beside it.
#[tokio::test]
async fn a_schedule_that_an_older_backend_turned_on_again_is_read_changed_and_counted_anew() {
    let (_root, state, _, _) = fixture(vec![]).await;
    three_failures(&state, "daily").await;
    three_failures(&state, "other").await;
    tick(&state, 13 * MINUTE).await.unwrap();
    assert!(shown(&state, "daily").await.get("autoPause").is_some());
    sqlx::query(
        "UPDATE schedules SET schema_version = 1, revision = 3, enabled = 1, \
         updated_at_ms = ?, deleted_at_ms = NULL WHERE schedule_id = 'daily'",
    )
    .bind(14 * MINUTE)
    .execute(&database(&state).await)
    .await
    .unwrap();

    let body = json!({"schemaVersion":1,"maxItems":10});
    let list = read(&state, "schedule.list", body, true).await;
    assert_eq!(list["schedules"].as_array().unwrap().len(), 2);
    let on = shown(&state, "daily").await;
    assert_eq!(on["enabled"], true);
    assert!(on.get("autoPause").is_none());
    tick(&state, 15 * MINUTE).await.unwrap();
    assert_eq!(shown(&state, "daily").await["enabled"], true);

    let mut request = schedule("daily");
    request.name = "Renamed".into();
    request.expected_revision = 3;
    request.idempotency_key = "rename".into();
    state
        .store
        .put_schedule(&request, 16 * MINUTE)
        .await
        .unwrap();
    tick(&state, 17 * MINUTE).await.unwrap();
    assert_eq!(shown(&state, "daily").await["enabled"], true);

    for minute in 18..=20 {
        failed(&state, "daily", minute, "refused").await;
    }
    tick(&state, 30 * MINUTE).await.unwrap();
    assert_eq!(shown(&state, "daily").await["enabled"], false);
}

#[tokio::test]
async fn what_a_later_version_stored_hides_neither_the_schedule_nor_its_runs() {
    let (_root, state, _, _) = fixture(vec![]).await;
    three_failures(&state, "daily").await;
    let store = database(&state).await;
    for (key, later) in [
        (
            "run-daily-2",
            r#"{"kind":"blocked","reason":"later","turn":0}"#,
        ),
        ("run-daily-3", r#"{"kind":"later","why":1}"#),
    ] {
        sqlx::query("UPDATE schedule_occurrences SET progress_json = ? WHERE idempotency_key = ?")
            .bind(later)
            .bind(key)
            .execute(&store)
            .await
            .unwrap();
    }
    let body = json!({"schemaVersion":1,"maxItems":10});
    let runs = read(&state, "schedule.occurrences", body.clone(), true).await;
    assert_eq!(runs["occurrences"].as_array().unwrap().len(), 3);
    for key in ["run-daily-2", "run-daily-3"] {
        assert_eq!(reason(&state, key).await, Value::Null, "{key}");
    }

    // This version judges them itself.
    tick(&state, 13 * MINUTE).await.unwrap();
    assert_eq!(reason(&state, "run-daily-2").await, "start_failed");
    assert_eq!(shown(&state, "daily").await["enabled"], false);

    for (later, at_ms) in [
        (r#"{"reason":"later","atMs":60000,"until":1}"#, MINUTE),
        (r#"{"because":"later"}"#, 13 * MINUTE),
    ] {
        sqlx::query("UPDATE schedules SET auto_pause_json = ?")
            .bind(later)
            .execute(&store)
            .await
            .unwrap();
        let list = read(&state, "schedule.list", body.clone(), true).await;
        assert_eq!(list["schedules"][0]["enabled"], false);
        assert_eq!(
            list["schedules"][0]["autoPause"],
            json!({"reason":"unknown","atMs":at_ms})
        );
    }
}

#[tokio::test]
async fn pre_migration_rows_cannot_pause_a_repaired_schedule() {
    let (_root, state, _, _) = fixture(vec![]).await;
    three_failures(&state, "daily").await;
    sqlx::query("UPDATE schedule_occurrences SET progress_json = NULL")
        .execute(&database(&state).await)
        .await
        .unwrap();
    tick(&state, 13 * MINUTE).await.unwrap();
    assert_eq!(shown(&state, "daily").await["enabled"], true);
    assert_eq!(reason(&state, "run-daily-3").await, Value::Null);
    failed(&state, "daily", 14, "refused").await;
    tick(&state, 24 * MINUTE).await.unwrap();
    assert_eq!(shown(&state, "daily").await["enabled"], true);
    assert_eq!(reason(&state, "run-daily-14").await, "start_failed");
}

#[tokio::test]
async fn only_a_target_change_restarts_the_count() {
    let (_root, state, _, _) = fixture(vec![]).await;
    for id in ["changed", "renamed"] {
        let mut request = schedule(id);
        state.store.put_schedule(&request, 0).await.unwrap();
        for minute in 1..=2 {
            failed(&state, id, minute, "refused").await;
        }
        request.expected_revision = 1;
        request.idempotency_key = format!("edit-{id}");
        request.name = "Renamed".into();
        request.timezone = "Asia/Seoul".into();
        if id == "changed" {
            let dure_app::ScheduleTargetV1::RunTemplate(template) = &mut request.target else {
                unreachable!()
            };
            template.prompt = "Another task".into();
        }
        state
            .store
            .put_schedule(&request, 3 * MINUTE)
            .await
            .unwrap();
        failed(&state, id, 4, "refused").await;
    }
    tick(&state, 14 * MINUTE).await.unwrap();
    assert_eq!(shown(&state, "renamed").await["enabled"], false);
    assert_eq!(shown(&state, "changed").await["enabled"], true);
}

#[tokio::test]
async fn review_excludes_manual_older_and_disabled_runs_but_counts_old_start_failures() {
    let (_root, state, _, _) = fixture(vec![]).await;
    for id in ["off", "on", "gone"] {
        three_failures(&state, id).await;
    }
    let db = database(&state).await;
    sqlx::query("UPDATE schedules SET enabled = 0 WHERE schedule_id = 'off'")
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("UPDATE schedules SET deleted_at_ms = 1 WHERE schedule_id = 'gone'")
        .execute(&db)
        .await
        .unwrap();
    failed(&state, "on", 4, "refused").await;
    state
        .store
        .run_schedule_once(&schedule("on").schedule_id, 1, "manual", 0)
        .await
        .unwrap();
    state
        .store
        .finish_schedule_launch("manual", None, Some("refused"), 0)
        .await
        .unwrap();
    tick(&state, 14 * MINUTE).await.unwrap();
    for key in ["run-off-1", "run-gone-3", "run-on-1", "manual"] {
        assert_eq!(reason(&state, key).await, Value::Null, "{key}");
    }
    assert_eq!(shown(&state, "on").await["enabled"], false);
    three_failures(&state, "old").await;
    tick(&state, 1444 * MINUTE).await.unwrap();
    assert_eq!(shown(&state, "old").await["enabled"], false);
    assert_eq!(reason(&state, "run-old-3").await, "start_failed");
}

#[tokio::test]
async fn a_day_of_probes_starts_at_launch_after_a_long_folder_hold() {
    use dure_app::{ScheduleBlockReasonV1, ScheduleProgressV1};
    let (_root, state, start, path, host) = started().await;
    let launch = start + 2 * 1440 * MINUTE;
    sqlx::query("UPDATE schedule_occurrences SET updated_at_ms = ? WHERE state = 'started'")
        .bind(launch)
        .execute(&database(&state).await)
        .await
        .unwrap();
    let key = "run-daily-2";
    let (run, _) = state.store.schedule_occurrence(key).await.unwrap().unwrap();
    state
        .store
        .record_schedule_progress(
            &run,
            ScheduleProgressV1::Blocked {
                reason: ScheduleBlockReasonV1::FolderTrust,
                turn: 0,
            },
        )
        .await
        .unwrap();
    fs::write(path, host.to_string()).unwrap();
    tick(&state, launch + 10 * MINUTE).await.unwrap();
    let (run, _) = state.store.schedule_occurrence(key).await.unwrap().unwrap();
    assert_eq!(run.progress, Some(ScheduleProgressV1::Progressed));
}

#[tokio::test]
async fn an_unjudged_terminal_older_than_a_day_is_left_alone() {
    let (_root, state, start, path, host) = started().await;
    fs::write(path, host.to_string()).unwrap();
    tick(&state, start + 1441 * MINUTE).await.unwrap();
    let (run, _) = state
        .store
        .schedule_occurrence("run-daily-2")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(run.progress, Some(dure_app::ScheduleProgressV1::Undecided));
}

#[tokio::test]
async fn two_frozen_hosts_cannot_keep_the_third_run_out_of_the_review() {
    let (root, state, _, _) = fixture(vec![LaunchOutcome::Succeed; 2]).await;
    prepare_project(&root, &state).await;
    state
        .store
        .put_schedule(&schedule("daily"), 0)
        .await
        .unwrap();
    failed(&state, "daily", 1, "refused").await;
    for minute in 2..=3 {
        claim(&state, "daily", minute).await;
    }
    tick(&state, 3 * MINUTE).await.unwrap();
    sqlx::query("UPDATE schedule_occurrences SET updated_at_ms = 180000 WHERE state = 'started'")
        .execute(&database(&state).await)
        .await
        .unwrap();
    let agents = state.store.scheduled_agents().await.unwrap();
    assert_eq!(agents.len(), 2);
    let guard = crate::HMUX_TEST_QUERY_LOCK.lock().await;
    let work = tick(&state, 13 * MINUTE);
    tokio::pin!(work);
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..2 {
        tokio::select! {
            _ = &mut work => panic!("review ended before both probes"),
            _ = async {
                loop {
                    if let Some(agent) = agents.iter().find(|id| !seen.contains(*id) && state.agent_operations.in_use(id)) {
                        seen.insert(agent.clone());
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            } => {}
        }
        tokio::time::pause();
        tokio::time::advance(Duration::from_millis(1400)).await;
        tokio::time::resume();
    }
    work.await.unwrap();
    drop(guard);
    assert_eq!(reason(&state, "run-daily-1").await, "start_failed");
    assert_eq!(shown(&state, "daily").await["enabled"], true);
}

#[tokio::test]
async fn a_due_schedule_beyond_the_first_list_page_starts_once() {
    let (root, state, launcher, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    prepare_schedule(&root, &state).await;
    for index in 0..128 {
        let mut earlier = schedule(&format!("daily-{index}"));
        earlier.expression = "0 9 * * *".into();
        state.store.put_schedule(&earlier, 60_000).await.unwrap();
    }
    let (page, complete) = state.store.schedules(128).await.unwrap();
    assert_eq!(page.len(), 128);
    assert!(!complete);
    assert!(
        page.iter()
            .all(|s| s.schedule_id.as_str() != "every-minute")
    );

    tick(&state, 120_000).await.unwrap();
    tick(&state, 150_000).await.unwrap();
    assert_eq!(launcher.requests().len(), 1);
}

async fn independent_schedules(fault: &'static str) {
    let (_root, state, _, _) = fixture(vec![]).await;
    three_failures(&state, "bad").await;
    three_failures(&state, "other").await;
    let mut due = schedule("due");
    due.expression = "13 * * * *".into();
    state.store.put_schedule(&due, 0).await.unwrap();
    sqlx::query(fault)
        .execute(&database(&state).await)
        .await
        .unwrap();
    let _ = tick(&state, 13 * MINUTE).await;
    assert_eq!(shown(&state, "other").await["enabled"], false);
    assert_eq!(
        state
            .store
            .schedule_occurrences(Some(&due.schedule_id), 2)
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn a_bad_occurrence_does_not_hide_other_schedules() {
    independent_schedules(
        "UPDATE schedule_occurrences SET progress_json = 'bad' WHERE schedule_id = 'bad'",
    )
    .await;
}

#[tokio::test]
async fn a_bad_schedule_does_not_hide_other_schedules() {
    independent_schedules(
        "UPDATE schedules SET run_template_json = 'bad' WHERE schedule_id = 'bad'",
    )
    .await;
}

#[tokio::test]
async fn a_progress_write_failure_does_not_hide_other_schedules() {
    independent_schedules("CREATE TRIGGER refuse_progress BEFORE UPDATE OF progress_json ON schedule_occurrences WHEN NEW.schedule_id = 'bad' BEGIN SELECT RAISE(ABORT, 'lost progress'); END").await;
}

#[tokio::test]
async fn the_whole_review_has_one_deadline_and_the_due_minute_still_fires() {
    let (_root, state, start, _, _) = started().await;
    let mut due = schedule("due");
    let dure_app::ScheduleTargetV1::RunTemplate(template) = &mut due.target else {
        unreachable!()
    };
    template.project_id = dure_app::ProjectIdV1::new("gone").unwrap();
    due.expression = "13 * * * *".into();
    state.store.put_schedule(&due, 0).await.unwrap();
    let agent = state
        .store
        .agent_spawn_receipt_by_idempotency_key("run-daily-2")
        .await
        .unwrap()
        .unwrap()
        .plan
        .agent_id;
    let guard = crate::HMUX_TEST_QUERY_LOCK.lock().await;
    let work = tick(&state, start + 10 * MINUTE + 59_999);
    tokio::pin!(work);
    tokio::select! {
        _ = &mut work => panic!("the Host was never inspected"),
        _ = async { while !state.agent_operations.in_use(&agent) { tokio::task::yield_now().await; } } => {}
    }
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(4)).await;
    tokio::time::resume();
    let result = tokio::time::timeout(Duration::from_secs(5), work).await;
    drop(guard);
    result
        .expect("the review must not wait for this Host")
        .unwrap();
    let runs = state
        .store
        .schedule_occurrences(Some(&due.schedule_id), 2)
        .await
        .unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].trigger.scheduled_for_ms(), Some(13 * MINUTE));
    assert_eq!(reason(&state, "run-daily-2").await, Value::Null);
}

#[tokio::test]
async fn schedule_list_shows_only_removal_pauses_to_clients_that_read_them() {
    let (root, state, _, _) = fixture(vec![]).await;
    prepare_project(&root, &state).await;
    let form = ScheduleForm::of(&[
        "schedule.removal_pause_v1".into(),
        "schedule.progress_v1".into(),
    ]);
    three_failures(&state, "auto").await;
    tick(&state, 13 * MINUTE).await.unwrap();
    let mut put = serde_json::to_value(schedule("daily")).unwrap();
    let list = json!({"schemaVersion":1,"maxItems":10});
    for (rev, on) in [true, false, true, false, true].into_iter().enumerate() {
        put["expectedRevision"] = rev.into();
        put["idempotencyKey"] = format!("daily-{rev}").into();
        put["enabled"] = on.into();
        if rev == 3 {
            put["pausedByRemoval"] = true.into();
        } else {
            put.as_object_mut().unwrap().remove("pausedByRemoval");
        }
        schedule_runtime::invoke(&state, form, "schedule.put", &put)
            .await
            .unwrap();
        let rows = schedule_runtime::invoke(&state, form, "schedule.list", &list)
            .await
            .unwrap();
        let auto = &rows["schedules"][0];
        assert!(auto.get("autoPause").is_some());
        assert!(auto.get("pausedByRemoval").is_none());
        let daily = &rows["schedules"][1];
        assert_eq!(daily["enabled"], on);
        assert_eq!(
            daily.get("pausedByRemoval"),
            (rev == 3).then_some(&Value::Bool(true))
        );
        assert!(daily.get("autoPause").is_none());
        let older = read(&state, "schedule.list", list.clone(), true).await;
        assert!(older["schedules"][1].get("pausedByRemoval").is_none());
    }
}

/// Released CLIs refuse a whole answer over a key they don't know (#3734).
#[tokio::test]
async fn only_a_client_that_reads_account_keeps_is_told_which_one_stopped_a_run() {
    let (root, state, _, _) = fixture(vec![]).await;
    prepare_project(&root, &state).await;
    state
        .store
        .put_schedule(&schedule("daily"), 0)
        .await
        .unwrap();
    failed(
        &state,
        "daily",
        1,
        dure_app::PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1,
    )
    .await;
    crate::project_accounts::name_project(&state, "notes");
    crate::project_accounts::keep_for(&state.home, "codex", "default", "notes");
    let list = json!({"schemaVersion":1,"maxItems":10});
    let inspect = json!({"schemaVersion":1,"idempotencyKey":"run-daily-1"});
    for (operation, body) in [
        ("schedule.occurrences", list),
        ("schedule.inspect", inspect),
    ] {
        let run = |answer: Value| {
            let one = answer.get("occurrence").cloned();
            one.unwrap_or_else(|| answer["occurrences"][0].clone())
        };
        let older = run(read(&state, operation, body.clone(), true).await);
        assert_eq!(
            older["errorCode"],
            dure_app::PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1
        );
        assert!(older.get("accountKeep").is_none(), "{older}");
        let form = ScheduleForm::of(&[dure_app::ACCOUNT_KEEPS_CAPABILITY_V1.into()]);
        let current = run(schedule_runtime::invoke(&state, form, operation, &body)
            .await
            .unwrap());
        assert_eq!(
            current["accountKeep"]["keptFor"],
            json!(["notes"]),
            "{current}"
        );
    }
}
