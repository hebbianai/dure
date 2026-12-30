use super::*;
use crate::child_result_delivery::{self, ChildResultDeliveries};
use crate::workflow_tests::child_result_delivery_tests::BusyLead;
use dure_app::{AGENT_START_QUEUE_MEMORY_GUARD_CAPABILITY as MEMORY_GUARD, DomainStore};

async fn enqueue(state: &ServiceState, lead: &BusyLead) -> (String, dure_app::QueueItemIdV1) {
    let workers = [&lead.runs[0].plan.agent_id];
    let reporters: Vec<_> = lead.runs.iter().skip(1).map(|r| &r.plan.agent_id).collect();
    let caller = json!({"agentId":"chat-coordinator"});
    let plan = crate::agent_compaction::hand_off::apply(
        state,
        &json!({
            "schemaVersion":1,"caller":caller,"retryKey":"review","brief":"Review",
            "reporters":reporters,"workers":workers
        }),
    )
    .await
    .unwrap();
    assert_eq!(plan["state"], "start", "{plan}");
    let key = plan["key"].as_str().unwrap().to_owned();
    let mut start = start_body(&key, "codex", "Review");
    start["parentAgent"] = caller.clone();
    start["startedByAgent"] = json!(true);
    start["permissionOverride"] = json!("require_approvals");
    set_memory(
        state,
        Some(MemoryPressure {
            compressed_bytes: Some(25 << 30),
            physical_memory_bytes: Some(48 << 30),
            linux_full_avg10: None,
        }),
    );
    let caps = vec![
        CAPABILITY.into(),
        MEMORY_GUARD.into(),
        "agent_manager.notices.v1".into(),
    ];
    let queued = call_with_caps(
        state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1, "idempotencyKey": key, "onlyWhenMemoryShort": true,
            "callerClaim": caller, "handOffWorkers": workers, "handOffReporters": reporters, "start": start,
        }),
        caps,
    ).await.unwrap();
    assert_eq!(queued["queued"], true);
    set_memory(state, None);
    let id = dure_app::queue_id_for_key(&state.descriptor.backend_id, &key).unwrap();
    (key, id)
}

#[tokio::test]
async fn queued_hand_off_retries_a_prepared_steer_without_relaunching() {
    pending_steer(false).await;
}

#[tokio::test]
async fn queued_hand_off_stops_retrying_ten_minutes_after_launch() {
    pending_steer(true).await;
}

async fn pending_steer(expires: bool) {
    let (root, state, launcher, _) = queue_backend(vec![LaunchOutcome::Succeed; 2]).await;
    let lead = BusyLead::start(&state, &["worker"]).await;
    let run = &lead.runs[0];
    let (key, id) = enqueue(&state, &lead).await;
    lead.report(&state, 0, "waiting", ("none", None), "1");
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    let input = state
        .store
        .child_result_notice(&run.operation_id)
        .await
        .unwrap()
        .unwrap()
        .heard_part
        .unwrap()
        .input_id;
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        root.path().join("domain.sqlite").display()
    ))
    .await
    .unwrap();
    let effect = async |status: &str| {
        let changed =
            sqlx::query("UPDATE agent_turn_effects SET state=?1 WHERE client_message_id=?2")
                .bind(status)
                .bind(input.as_str())
                .execute(&pool)
                .await
                .unwrap();
        assert_eq!(changed.rows_affected(), 1);
    };
    effect("prepared").await;
    let before = launcher.requests().len();
    agent_start_queue::tick(&state, now_ms().unwrap())
        .await
        .unwrap();
    assert!(state.store.queued_agent_start(&id).await.unwrap().is_some());
    assert!(state.store.notice_parents().await.unwrap().is_empty());
    let launch = state
        .store
        .agent_spawn_receipt_by_idempotency_key(&key)
        .await
        .unwrap()
        .unwrap();
    if expires {
        agent_start_queue::tick(&state, launch.updated_at_ms + 599_999)
            .await
            .unwrap();
        assert!(state.store.queued_agent_start(&id).await.unwrap().is_some());
    } else {
        let started = call(
            &state,
            START_NOW_OPERATION,
            json!({"schemaVersion":1,"queueId":id}),
        )
        .await
        .unwrap();
        assert_eq!(started["alreadyStarted"], true);
        assert_eq!(started["agentId"], json!(launch.plan.agent_id));
        assert_eq!(started["operationId"], json!(launch.operation_id));
        assert!(state.store.queued_agent_start(&id).await.unwrap().is_some());
        assert!(state.store.notice_parents().await.unwrap().is_empty());
        effect("accepted").await;
    }
    agent_start_queue::tick(
        &state,
        launch.updated_at_ms + if expires { 600_000 } else { 1_000 },
    )
    .await
    .unwrap();
    assert_eq!(launcher.requests().len(), before + 1);
    assert!(state.store.queued_agent_start(&id).await.unwrap().is_none());
    assert_eq!(
        state
            .store
            .notice_parents()
            .await
            .unwrap()
            .get(&run.plan.agent_id),
        (!expires).then_some(&launch.plan.agent_id)
    );
}

#[tokio::test]
async fn queued_hand_off_outlives_the_caller_and_tells_the_reporter() {
    removed_caller(false).await;
}

#[tokio::test]
async fn cancelling_the_queue_releases_a_removed_callers_hand_off() {
    removed_caller(true).await;
}

async fn removed_caller(cancel: bool) {
    let (root, state, launcher, delivery) = queue_backend(vec![LaunchOutcome::Succeed; 3]).await;
    let mut lead = BusyLead::start(&state, &["worker", "reporter"]).await;
    // Delivery to a terminal requires a known provider conversation.
    let reporter = state
        .store
        .agent_checkpoint_binding_authority(&lead.runs[1].plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    state
        .store
        .converge_agent_checkpoint_provider_conversation(&reporter, "reporter-conversation")
        .await
        .unwrap();
    let (key, id) = enqueue(&state, &lead).await;
    lead.end_turn(&state).await;
    let caller = AgentIdV1::new("chat-coordinator").unwrap();
    crate::service_fixture::put_to_rest(&state, &caller, "lead-rest").await;
    let body = crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
        schema_version: 1,
        agent_id: caller.clone(),
    };
    crate::agent_runtime_remove_apply::apply(&state, "remove-lead", body)
        .await
        .unwrap();
    assert!(!state.store.agent_present(&caller).await.unwrap());
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        root.path().join("domain.sqlite").display()
    ))
    .await
    .unwrap();
    let reserved = || {
        sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM agent_hand_offs WHERE agent_id=?1)",
        )
        .bind(caller.as_str())
        .fetch_one(&pool)
    };
    assert!(reserved().await.unwrap());
    if cancel {
        state.store.remove_queued_agent_start(&id).await.unwrap();
    } else {
        agent_start_queue::tick(&state, now_ms().unwrap())
            .await
            .unwrap();
        assert_eq!(launcher.requests().len(), 3);
        let launch = state
            .store
            .agent_spawn_receipt_by_idempotency_key(&key)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            state
                .store
                .notice_parents()
                .await
                .unwrap()
                .get(&lead.runs[0].plan.agent_id),
            Some(&launch.plan.agent_id)
        );
        let note = format!(
            "Send future reports on this work to {}",
            launch.plan.agent_id
        );
        assert_eq!(
            delivery
                .requests()
                .iter()
                .filter(
                    |r| r.session.session_id == reporter.binding.session_id.as_str()
                        && r.handoff.contains(&note)
                )
                .count(),
            1
        );
    }
    assert!(state.store.queued_agent_start(&id).await.unwrap().is_none());
    assert!(!reserved().await.unwrap());
}
