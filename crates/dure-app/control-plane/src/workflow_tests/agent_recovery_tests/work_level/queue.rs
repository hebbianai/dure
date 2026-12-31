use super::*;

// Simulate a recoverable failure before any launch. The first plan remains
// in the journal. Only a new attempt is allowed to consult the edited list.
async fn fail_first_worktree_stage(
    state: &ServiceState,
    receipt: &dure_app::AgentSpawnJournalReceiptV1,
) {
    use dure_app::{AgentSpawnJournalEventBodyV1::*, AgentSpawnStageInputsV1, AgentSpawnStageV1};
    let plan = &receipt.plan;
    let inputs = AgentSpawnStageInputsV1::Worktree {
        workspace_id: plan.workspace_id.clone(),
        project_root_id: plan.authority.root_id.clone(),
        repository_id: plan.authority.repository_id.clone(),
        policy: plan.request.worktree.clone(),
    };
    let events = [
        StagePrepared { attempt: 1, inputs },
        StageFailed {
            stage: AgentSpawnStageV1::Worktree,
            attempt: 1,
            error_code: "fixture_failed".into(),
            error_detail: None,
            may_have_written: None,
        },
    ];
    for (sequence, body) in (2..).zip(events) {
        let updated = state
            .store
            .append_agent_spawn_event(&dure_app::AgentSpawnJournalEventV1 {
                event_id: dure_app::OperationEventIdV1::new(format!("queue-retry-{sequence}"))
                    .unwrap(),
                operation_id: plan.operation_id.clone(),
                sequence,
                plan_token: plan.plan_token.clone(),
                body,
                recorded_at_ms: receipt.updated_at_ms,
            })
            .await
            .unwrap();
        if sequence == 3 {
            assert_eq!(
                updated.state,
                dure_app::AgentSpawnJournalStateV1::RetryRequired
            );
        }
    }
}

const QUEUE_CAPS: [&str; 4] = [
    dure_app::AGENT_START_QUEUE_CAPABILITY,
    PROVIDER,
    CAP,
    dure_app::QUEUED_WORK_LEVEL_CAPABILITY,
];
const MODEL: &str = "claude-opus-5-6";

fn enqueue(direct: &BackendRequest) -> BackendRequest {
    let mut queued = direct.clone();
    queued.operation = dure_app::AGENT_START_QUEUE_ENQUEUE_OPERATION.into();
    queued.body = json!({"schemaVersion":1,"idempotencyKey":direct.body["idempotencyKey"],"start":direct.body});
    queued.expected.required_capabilities = QUEUE_CAPS.into_iter().map(String::from).collect();
    queued
}

async fn queue_fixture() -> (TempDir, Arc<ServiceState>, TempDir, Value) {
    let now = now_ms().unwrap() / 1000;
    let (root, mut owner, _, _) = recovery_pool_fixture_on(
        "claude",
        None,
        &["east", "west"],
        &[],
        |state, home| {
            logins_signed_in(state, home);
            let read = |id: &str, used: i64| {
                json!({"credentialId":id,"capturedAt":now,"attemptedAt":now,
            "windows":[{"id":"week","kind":"weekly","usedPercent":used,"resetsAt":now+86_400}]})
            };
            fs::write(
                home.join("claude-usage-snapshots.json"),
                json!({"schemaVersion":1,
            "snapshots":[read("east",10),read("west",80)]})
                .to_string(),
            )
            .unwrap();
            false
        },
        None,
    )
    .await;
    use crate::service_fixture::{FakeLauncher, LaunchOutcome};
    let state = Arc::get_mut(&mut owner).unwrap();
    // Applying the recorded plan reads the original start note. Give it
    // the same isolated message store as the other queue fixtures.
    state.phone_hub.host(std::sync::Weak::new()).await.unwrap();
    state.credential_aware_workflow_launcher =
        Arc::new(FakeLauncher::new([LaunchOutcome::Fail("fixture_stopped")]));
    state.agent_providers =
        Arc::new(provider_extension::test_local_agent_provider_registry_with_chat(&["claude"]));
    let project =
        crate::workflow_tests::child_result_delivery_tests::register_child_project(state).await;

    state
        .start_queue
        .tracker
        .set_load_override(Some(dure_app::ObservedComputerLoad {
            logical_cores: Some(8),
            physical_memory_bytes: Some(16 << 30),
            load_level: "normal",
            memory_level: "normal",
            is_busy: false,
        }));

    let catalog = json!({"schemaVersion":1,"models":[{"value":MODEL,"supportedEffortLevels":["high","xhigh"]}]});
    warm_catalogs(state, &catalog).await;
    (root, owner, project, catalog)
}

// Linked-account preparation requires profile links (#1954).
#[cfg(not(windows))]
#[tokio::test]
async fn work_level_queue_continues_a_direct_plan_after_the_list_changes() {
    let (_root, owner, _project, catalog) = queue_fixture().await;
    let state = owner.as_ref();
    let check = async {
        set(
            state,
            "medium",
            0,
            json!([{"providerId":"claude","model":MODEL,
            "effort":{"kind":"fixed","value":"high"}}]),
        )
        .await;
        let direct = start(
            state,
            "first-direct",
            json!({"kind":"medium","providerId":"claude","levelRevision":1}),
        );
        let prepared = dispatch(state, &direct).await.unwrap();
        let first: dure_app::AgentSpawnJournalReceiptV1 =
            serde_json::from_value(prepared["receipt"].clone()).unwrap();
        let item = dispatch(state, &enqueue(&direct)).await.unwrap();
        let id = dure_app::QueueItemIdV1::new(item["item"]["queueId"].as_str().unwrap()).unwrap();
        let Some(dure_app::QueuedStartEntryV1::Ready(waiting)) =
            state.store.queued_agent_start(&id).await.unwrap()
        else {
            panic!("missing direct plan in queue")
        };
        assert!(
            waiting.request.start_body["workLevel"]
                .get("levelRevision")
                .is_none()
        );
        set(state, "medium", 1, json!([])).await;
        crate::agent_start_queue::tick(state, now_ms().unwrap())
            .await
            .unwrap();
        // The stopped test launcher can only be reached after the same plan
        // has advanced. A revision conflict would leave it at Planned.
        let after = state
            .store
            .agent_spawn_receipt_by_idempotency_key("first-direct")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(after.plan, first.plan);
        assert!(after.last_sequence > first.last_sequence);
    };
    crate::provider_model_catalog::TEST_CATALOG
        .scope(catalog, check)
        .await;
}

#[tokio::test]
async fn work_level_queue_checks_the_current_list_before_planning_and_recovers_the_same_choice() {
    let (_root, owner, _project, catalog) = queue_fixture().await;
    let state = owner.as_ref();
    let level = json!({"kind":"medium","levelRevision":0,"providerId":"claude"});
    let mut direct = start(state, "queue-planned", level);
    let queued = enqueue(&direct);
    for drop in QUEUE_CAPS {
        let mut missing = queued.clone();
        missing
            .expected
            .required_capabilities
            .retain(|cap| cap != drop);
        assert_eq!(
            dispatch(state, &missing).await.unwrap_err().code,
            "backend_capability_required"
        );
    }
    let check = async {
        for field in ["model", "executionProfile", "accountChoice"] {
            let mut invalid = queued.clone();
            invalid.body["start"][field] = Value::Null;
            assert_eq!(
                dispatch(state, &invalid).await.unwrap_err().code,
                "agent_spawn_request_invalid",
                "{field}"
            );
            assert!(state.store.queued_agent_starts().await.unwrap().is_empty());
        }
        let item = dispatch(state, &queued).await.unwrap();
        assert!(item["item"]["queueId"].is_string());
        let choice = json!({"providerId":"claude","model":MODEL,"effort":{"kind":"auto","low":"high","high":"xhigh"}});
        let mut edit = orchestration_backend_request(state, "edit", "", Value::Null);
        edit.operation = crate::work_levels::PUT.into();
        edit.expected.required_capabilities = vec![crate::work_levels::CAPABILITY.into()];
        edit.body = json!({"schemaVersion":1,"level":"medium","expectedRevision":0,
            "change":{"kind":"set","choices":[choice]}});
        dispatch(state, &edit).await.unwrap();
        assert_eq!(
            dispatch(state, &queued).await.unwrap()["item"]["queueId"],
            item["item"]["queueId"]
        );
        let mut other = queued.clone();
        other.body["start"]["workLevel"]["kind"] = json!("easy");
        assert_eq!(
            dispatch(state, &other).await.unwrap_err().code,
            "agent_spawn_idempotency_conflict"
        );
        let id = dure_app::QueueItemIdV1::new(item["item"]["queueId"].as_str().unwrap()).unwrap();
        let Some(dure_app::QueuedStartEntryV1::Ready(waiting)) =
            state.store.queued_agent_start(&id).await.unwrap()
        else {
            panic!("missing queue entry")
        };
        let saved = &waiting.request.start_body;
        assert!(saved["workLevel"].get("levelRevision").is_none());
        direct.body = dure_app::queued_start_prepare_body(saved, "queue-planned");
        if cfg!(windows) {
            // Queue admission and idempotency are independent of registered
            // profile links. Preparing must still fail closed without them (#1954).
            let refusal = dispatch(state, &direct).await.unwrap_err();
            assert_eq!(refusal.code, "agent_spawn_no_provider_room");
            let details = refusal.details.unwrap();
            let logins = details["logins"].as_array().unwrap();
            assert_eq!(logins.len(), 2);
            assert!(logins.iter().all(|row| row["reason"] == "unconfirmed"));
            assert!(
                state
                    .store
                    .agent_spawn_receipt_by_idempotency_key("queue-planned")
                    .await
                    .unwrap()
                    .is_none()
            );
            return;
        }
        let prepared = dispatch(state, &direct).await.unwrap();
        let receipt = serde_json::from_value(prepared["receipt"].clone()).unwrap();
        let apply = dure_app::queued_start_apply_body(saved, "queue-planned", &receipt);
        assert_eq!(apply["effort"], "high");
        assert_eq!(apply["model"], MODEL);
        assert_eq!(apply["providerId"], "claude");
        assert!(apply.get("workLevel").is_none());
        set(state, "medium", 1, json!([])).await;
        // A direct retry may carry the original preview even though the queue
        // has prepared from a later list and recorded a different revision.
        direct.body["workLevel"]["levelRevision"] = json!(0);
        let replay = dispatch(state, &direct).await.unwrap();
        assert_eq!(replay["providerNotice"]["workLevel"]["levelRevision"], 1);
        assert_eq!(prepared["receipt"], replay["receipt"]);
        for change in [
            json!({"workLevel":{"kind":"easy"}}),
            json!({"workLevel":{"kind":"medium"}}),
            json!({"effort":"xhigh"}),
        ] {
            let mut different = queued.clone();
            different.body["start"]
                .as_object_mut()
                .unwrap()
                .extend(change.as_object().unwrap().clone());
            assert_eq!(
                dispatch(state, &different).await.unwrap_err().code,
                "agent_spawn_idempotency_conflict"
            );
        }
        let mut guarded = other.clone();
        guarded.body["onlyWhenMemoryShort"] = json!(true);
        guarded
            .expected
            .required_capabilities
            .push(dure_app::AGENT_START_QUEUE_MEMORY_GUARD_CAPABILITY.into());
        assert_eq!(
            dispatch(state, &guarded).await.unwrap_err().code,
            "agent_spawn_idempotency_conflict"
        );
        fail_first_worktree_stage(state, &receipt).await;
        // The previous plan cannot supply a model to the second attempt.
        // Both an empty list and an unsupported effort wait for an edit.
        let check_wait = async || {
            crate::agent_start_queue::tick(state, now_ms().unwrap())
                .await
                .unwrap();
            let Some(dure_app::QueuedStartEntryV1::Ready(entry)) =
                state.store.queued_agent_start(&id).await.unwrap()
            else {
                panic!("lost the waiting request")
            };
            assert!(
                matches!(entry.wait_reason,
                Some(dure_app::QueuedStartWaitReasonV1::ModelUnavailable {
                    model: None, from_launch: false, ref provider_id
                }) if provider_id == "auto"),
                "{:?}",
                entry.wait_reason
            );
            assert!(
                state
                    .store
                    .agent_spawn_receipt_by_idempotency_key("queue-planned-r1")
                    .await
                    .unwrap()
                    .is_none()
            );
        };
        check_wait().await;
        let put = async |revision, value: &str| {
            let mut change = edit.clone();
            change.body["expectedRevision"] = json!(revision);
            change.body["change"]["choices"][0]["effort"] = json!({"kind":"fixed","value":value});
            dispatch(state, &change).await.unwrap()
        };
        assert_eq!(put(2, "low").await["conflict"], false);
        check_wait().await;
        assert_eq!(put(3, "xhigh").await["conflict"], false);
        // A normal tick sees the edited choice even before the old room
        // cache expires. No Start now request intervenes.
        crate::agent_start_queue::tick(state, now_ms().unwrap())
            .await
            .unwrap();
        let second = state
            .store
            .agent_spawn_receipt_by_idempotency_key("queue-planned-r1")
            .await
            .unwrap();
        let second = second.expect("an edit should unblock the next attempt");
        assert_eq!(json!(second.plan.request)["effort"], "xhigh");
        assert_ne!(second.operation_id, receipt.operation_id);
    };
    crate::provider_model_catalog::TEST_CATALOG
        .scope(catalog, check)
        .await;
}
