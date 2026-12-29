//! Exercise moves with the same live inboxes as child delivery.
use super::child_result_delivery_tests::{
    BusyLead, apply_registered_child, chat_coordinator, manage_coordinator, parent_reads_inbox,
    register_child_project, report_child, spawn_registered_child,
};
use super::*;
use crate::child_result_delivery::{ChildResultDeliveries, tick};

async fn change(
    state: &ServiceState,
    child: &AgentIdV1,
    choice: Value,
    caller: Value,
) -> Result<Value, BackendDispatchError> {
    crate::agent_manager::choose(
        state,
        &json!({
            "schemaVersion":1, "agentIds":[child], "managerChoice":choice, "caller":caller
        }),
    )
    .await
}

async fn children(state: &ServiceState, lead: &str) -> Vec<Value> {
    crate::agent_spawn_children::list(
        state,
        &json!({
            "schemaVersion":1, "parentAgent":{"agentId":lead}
        }),
        false,
    )
    .await
    .unwrap()["runs"]
        .as_array()
        .unwrap()
        .clone()
}

#[tokio::test]
async fn child_moves_to_terminal_and_open_approval_follows_back_once() {
    let (_root, state, _, wakes) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 4],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let terminal = manage_coordinator(&state).await;
    let busy = BusyLead::start(&state, &["worker"]).await;
    let worker = &busy.runs[0].plan.agent_id;
    let mut deliveries = ChildResultDeliveries::new(&state);
    tick(&state, &mut deliveries).await.unwrap();
    let choice = json!({"agentId":terminal});
    super::agent_manager_tests::choose(&state, &[worker.as_str()], choice.clone())
        .await
        .unwrap();
    assert_eq!(children(&state, "chat-coordinator").await.len(), 1);
    change(&state, worker, choice, Value::Null).await.unwrap();
    change(&state, worker, json!({"topLevel":true}), Value::Null)
        .await
        .unwrap();
    assert!(children(&state, "chat-coordinator").await.is_empty());
    assert_eq!(children(&state, terminal.as_str()).await.len(), 1);
    busy.report(&state, 0, "waiting", ("none", None), "1");
    tick(&state, &mut deliveries).await.unwrap();
    assert_eq!(wakes.requests().len(), 1);
    // The terminal coalesces wakes until its inbox has been read.
    parent_reads_inbox(&state, &context, "read-worker-turn").await;
    busy.report(
        &state,
        0,
        "working",
        ("approval_required", Some("attention-4")),
        "1",
    );
    tick(&state, &mut deliveries).await.unwrap();
    assert_eq!(wakes.requests().len(), 2);
    parent_reads_inbox(&state, &context, "read-open-approval").await;
    assert!(busy.provider.steered().is_empty());
    change(
        &state,
        worker,
        json!({"runParent":true}),
        json!({"agentId":terminal}),
    )
    .await
    .unwrap();
    for _ in 0..2 {
        tick(&state, &mut ChildResultDeliveries::new(&state))
            .await
            .unwrap();
    }
    assert_eq!(busy.provider.steered().len(), 1);
    assert!(busy.provider.steered()[0].contains("approval"));
    assert_eq!(wakes.requests().len(), 2);
    for destination in [json!({"agentId":terminal}), json!({"runParent":true})] {
        change(&state, worker, destination, Value::Null)
            .await
            .unwrap();
        tick(&state, &mut ChildResultDeliveries::new(&state))
            .await
            .unwrap();
    }
    assert_eq!(busy.provider.steered().len(), 1);
    assert_eq!(wakes.requests().len(), 2);
}

#[tokio::test]
async fn child_moves_to_chat_before_a_batch_flush_and_survives_restart() {
    let (_root, state, _, wakes) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed; 2],
        vec![DeliveryOutcome::Succeed; 2],
    )
    .await;
    prepare_exact_session_run(&state).await;
    let terminal = manage_coordinator(&state).await;
    let (coordinator, chat) = chat_coordinator(&state).await;
    let _repo = register_child_project(&state).await;
    let mut deliveries = ChildResultDeliveries::new(&state);
    deliveries.set_ending_coalesce(std::time::Duration::from_secs(600));
    let mut workers = Vec::new();
    for name in ["one", "two"] {
        let run = spawn_registered_child(
            &state,
            json!({"agentName":name, "idempotencyKey":name,
          "parentAgent":{"agentId":terminal}}),
        )
        .await;
        let host = state
            .store
            .agent_checkpoint_binding_authority(&run.plan.agent_id)
            .await
            .unwrap()
            .unwrap();
        report_child(
            &state,
            &host,
            if name == "one" { "exited" } else { "ready" },
            "working",
            ("none", None),
            "0",
        );
        workers.push(host);
    }
    tick(&state, &mut deliveries).await.unwrap();
    assert!(wakes.requests().is_empty());
    for worker in &workers {
        change(
            &state,
            &worker.binding.agent_id,
            json!({"agentId":"chat-coordinator"}),
            Value::Null,
        )
        .await
        .unwrap();
    }
    deliveries.advance_ending_coalesce();
    report_child(&state, &workers[1], "ready", "waiting", ("none", None), "1");
    tick(&state, &mut deliveries).await.unwrap();
    tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    assert!(wakes.requests().is_empty());
    // An idle Chat takes its queued batch when its next turn starts.
    crate::agent_conversation::continuation::advance(&state, &coordinator.binding.agent_id, None)
        .await
        .unwrap();
    assert_eq!(chat.inputs().len(), 1);
    assert!(chat.inputs()[0].contains("one"));
    assert!(chat.inputs()[0].contains("two"));
}

#[tokio::test]
async fn agent_manager_refuses_unrelated_callers_and_unproven_targets_and_keeps_notify_none() {
    let (_root, state, _, _) = fixture(vec![LaunchOutcome::Succeed; 2]).await;
    let busy = BusyLead::start(&state, &["worker", "next"]).await;
    let worker = &busy.runs[0];
    let id = &worker.plan.agent_id;
    let next = json!({"agentId":busy.runs[1].plan.agent_id});
    let lead = json!({"agentId":"chat-coordinator"});
    let unrelated = known_agent(&state, "unrelated", "project-one").await;
    let other = json!({"agentId":unrelated});
    for (caller, target, reason) in [
        (other.clone(), next.clone(), "agent_manager_not_parent"),
        (
            lead.clone(),
            other.clone(),
            "agent_manager_target_unrelated",
        ),
        (
            lead.clone(),
            json!({"agentId":unrelated,"startedBy":"chat-coordinator"}),
            "agent_manager_request_invalid",
        ),
    ] {
        let error = change(&state, id, target, caller).await.unwrap_err();
        assert_eq!(error.code, reason);
        if reason == "agent_manager_not_parent" {
            assert!(
                error.message.contains("chat-coordinator") && error.message.contains(id.as_str()),
                "{error:?}"
            );
        }
        assert!(state.store.notice_parents().await.unwrap().is_empty());
        assert!(
            state
                .store
                .agent_manager_choices(std::slice::from_ref(id))
                .await
                .unwrap()
                .is_empty()
        );
    }
    crate::child_result_policy::invoke(
        &state,
        crate::child_result_policy::PUT_OPERATION,
        &json!({"schemaVersion":1,"operationId":worker.operation_id,"notify":"none"}),
    )
    .await
    .unwrap();
    let changed = change(&state, id, next, lead).await.unwrap();
    assert_eq!(changed["leadsNotTold"], json!([id]));
    assert_eq!(children(&state, "chat-coordinator").await.len(), 1);
}

#[tokio::test]
async fn hand_off_with_workers_recovers_a_missing_finish_and_never_moves_twice() {
    let (_root, state, _, _) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed; 2],
        vec![DeliveryOutcome::Succeed],
    )
    .await;
    let busy = BusyLead::start(&state, &["worker"]).await;
    let id = &busy.runs[0].plan.agent_id;
    let req = json!({"schemaVersion":1,"caller":{"agentId":"chat-coordinator"},"retryKey":"one",
        "brief":"Review the tests","reporters":[],"workers":[id,"missing"]});
    let apply = crate::agent_compaction::hand_off::apply;
    let plan = apply(&state, &req).await.unwrap();
    assert_eq!(plan["state"], "start");
    assert_eq!(apply(&state, &req).await.unwrap(), plan);
    assert_eq!(children(&state, "chat-coordinator").await.len(), 1);
    let child = apply_registered_child(&state,json!({"parentAgent":{"agentId":"chat-coordinator"},
        "agentName":"reviewer","idempotencyKey":plan["key"],"permissionOverride":"require_approvals"}),
        Some("Review the tests")).await;
    let answer = apply(&state, &req).await.unwrap();
    assert_eq!(answer["workers"], 1);
    assert_eq!(answer["failedWorkers"], json!(["missing"]));
    assert_eq!(
        children(&state, child.plan.agent_id.as_str()).await.len(),
        1
    );
    change(&state, id, json!({"runParent":true}), Value::Null)
        .await
        .unwrap();
    assert_eq!(apply(&state, &req).await.unwrap()["replay"], true);
    assert!(
        children(&state, child.plan.agent_id.as_str())
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn child_move_serializes_with_delivery_and_removal_restores_the_starting_parent() {
    let (_root, state, _, wakes) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 2],
    )
    .await;
    prepare_exact_session_run(&state).await;
    let terminal = manage_coordinator(&state).await;
    let busy = BusyLead::start(&state, &["worker"]).await;
    let worker = &busy.runs[0].plan.agent_id;
    busy.report(&state, 0, "waiting", ("none", None), "1");
    let mut deliveries = ChildResultDeliveries::new(&state);
    tick(&state, &mut deliveries).await.unwrap();
    assert_eq!(busy.provider.steered().len(), 1);
    change(&state, worker, json!({"agentId":terminal}), Value::Null)
        .await
        .unwrap();
    tick(&state, &mut deliveries).await.unwrap();
    assert_eq!(busy.provider.steered().len() + wakes.requests().len(), 1);
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    sqlx::query("INSERT INTO agent_runtime_closes (operation_id,idempotency_key,agent_id,state,journal_revision,record_json,removal_json,created_at_ms,updated_at_ms) VALUES ('remove-parent','remove-parent',?,'stopped',2,'{}','{}',1,1)")
        .bind(terminal.as_str()).execute(&pool).await.unwrap();
    state
        .store
        .finish_agent_runtime_removal(&OperationIdV1::new("remove-parent").unwrap(), 30)
        .await
        .unwrap();
    assert_eq!(children(&state, "chat-coordinator").await.len(), 1);
    let before = busy.provider.steered().len();
    busy.report(
        &state,
        0,
        "working",
        ("approval_required", Some("attention-7")),
        "1",
    );
    tick(&state, &mut deliveries).await.unwrap();
    assert_eq!(busy.provider.steered().len(), before + 1);
}

#[tokio::test]
async fn child_move_withdraws_only_its_part_of_a_chat_queue() {
    let (_root, state, _, wakes) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed; 2],
        vec![DeliveryOutcome::Succeed; 2],
    )
    .await;
    prepare_exact_session_run(&state).await;
    let terminal = manage_coordinator(&state).await;
    let busy = BusyLead::start(&state, &["one", "two"]).await;
    busy.provider.lack_steering();
    for i in 0..2 {
        busy.report(&state, i, "waiting", ("none", None), "1");
    }
    let mut deliveries = ChildResultDeliveries::new(&state);
    tick(&state, &mut deliveries).await.unwrap();
    change(
        &state,
        &busy.runs[0].plan.agent_id,
        json!({"agentId":terminal}),
        Value::Null,
    )
    .await
    .unwrap();
    tick(&state, &mut deliveries).await.unwrap();
    assert_eq!(wakes.requests().len(), 1);
    for (i, run) in busy.runs.iter().enumerate() {
        let part = state
            .store
            .child_result_notice(&run.operation_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(part.pending.is_some(), i == 1);
    }
}

#[tokio::test]
async fn agent_manager_top_level_names_only_the_parent_still_hearing_results() {
    let (_root, state, _, _) = fixture(vec![LaunchOutcome::Succeed; 3]).await;
    let busy = BusyLead::start(&state, &["worker", "quiet", "sam"]).await;
    let [worker, quiet, next] = busy.runs.as_slice() else {
        panic!("expected three workers")
    };
    let alone = known_agent(&state, "alone", "project-one").await;
    let worker_id = &worker.plan.agent_id;
    let next_id = &next.plan.agent_id;
    let top = json!({"topLevel": true});
    let original = change(&state, worker_id, top.clone(), Value::Null)
        .await
        .unwrap();
    assert_eq!(
        original["noticeParents"][worker_id.as_str()],
        "chat-coordinator"
    );
    change(&state, worker_id, json!({"agentId":next_id}), Value::Null)
        .await
        .unwrap();
    crate::child_result_policy::invoke(
        &state,
        crate::child_result_policy::PUT_OPERATION,
        &json!({"schemaVersion":1,"operationId":quiet.operation_id,"notify":"none"}),
    )
    .await
    .unwrap();
    let answer = crate::agent_manager::choose(
        &state,
        &json!({
            "schemaVersion":1, "caller":null, "agentIds":[worker_id, quiet.plan.agent_id, alone],
            "managerChoice":top,
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        answer["noticeParents"],
        json!({(worker_id.as_str()):next_id})
    );
    assert_eq!(answer["names"][next_id.as_str()], "sam");
    assert_eq!(answer["leadsNotTold"], json!([quiet.plan.agent_id]));
}

#[tokio::test]
async fn agent_manager_keeps_person_started_and_runless_agents_listable() {
    let (_root, state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let _repo = register_child_project(&state).await;
    let run = spawn_registered_child(
        &state,
        json!({"agentName":"personal","idempotencyKey":"personal"}),
    )
    .await;
    let alone = known_agent(&state, "alone", "project-one").await;
    let next = known_agent(&state, "sam", "project-one").await;
    for caller in [Value::Null, json!({"agentId":next})] {
        for id in [&run.plan.agent_id, &alone] {
            let r = change(&state, id, json!({"agentId":next}), caller.clone())
                .await
                .unwrap();
            assert_eq!(r["listingOnly"], json!([id]));
        }
    }
}

#[tokio::test]
async fn hand_off_rejects_an_unrelated_reporter_even_when_moving() {
    let (_root, state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let _busy = BusyLead::start(&state, &["worker"]).await;
    let other = known_agent(&state, "other", "project-one").await;
    let lead = json!({"agentId":"chat-coordinator"});
    let apply = crate::agent_compaction::hand_off::apply;
    let req = json!({"schemaVersion":1,"caller":lead,"retryKey":"move","brief":"Review","workers":[other],"reporters":[other]});
    assert_eq!(apply(&state, &req).await.unwrap()["state"], "unrelated");
}

#[tokio::test]
async fn child_neither_current_nor_original_parent_can_review() {
    let (_root, state, _, _) = fixture(vec![LaunchOutcome::Succeed; 2]).await;
    let busy = BusyLead::start(&state, &["one", "two"]).await;
    let child = &busy.runs[0].plan.agent_id;
    let next = &busy.runs[1].plan.agent_id;
    change(&state, child, json!({"agentId":next}), Value::Null)
        .await
        .unwrap();
    for parent in [next, &AgentIdV1::new("chat-coordinator").unwrap()] {
        for (a, b) in [(child, parent), (parent, child)] {
            assert!(
                crate::pull_requests::review::independent(&state, a, b, 5)
                    .await
                    .is_err()
            );
        }
    }
}

async fn messages(state: &ServiceState, context: &Value, request: &str) -> Vec<Value> {
    let read =
        super::inbox_digest_tests::worker_read(state, context, request, &json!(0), 128, None).await;
    let mut out = Vec::new();
    for event in read["events"].as_array().unwrap() {
        if let Some(id) = event["kind"]["interactionId"].as_str() {
            out.push(super::child_result_delivery_tests::parent_message(state,context,id).await["common"].clone());
        }
    }
    out
}

#[tokio::test]
async fn child_unread_terminal_batch_follows_only_the_worker_that_moved() {
    let (_root, state, _, wakes) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed; 2],
        vec![DeliveryOutcome::Succeed; 4],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let terminal = manage_coordinator(&state).await;
    let busy = BusyLead::start(&state, &["amber", "violet"]).await;
    let mut deliveries = ChildResultDeliveries::new(&state);
    deliveries.set_ending_coalesce(std::time::Duration::ZERO);
    for (run, host) in busy.runs.iter().zip(&busy.children) {
        change(
            &state,
            &run.plan.agent_id,
            json!({"agentId":terminal}),
            Value::Null,
        )
        .await
        .unwrap();
        report_child(&state, host, "exited", "working", ("none", None), "0");
    }
    tick(&state, &mut deliveries).await.unwrap();
    assert_eq!(wakes.requests().len(), 1);
    change(
        &state,
        &busy.runs[0].plan.agent_id,
        json!({"runParent":true}),
        Value::Null,
    )
    .await
    .unwrap();
    let inbox = messages(&state, &context, "see-other").await;
    assert_eq!(inbox.len(), 1);
    let body = inbox[0].to_string();
    assert!(body.contains("violet") && !body.contains("amber"), "{body}");
    tick(&state, &mut deliveries).await.unwrap();
    assert_eq!(busy.provider.steered().len(), 1);
    assert!(busy.provider.steered()[0].contains("amber"));
}

#[tokio::test]
async fn child_unread_question_reopens_when_it_returns() {
    let (_root, state, _, wakes) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 4],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let terminal = manage_coordinator(&state).await;
    let busy = BusyLead::start(&state, &["worker"]).await;
    let id = &busy.runs[0].plan.agent_id;
    busy.report(
        &state,
        0,
        "working",
        ("input_required", Some("prompt-1")),
        "1",
    );
    for choice in [
        json!({"agentId":terminal}),
        json!({"runParent":true}),
        json!({"agentId":terminal}),
    ] {
        change(&state, id, choice, Value::Null).await.unwrap();
        tick(&state, &mut ChildResultDeliveries::new(&state))
            .await
            .unwrap();
    }
    let inbox = messages(&state, &context, "question-back").await;
    assert_eq!(inbox.len(), 1);
    assert!(!inbox[0].to_string().contains("no longer"), "{inbox:?}");
    assert_eq!(busy.provider.steered().len(), 1);
    assert_eq!(wakes.requests().len(), 2);
}

struct PausedWrite {
    prompts: FakePromptDeliverer,
    started: tokio::sync::Notify,
    resume: Arc<tokio::sync::Notify>,
}

impl WorkflowPromptDeliverer for PausedWrite {
    fn deliver(&self, request: WorkflowPromptDeliveryRequestV1) -> WorkflowPromptDeliveryFutureV1 {
        let result = self.prompts.deliver(request);
        let resume = self.resume.clone();
        self.started.notify_one();
        Box::pin(async move {
            resume.notified().await;
            result.await
        })
    }
}

#[tokio::test]
async fn child_move_waiting_for_a_write_does_not_block_links_or_children() {
    use tokio::time::{Duration, timeout};
    let (_root, mut state, _, wakes) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 4],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let terminal = manage_coordinator(&state).await;
    let busy = BusyLead::start(&state, &["worker"]).await;
    let worker = &busy.runs[0].plan.agent_id;
    change(&state, worker, json!({"agentId":terminal}), Value::Null)
        .await
        .unwrap();
    let write = Arc::new(PausedWrite {
        prompts: wakes.clone(),
        started: Default::default(),
        resume: Default::default(),
    });
    state.workflow_prompt_deliverer = write.clone();
    busy.report(&state, 0, "waiting", ("none", None), "1");
    let mut deliveries = ChildResultDeliveries::new(&state);
    let (sent, ()) = tokio::join!(tick(&state, &mut deliveries), async {
        timeout(Duration::from_secs(5), write.started.notified())
            .await
            .unwrap();
        let moved = change(&state, worker, json!({"runParent":true}), Value::Null);
        tokio::pin!(moved);
        assert!(
            timeout(Duration::from_millis(50), &mut moved)
                .await
                .is_err()
        );
        timeout(Duration::from_secs(2), async {
            crate::agent_manager::links(&state, &json!({"schemaVersion":1,"agentIds":[worker]}))
                .await
                .unwrap();
            assert_eq!(children(&state, terminal.as_str()).await.len(), 1);
        })
        .await
        .expect("readers should not wait for a prompt");
        parent_reads_inbox(&state, &context, "received").await;
        write.resume.notify_one();
        moved.await.unwrap();
    });
    sent.unwrap();
    tick(&state, &mut deliveries).await.unwrap();
    assert_eq!(wakes.requests().len(), 1);
    assert!(busy.provider.steered().is_empty());
}

async fn sql(state: &ServiceState) -> sqlx::SqlitePool {
    sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn agent_manager_refuses_an_ambiguous_session() {
    let (_root, state, _, _) = fixture(vec![LaunchOutcome::Succeed; 2]).await;
    let busy = BusyLead::start(&state, &["one", "two"]).await;
    let id = &busy.runs[0].plan.agent_id;
    let next = &busy.runs[1].plan.agent_id;
    let pool = sql(&state).await;
    for agent in [id, next] {
        sqlx::query("INSERT INTO agent_runtime_session_history VALUES ('shared','workspace',?,1)")
            .bind(agent.as_str())
            .execute(&pool)
            .await
            .unwrap();
    }
    let target = json!({"agentId":next});
    let claim = json!({"session":{"sessionId":"shared","workspaceId":"workspace"}});
    assert!(change(&state, id, target, claim).await.is_err());
    assert!(state.store.notice_parents().await.unwrap().is_empty());
}

#[tokio::test]
async fn child_unread_turn_moves_and_read_turn_never_repeats_at_start() {
    for read in [true, false] {
        let (_root, state, _, wakes) = fixture_with_delivery(
            vec![LaunchOutcome::Succeed],
            vec![DeliveryOutcome::Succeed; 3],
        )
        .await;
        let (context, _) = prepare_exact_session_run(&state).await;
        let terminal = manage_coordinator(&state).await;
        let busy = BusyLead::start(&state, &["worker"]).await;
        let id = &busy.runs[0].plan.agent_id;
        change(&state, id, json!({"agentId":terminal}), Value::Null)
            .await
            .unwrap();
        busy.report(&state, 0, "waiting", ("none", None), "1");
        let mut deliveries = ChildResultDeliveries::new(&state);
        tick(&state, &mut deliveries).await.unwrap();
        assert_eq!(wakes.requests().len(), 1);
        if read {
            parent_reads_inbox(&state, &context, "heard").await;
        }
        change(&state, id, json!({"runParent":true}), Value::Null)
            .await
            .unwrap();
        if !read {
            assert!(messages(&state, &context, "empty").await.is_empty());
        }
        tick(&state, &mut deliveries).await.unwrap();
        tick(&state, &mut ChildResultDeliveries::new(&state))
            .await
            .unwrap();
        assert_eq!(busy.provider.steered().len(), usize::from(!read));
    }
}

#[tokio::test]
async fn child_old_question_names_the_new_parent() {
    let (_root, state, _, _) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 3],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let terminal = manage_coordinator(&state).await;
    let busy = BusyLead::start(&state, &["worker"]).await;
    let id = &busy.runs[0].plan.agent_id;
    change(&state, id, json!({"agentId":terminal}), Value::Null)
        .await
        .unwrap();
    busy.report(
        &state,
        0,
        "working",
        ("input_required", Some("prompt-1")),
        "1",
    );
    let mut deliveries = ChildResultDeliveries::new(&state);
    tick(&state, &mut deliveries).await.unwrap();
    change(&state, id, json!({"runParent":true}), Value::Null)
        .await
        .unwrap();
    let inbox = messages(&state, &context, "moved-question").await;
    assert_eq!(inbox.len(), 1);
    assert!(
        inbox[0].to_string().contains("handles it now."),
        "{inbox:?}"
    );
}

#[tokio::test]
async fn hand_off_counts_a_worker_already_reporting_to_the_confirmed_recipient() {
    let (_root, state, _, _) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed; 2],
        vec![DeliveryOutcome::Succeed; 3],
    )
    .await;
    let busy = BusyLead::start(&state, &["worker"]).await;
    let id = &busy.runs[0].plan.agent_id;
    let req = json!({"schemaVersion":1,"caller":{"agentId":"chat-coordinator"},"retryKey":"overlap","brief":"Review","workers":[id],"reporters":[]});
    let apply = crate::agent_compaction::hand_off::apply;
    let plan = apply(&state, &req).await.unwrap();
    let next=apply_registered_child(&state,json!({"parentAgent":{"agentId":"chat-coordinator"},"agentName":"reviewer","idempotencyKey":plan["key"],"permissionOverride":"require_approvals"}),Some("Review")).await;
    change(
        &state,
        id,
        json!({"agentId":next.plan.agent_id}),
        Value::Null,
    )
    .await
    .unwrap();
    for _ in 0..2 {
        let answer = apply(&state, &req).await.unwrap();
        assert_eq!(answer["workers"], 1, "{answer:?}");
        assert!(answer.get("failedWorkers").is_none());
    }
}

#[tokio::test]
async fn child_reading_a_withdrawal_does_not_answer_the_question_on_return() {
    let (_root, state, _, wakes) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 4],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let terminal = manage_coordinator(&state).await;
    let busy = BusyLead::start(&state, &["worker"]).await;
    let id = &busy.runs[0].plan.agent_id;
    busy.report(
        &state,
        0,
        "working",
        ("input_required", Some("prompt-1")),
        "1",
    );
    for choice in [json!({"agentId":terminal}), json!({"runParent":true})] {
        change(&state, id, choice, Value::Null).await.unwrap();
        tick(&state, &mut ChildResultDeliveries::new(&state))
            .await
            .unwrap();
    }
    parent_reads_inbox(&state, &context, "read-withdrawal").await;
    change(&state, id, json!({"agentId":terminal}), Value::Null)
        .await
        .unwrap();
    for _ in 0..2 {
        tick(&state, &mut ChildResultDeliveries::new(&state))
            .await
            .unwrap();
    }
    assert_eq!(wakes.requests().len(), 2);
    let inbox = messages(&state, &context, "restored").await;
    assert_eq!(inbox.len(), 2);
    assert!(!inbox[1].to_string().contains("handles it now."));
}

#[tokio::test]
async fn hand_off_listing_alone_never_proves_a_reuse_target() {
    let (_root, state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let busy = BusyLead::start(&state, &["worker"]).await;
    let other = known_agent(&state, "other", "project-one").await;
    let lead = json!({"agentId":"chat-coordinator"});
    super::agent_manager_tests::choose(&state, &[other.as_str()], lead.clone())
        .await
        .unwrap();
    let req = json!({"schemaVersion":1,"caller":lead,"retryKey":"move","brief":"Review","workers":[busy.runs[0].plan.agent_id],"reporters":[],"reuse":other});
    assert_eq!(
        crate::agent_compaction::hand_off::apply(&state, &req)
            .await
            .unwrap()["state"],
        "unrelated"
    );
}

#[tokio::test]
async fn agent_manager_keeps_the_recipient_when_the_starting_parent_is_gone() {
    let (_root, state, _, _) = fixture(vec![LaunchOutcome::Succeed; 2]).await;
    let busy = BusyLead::start(&state, &["one", "two"]).await;
    let id = &busy.runs[0].plan.agent_id;
    let next = &busy.runs[1].plan.agent_id;
    change(&state, id, json!({"agentId":next}), Value::Null)
        .await
        .unwrap();
    let pool = sql(&state).await;
    sqlx::query("INSERT INTO agent_runtime_closes (operation_id,idempotency_key,agent_id,state,journal_revision,record_json,removal_json,created_at_ms,updated_at_ms) VALUES ('gone','gone','chat-coordinator','stopped',2,'{}',json_object('completedAtMs',3),1,1)").execute(&pool).await.unwrap();
    assert_eq!(
        change(&state, id, json!({"runParent":true}), Value::Null)
            .await
            .unwrap_err()
            .code,
        "agent_manager_start_gone"
    );
    assert_eq!(children(&state, next.as_str()).await.len(), 1);
}
