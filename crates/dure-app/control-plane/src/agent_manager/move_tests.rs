//! Exercise moves with the same live inboxes as child delivery.
#[path = "steer_tests.rs"]
mod steer_tests;

use super::child_result_delivery_tests::{
    BusyLead, apply_registered_child, chat_coordinator, manage_coordinator, parent_reads_inbox,
    quiet_pass, register_child_project, report_child, report_quiet_child, spawn_registered_child,
};
use super::*;
use crate::child_result_delivery::{ChildResultDeliveries, tick};
use dure_app::AgentSpawnJournalReceiptV1;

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
    let target = &busy.runs[1].plan.agent_id;
    assert_eq!(changed["noticeParents"][id.as_str()], json!(target));
    assert_eq!(changed["names"][target.as_str()], "next");
    let back = change(&state, id, json!({"runParent":true}), Value::Null)
        .await
        .unwrap();
    assert_eq!(back["noticeParents"][id.as_str()], "chat-coordinator");
    assert_eq!(back["names"]["chat-coordinator"], "Chat coordinator");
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
async fn quiet_child_transfer_survives_a_crash_after_chat_took_it() {
    transfer_quiet_notice(Recipient::Chat).await;
}

#[tokio::test]
async fn quiet_child_transfer_survives_a_crash_after_a_plain_terminal_took_it() {
    transfer_quiet_notice(Recipient::Plain).await;
}

#[tokio::test]
async fn quiet_child_transfer_survives_a_crash_after_an_inbox_read() {
    transfer_quiet_notice(Recipient::Inbox).await;
}

enum Recipient {
    Plain,
    Chat,
    Inbox,
}

async fn transfer_quiet_notice(recipient: Recipient) {
    let (_root, state, _, wakes) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed; 2],
        vec![
            DeliveryOutcome::Succeed,
            DeliveryOutcome::Fail("hmux_input_draft_pending", false),
            DeliveryOutcome::Succeed,
        ],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let terminal = manage_coordinator(&state).await;
    let busy = BusyLead::start(&state, &["worker", "plain"]).await;
    let worker = &busy.runs[0].plan.agent_id;
    let mut deliveries = ChildResultDeliveries::new(&state);
    super::terminal_inbox_tests::report(&state, &busy.children[1], "working", ("none", None));
    report_quiet_child(&state, &busy.children[0], now_ms().unwrap() - 4_000_000);
    change(&state, worker, json!({"agentId":terminal}), Value::Null)
        .await
        .unwrap();
    quiet_pass(&state, &mut deliveries).await;
    assert_eq!(wakes.requests().len(), 1);
    let plain = &busy.runs[1].plan.agent_id;
    change(&state, worker, json!({"agentId":plain}), Value::Null)
        .await
        .unwrap();
    quiet_pass(&state, &mut deliveries).await;
    assert_eq!(wakes.requests().len(), 2, "the draft held the transfer");
    assert_eq!(state.store.waiting_child_results().await.unwrap().len(), 1);
    let next = match recipient {
        Recipient::Plain => {
            quiet_pass(&state, &mut deliveries).await;
            assert_eq!(wakes.requests().len(), 3);
            assert!(
                wakes.requests()[2]
                    .handoff
                    .contains("worker has had no output")
            );
            &terminal
        }
        Recipient::Chat => {
            change(&state, worker, json!({"runParent":true}), Value::Null)
                .await
                .unwrap();
            quiet_pass(&state, &mut deliveries).await;
            assert_eq!(busy.provider.steered().len(), 1);
            &terminal
        }
        Recipient::Inbox => {
            change(&state, worker, json!({"agentId":terminal}), Value::Null)
                .await
                .unwrap();
            quiet_pass(&state, &mut deliveries).await;
            assert_eq!(messages(&state, &context, "read-transfer").await.len(), 1);
            plain
        }
    };
    // The recipient took the transfer, but the backend stopped before clearing it.
    let pending = sqlx::query(
        "UPDATE child_result_terminal_deliveries SET waiting=1 WHERE operation_id=?1 AND waiting=0",
    )
    .bind(busy.runs[0].operation_id.as_str())
    .execute(&sql(&state).await)
    .await
    .unwrap();
    assert_eq!(pending.rows_affected(), 1);
    let attempts = wakes.requests().len();
    change(&state, worker, json!({"agentId":next}), Value::Null)
        .await
        .unwrap();
    quiet_pass(&state, &mut ChildResultDeliveries::new(&state)).await;
    assert_eq!(wakes.requests().len(), attempts);
    if next == &terminal {
        assert!(
            messages(&state, &context, "after-transfer")
                .await
                .is_empty()
        );
    }
    assert!(
        state
            .store
            .waiting_child_results()
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn quiet_child_recovers_a_refused_steer_missing_its_queued_copy() {
    let (_root, state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let busy = BusyLead::start(&state, &["worker"]).await;
    busy.provider.refuse_steers("turn_not_running");
    report_quiet_child(&state, &busy.children[0], now_ms().unwrap() - 4_000_000);
    quiet_pass(&state, &mut ChildResultDeliveries::new(&state)).await;
    let queued = busy.queue(&state).await;
    assert_eq!(queued.len(), 1);
    // Only the refusal committed before the backend stopped.
    let deleted = sqlx::query("DELETE FROM agent_queued_turns WHERE client_message_id=?1")
        .bind(&queued[0].0)
        .execute(&sql(&state).await)
        .await
        .unwrap();
    assert_eq!(deleted.rows_affected(), 1);
    for _ in 0..2 {
        quiet_pass(&state, &mut ChildResultDeliveries::new(&state)).await;
        assert_eq!(busy.queue(&state).await, queued);
    }
}

#[tokio::test]
async fn quiet_child_already_reported_to_chat_is_not_repeated_after_a_move() {
    let (_root, state, _, wakes) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed; 2],
        vec![DeliveryOutcome::Succeed; 2],
    )
    .await;
    prepare_exact_session_run(&state).await;
    let terminal = manage_coordinator(&state).await;
    let busy = BusyLead::start(&state, &["one", "two"]).await;
    let since = now_ms().unwrap() - 4_000_000;
    report_quiet_child(&state, &busy.children[0], since);
    quiet_pass(&state, &mut ChildResultDeliveries::new(&state)).await;
    assert_eq!(busy.provider.steered().len(), 1);
    busy.provider.lack_steering();
    report_quiet_child(&state, &busy.children[1], since);
    quiet_pass(&state, &mut ChildResultDeliveries::new(&state)).await;
    assert_eq!(busy.queue(&state).await.len(), 1);
    for run in &busy.runs {
        change(
            &state,
            &run.plan.agent_id,
            json!({"agentId":terminal}),
            Value::Null,
        )
        .await
        .unwrap();
    }
    quiet_pass(&state, &mut ChildResultDeliveries::new(&state)).await;
    assert!(wakes.requests().is_empty());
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
    let error = change(&state, id, json!({"runParent":true}), Value::Null)
        .await
        .unwrap_err();
    assert_eq!(error.code, "agent_manager_start_gone");
    assert_eq!(
        error.details.unwrap(),
        json!({"workerId":id,"workerName":"one","parentId":next,"parentName":"two"})
    );
    assert_eq!(children(&state, next.as_str()).await.len(), 1);
}

#[tokio::test]
async fn client_parent_keeps_results_on_all_person_moves() {
    let (_root, state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let _repo = register_child_project(&state).await;
    let run = spawn_registered_child(
        &state,
        json!({"parentClient":{
            "clientId":super::client_outbox_tests::COMPUTER, "agentId":"remote-lead"
        }}),
    )
    .await;
    let id = &run.plan.agent_id;
    let local = known_agent(&state, "local", "project-one").await;
    // A CLI on another computer cannot claim an agent here. It asks for
    // a list change without a caller and resolves the name on its side.
    let listed =
        super::agent_manager_tests::choose(&state, &[id.as_str()], json!({"agentId":local}))
            .await
            .unwrap();
    assert_eq!(listed["noticeParents"][id.as_str()], "remote-lead");
    assert!(listed["names"]["remote-lead"].is_null());
    for choice in [
        json!({"agentId":local}),
        json!({"topLevel":true}),
        json!({"runParent":true}),
    ] {
        let err = change(&state, id, choice.clone(), json!({"agentId":local}))
            .await
            .unwrap_err();
        assert_eq!(err.code, "agent_manager_client_link");
        let details = err.details.unwrap();
        assert_eq!(details["workerId"], json!(id));
        assert_eq!(details["workerName"], "fix-12");
        assert!(details.get("host").is_none());
        let answer = change(&state, id, choice, Value::Null).await.unwrap();
        assert_eq!(answer["unchangedResults"], json!([id]));
        assert_eq!(answer["noticeParents"][id.as_str()], "remote-lead");
        assert!(answer.get("listingOnly").is_none());
        assert!(state.store.notice_parents().await.unwrap().is_empty());
    }
    sqlx::query(
        "INSERT INTO client_outbox_clients(client_id,label,last_seen_at_ms) VALUES(?1,'Studio',?2)",
    )
    .bind(super::client_outbox_tests::COMPUTER)
    .bind(now_ms().unwrap())
    .execute(&sql(&state).await)
    .await
    .unwrap();
    let error = change(
        &state,
        id,
        json!({"topLevel":true}),
        json!({"agentId":local}),
    )
    .await
    .unwrap_err();
    assert_eq!(error.details.unwrap()["host"], "Studio");
}

async fn dispatch_stop(state: &ServiceState, operation: &OperationIdV1) {
    use super::child_result_delivery_tests::stop_via_api;
    let preview = stop_via_api(
        state,
        "preview",
        "dispatch.stop.preview",
        json!({
            "schemaVersion":1, "spawnOperationId":operation,
            "workspaceDisposition":"preserve"
        }),
    )
    .await
    .unwrap();
    let receipt = &preview["receipt"];
    stop_via_api(
        state,
        "apply",
        "dispatch.stop.apply",
        json!({
            "schemaVersion":1, "operationId":receipt["plan"]["operationId"],
            "planToken":receipt["plan"]["planToken"],
            "expectedJournalRevision":receipt["journalRevision"]
        }),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn dispatch_stop_releases_workers_but_a_readable_stop_keeps_them() {
    use super::child_result_delivery_tests::{finish_chat_turn, stop_via_api};
    for dispatch in [true, false] {
        let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed; 2]).await;
        let busy = BusyLead::start(&state, &["worker", "delegate"]).await;
        let id = &busy.runs[0].plan.agent_id;
        let delegate = &busy.runs[1];
        let to = &delegate.plan.agent_id;
        change(&state, id, json!({"agentId":to}), Value::Null)
            .await
            .unwrap();
        finish_chat_turn(&mut state, to).await;
        if dispatch {
            dispatch_stop(&state, &delegate.operation_id).await;
        } else {
            stop_via_api(
                &state,
                "keep",
                "agent_runtime.stop",
                json!({"schemaVersion":1,"agentId":to}),
            )
            .await
            .unwrap();
        }
        assert_eq!(
            state.store.notice_parents().await.unwrap().get(id),
            (!dispatch).then_some(to)
        );
    }
}

#[tokio::test]
async fn a_timed_out_move_cannot_commit_late() {
    let (_root, state, _, _) = fixture(vec![LaunchOutcome::Succeed; 2]).await;
    let busy = BusyLead::start(&state, &["worker", "delegate"]).await;
    let id = &busy.runs[0].plan.agent_id;
    let delivery = state.agent_manager_lock.read().await;
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(12),
        change(
            &state,
            id,
            json!({"agentId":busy.runs[1].plan.agent_id}),
            Value::Null,
        ),
    )
    .await
    .expect("a move cannot wait for the caller to give up");
    drop(delivery);
    let error = result.unwrap_err();
    assert_eq!(error.code, "agent_manager_steer_pending");
    assert_eq!(
        error.details.unwrap(),
        json!({"workerId":id,"workerName":"worker","parentId":"chat-coordinator","parentName":"Chat coordinator"})
    );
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

#[tokio::test]
async fn hand_off_waits_for_a_steer_receipt() {
    let (_root, state, _, _) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed; 2],
        vec![DeliveryOutcome::Succeed; 3],
    )
    .await;
    let busy = BusyLead::start(&state, &["worker"]).await;
    let run = &busy.runs[0];
    busy.report(&state, 0, "waiting", ("none", None), "1");
    tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    let part = state
        .store
        .child_result_notice(&run.operation_id)
        .await
        .unwrap()
        .unwrap();
    let input = part.heard_part.unwrap().input_id;
    let req = json!({
        "schemaVersion":1, "caller":{"agentId":"chat-coordinator"}, "retryKey":"steer",
        "brief":"Review", "workers":[run.plan.agent_id], "reporters":[]
    });
    let apply = crate::agent_compaction::hand_off::apply;
    let plan = apply(&state, &req).await.unwrap();
    let next = apply_registered_child(
        &state,
        json!({
            "parentAgent":{"agentId":"chat-coordinator"}, "agentName":"reviewer",
            "idempotencyKey":plan["key"], "permissionOverride":"require_approvals"
        }),
        Some("Review"),
    )
    .await;
    let pool = sql(&state).await;
    let changed = sqlx::query(
        "UPDATE agent_turn_effects SET state='prepared'
         WHERE client_message_id=?1 AND state='accepted'",
    )
    .bind(input.as_str())
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(changed.rows_affected(), 1);
    let finish = apply(&state, &req);
    tokio::pin!(finish);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(150), &mut finish)
            .await
            .is_err()
    );
    // The hand-off goes on while the receipt is written: left unpolled, it
    // may hold a write transaction the update would wait on until SQLite
    // gives up ("database is locked", main at b79cca38bf).
    let accept =
        sqlx::query("UPDATE agent_turn_effects SET state='accepted' WHERE client_message_id=?1")
            .bind(input.as_str())
            .execute(&pool);
    let (answer, accepted) = tokio::join!(&mut finish, accept);
    accepted.unwrap();
    let answer = answer.unwrap();
    assert_eq!(answer["workers"], 1, "{answer}");
    assert_eq!(
        state
            .store
            .notice_parents()
            .await
            .unwrap()
            .get(&run.plan.agent_id),
        Some(&next.plan.agent_id)
    );
}

enum Report {
    ReadTurn,
    UnreadTurn,
    Quiet,
}

// The worker starts under one terminal but reports its turn to a
// different terminal. Both have durable, independent inboxes.
async fn back_to_terminal(state: &ServiceState, report: Report) -> (TempDir, Value) {
    let (context, _) = prepare_exact_session_run(state).await;
    let recipient = manage_coordinator(state).await;
    let repo = register_child_project(state).await;
    let start =
        spawn_registered_child(state, json!({"agentName":"start","idempotencyKey":"start"})).await;
    let start_host = state
        .store
        .agent_checkpoint_binding_authority(&start.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    report_child(state, &start_host, "ready", "waiting", ("none", None), "0");
    let mut body = existing_session_run_body();
    body["session"] = json!(WorkflowSessionGenerationV1::from_checkpoint_authority(
        &start_host,
        &ProviderIdV1::new("codex").unwrap()
    ));
    body["idempotencyKey"] = json!("start-inbox");
    let created = invoke_orchestration(state, "start-inbox", "run.create", body).await;
    let run = spawn_registered_child(
        state,
        json!({"parentAgent":{"agentId":start.plan.agent_id}}),
    )
    .await;
    let worker = &run.plan.agent_id;
    let host = state
        .store
        .agent_checkpoint_binding_authority(worker)
        .await
        .unwrap()
        .unwrap();
    change(state, worker, json!({"agentId":recipient}), Value::Null)
        .await
        .unwrap();
    match report {
        Report::Quiet => report_quiet_child(state, &host, now_ms().unwrap() - 4_000_000),
        _ => report_child(state, &host, "ready", "waiting", ("none", None), "1"),
    }
    let read = matches!(report, Report::ReadTurn);
    quiet_pass(state, &mut ChildResultDeliveries::new(state)).await;
    if read {
        parent_reads_inbox(state, &context, "first-read").await;
    }
    change(state, worker, json!({"runParent":true}), Value::Null)
        .await
        .unwrap();
    assert_eq!(
        state.store.waiting_child_results().await.unwrap().len(),
        usize::from(!read)
    );
    (repo, created["receipt"]["context"].clone())
}

#[tokio::test]
async fn a_read_result_never_repeats_at_the_starting_terminal() {
    let (_root, state, _, wakes) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed; 2],
        vec![DeliveryOutcome::Succeed; 4],
    )
    .await;
    let (_repo, context) = back_to_terminal(&state, Report::ReadTurn).await;
    assert_eq!(wakes.requests().len(), 1);
    for _ in 0..2 {
        tick(&state, &mut ChildResultDeliveries::new(&state))
            .await
            .unwrap();
    }
    assert_eq!(wakes.requests().len(), 1);
    assert!(messages(&state, &context, "after-return").await.is_empty());
}

async fn remove_record(state: &ServiceState, id: &AgentIdV1) {
    let pool = sql(state).await;
    sqlx::query(
        "INSERT INTO agent_runtime_closes
         (operation_id,idempotency_key,agent_id,state,journal_revision,record_json,
          removal_json,created_at_ms,updated_at_ms)
         VALUES ('removed','removed',?,'stopped',2,'{}','{}',1,1)",
    )
    .bind(id.as_str())
    .execute(&pool)
    .await
    .unwrap();
    state
        .store
        .finish_agent_runtime_removal(&OperationIdV1::new("removed").unwrap(), now_ms().unwrap())
        .await
        .unwrap();
}

#[tokio::test]
async fn removal_tells_the_old_inbox_the_starting_parents_name() {
    let (_root, state, _, _) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 3],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let terminal = manage_coordinator(&state).await;
    let busy = BusyLead::start(&state, &["worker"]).await;
    let id = &busy.runs[0].plan.agent_id;
    sqlx::query("UPDATE agents SET given_name='Sam' WHERE agent_id='chat-coordinator'")
        .execute(&sql(&state).await)
        .await
        .unwrap();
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
    tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    remove_record(&state, &terminal).await;
    let inbox = messages(&state, &context, "withdrawn").await;
    assert_eq!(inbox[0]["title"], "Sam handles it now.");
}

async fn waiting_turn(state: &ServiceState, terminal: &AgentIdV1) -> BusyLead {
    let busy = BusyLead::start(state, &["worker"]).await;
    let worker = &busy.runs[0].plan.agent_id;
    change(state, worker, json!({"agentId":terminal}), Value::Null)
        .await
        .unwrap();
    busy.report(state, 0, "waiting", ("none", None), "1");
    tick(state, &mut ChildResultDeliveries::new(state))
        .await
        .unwrap();
    change(state, worker, json!({"runParent":true}), Value::Null)
        .await
        .unwrap();
    change(state, worker, json!({"agentId":terminal}), Value::Null)
        .await
        .unwrap();
    assert_eq!(state.store.waiting_child_results().await.unwrap().len(), 1);
    busy
}

#[tokio::test]
async fn only_transfer_retries_a_waiting_result() {
    let (_root, state, _, _) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed; 2],
        vec![DeliveryOutcome::Succeed; 4],
    )
    .await;
    let (_repo, context) = back_to_terminal(&state, Report::UnreadTurn).await;
    // Resume found the destination away. The ordinary half of the same
    // pass now finds it reachable, with the same turn still on screen.
    let mut deliveries = ChildResultDeliveries::with_runs_from(&state, now_ms().unwrap()).await;
    crate::child_result_delivery::deliver_outcomes(&state, &mut deliveries)
        .await
        .unwrap();
    assert!(messages(&state, &context, "no-first-id").await.is_empty());
    for _ in 0..2 {
        tick(&state, &mut ChildResultDeliveries::new(&state))
            .await
            .unwrap();
    }
    assert_eq!(messages(&state, &context, "delivered-once").await.len(), 1);
}

#[tokio::test]
async fn quiet_child_keeps_one_unread_notice_after_a_move_and_restart() {
    let (_root, state, _, _) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed; 2],
        vec![DeliveryOutcome::Succeed; 4],
    )
    .await;
    let (_repo, context) = back_to_terminal(&state, Report::Quiet).await;
    for _ in 0..2 {
        quiet_pass(&state, &mut ChildResultDeliveries::new(&state)).await;
    }
    let notices = messages(&state, &context, "quiet-after-move").await;
    assert_eq!(notices.len(), 1);
    assert!(notices[0]["title"].as_str().unwrap().contains("no output"));
}

#[tokio::test]
async fn removal_keeps_the_last_destination_after_transfer_finishes() {
    let (_root, state, _, _) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 4],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let terminal = manage_coordinator(&state).await;
    let busy = waiting_turn(&state, &terminal).await;
    let worker = &busy.runs[0].plan.agent_id;
    remove_record(&state, worker).await;
    tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    assert!(busy.provider.steered().is_empty());
    assert_eq!(
        messages(&state, &context, "last-destination").await.len(),
        1
    );
    assert!(
        state
            .store
            .waiting_child_results()
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        state.store.notice_parents().await.unwrap().get(worker),
        Some(&terminal)
    );
}

#[tokio::test]
async fn unread_unfinished_notice_follows_the_worker() {
    let (_root, state, _, _) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 4],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let terminal = manage_coordinator(&state).await;
    let (coordinator, chat) = chat_coordinator(&state).await;
    let _repo = register_child_project(&state).await;
    let run = apply_registered_child(
        &state,
        json!({"parentAgent":{"agentId":terminal}}),
        Some("Review"),
    )
    .await;
    let id = &run.plan.agent_id;
    let host = state
        .store
        .agent_checkpoint_binding_authority(id)
        .await
        .unwrap()
        .unwrap();
    report_child(&state, &host, "ready", "waiting", ("none", None), "0");
    let selection = state
        .store
        .agent_runtime_selection(id)
        .await
        .unwrap()
        .unwrap();
    let inspection = crate::agent_final_response::inspect_terminal(&state, &selection, &host)
        .await
        .unwrap()
        .unwrap();
    state.agent_unfinished.observe_inspection(
        id,
        &inspection,
        now_ms().unwrap() - crate::agent_unfinished::REST_AFTER_MS - 100,
    );
    let mut deliveries = ChildResultDeliveries::new(&state);
    tick(&state, &mut deliveries).await.unwrap();
    assert!(
        state
            .store
            .terminal_child_unfinished_already_sent(&run.operation_id)
            .await
            .unwrap()
    );
    change(
        &state,
        id,
        json!({"agentId":coordinator.binding.agent_id}),
        Value::Null,
    )
    .await
    .unwrap();
    assert!(
        messages(&state, &context, "unfinished-left")
            .await
            .is_empty()
    );
    tick(&state, &mut deliveries).await.unwrap();
    tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    crate::agent_conversation::continuation::advance(&state, &coordinator.binding.agent_id, None)
        .await
        .unwrap();
    assert_eq!(chat.inputs().len(), 1);
    assert!(chat.inputs()[0].contains("ended without a result"));
}

async fn moved_to_busy_chat(state: &ServiceState) -> (Value, BusyLead, AgentSpawnJournalReceiptV1) {
    move_from_terminal(state, false).await
}

async fn move_from_terminal(
    state: &ServiceState,
    by_session: bool,
) -> (Value, BusyLead, AgentSpawnJournalReceiptV1) {
    use super::child_result_delivery_tests::{PARENT_SESSION, PARENT_WORKSPACE};
    let (context, _) = prepare_exact_session_run(state).await;
    let original = manage_coordinator(state).await;
    let busy = BusyLead::start(state, &["later"]).await;
    let fields = if by_session {
        json!({"agentName":"first","parent":{"sessionId":PARENT_SESSION,"workspaceId":PARENT_WORKSPACE}})
    } else {
        json!({"agentName":"first","parentAgent":{"agentId":original}})
    };
    let worker = spawn_registered_child(state, fields).await;
    change(
        state,
        &worker.plan.agent_id,
        json!({"agentId":busy.lead.binding.agent_id}),
        Value::Null,
    )
    .await
    .unwrap();
    (context, busy, worker)
}

async fn end_worker(state: &mut ServiceState, worker: &AgentSpawnJournalReceiptV1, dispatch: bool) {
    use super::child_result_delivery_tests::{finish_chat_turn, stop_via_api};
    let id = &worker.plan.agent_id;
    finish_chat_turn(state, id).await;
    if dispatch {
        dispatch_stop(state, &worker.operation_id).await;
    } else {
        stop_via_api(
            state,
            "remove",
            "agent_runtime.remove",
            json!({"schemaVersion":1,"agentId":id}),
        )
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn removed_worker_with_a_prepared_steer_does_not_block_the_next_child() {
    let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed; 2]).await;
    let (_, busy, worker) = moved_to_busy_chat(&state).await;
    busy.provider
        .delayed
        .get_or_init(Default::default)
        .attach(busy.provider.clone());
    let host = state
        .store
        .agent_checkpoint_binding_authority(&worker.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    report_child(&state, &host, "ready", "waiting", ("none", None), "1");
    let mut deliveries = ChildResultDeliveries::new(&state);
    tick(&state, &mut deliveries).await.unwrap();
    let part = state
        .store
        .child_result_notice(&worker.operation_id)
        .await
        .unwrap()
        .unwrap();
    let input = part.pending.unwrap().input_id;
    let pool = sql(&state).await;
    let effect = || {
        sqlx::query_scalar::<_, String>(
            "SELECT state FROM agent_turn_effects WHERE client_message_id=?1",
        )
        .bind(input.as_str())
        .fetch_one(&pool)
    };
    assert_eq!(effect().await.unwrap(), "prepared");
    end_worker(&mut state, &worker, false).await;
    busy.provider.accept_first.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while effect().await.unwrap() != "accepted" {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    busy.report(&state, 0, "waiting", ("none", None), "1");
    tick(&state, &mut deliveries).await.unwrap();
    let heard = busy.provider.steered();
    assert!(heard.iter().any(|line| line.contains("later")), "{heard:?}");
}

#[tokio::test]
async fn moved_workers_stop_reaches_only_the_chat_parent_on_removal() {
    check_moved_worker_stop(false).await;
}

#[tokio::test]
async fn moved_workers_stop_reaches_only_the_chat_parent_on_dispatch_stop() {
    check_moved_worker_stop(true).await;
}

async fn check_moved_worker_stop(dispatch: bool) {
    let (_root, mut state, _, wakes) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed; 2],
        vec![DeliveryOutcome::Succeed; 2],
    )
    .await;
    let (context, busy, worker) = moved_to_busy_chat(&state).await;
    super::child_result_policy_tests::set_policy(&state, &worker, "all").await;
    end_worker(&mut state, &worker, dispatch).await;
    tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    let heard = busy.provider.steered();
    assert_eq!(heard.len(), 1, "dispatch={dispatch}: {heard:?}");
    assert!(heard[0].contains("was stopped"), "{heard:?}");
    assert!(wakes.requests().is_empty());
    assert!(messages(&state, &context, "old-inbox").await.is_empty());
}

#[tokio::test]
async fn dispatch_stopped_agent_cannot_receive_a_move_or_a_return() {
    let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed; 3]).await;
    let busy = BusyLead::start(&state, &["delegate", "other"]).await;
    let ended = &busy.runs[0];
    let id = &ended.plan.agent_id;
    let child = spawn_registered_child(&state, json!({"parentAgent":{"agentId":id}})).await;
    let worker = &child.plan.agent_id;
    change(
        &state,
        worker,
        json!({"agentId":busy.lead.binding.agent_id}),
        Value::Null,
    )
    .await
    .unwrap();
    end_worker(&mut state, ended, true).await;
    let direct = change(
        &state,
        &busy.runs[1].plan.agent_id,
        json!({"agentId":id}),
        Value::Null,
    )
    .await;
    let back = change(&state, worker, json!({"runParent":true}), Value::Null).await;
    assert_eq!(direct.unwrap_err().code, "agent_manager_manager_not_found");
    assert_eq!(back.unwrap_err().code, "agent_manager_start_gone");
    assert_eq!(
        state.store.notice_parents().await.unwrap().get(worker),
        Some(&busy.lead.binding.agent_id)
    );
}

async fn workers_without_a_listener(state: &ServiceState) -> BusyLead {
    let busy = BusyLead::start(state, &["orphan", "quiet", "lead"]).await;
    let quiet = &busy.runs[1];
    change(
        state,
        &quiet.plan.agent_id,
        json!({"agentId":busy.runs[2].plan.agent_id}),
        Value::Null,
    )
    .await
    .unwrap();
    crate::child_result_policy::invoke(
        state,
        crate::child_result_policy::PUT_OPERATION,
        &json!({"schemaVersion":1,"operationId":quiet.operation_id,"notify":"none"}),
    )
    .await
    .unwrap();
    remove_record(state, &busy.lead.binding.agent_id).await;
    busy
}

#[tokio::test]
async fn start_gone_names_only_the_worker_if_no_one_hears_it() {
    let (_root, state, _, _) = fixture(vec![LaunchOutcome::Succeed; 3]).await;
    let busy = workers_without_a_listener(&state).await;
    let quiet = &busy.runs[1];
    let mut details = Vec::new();
    for run in &busy.runs[..2] {
        let err = change(
            &state,
            &run.plan.agent_id,
            json!({"runParent":true}),
            Value::Null,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "agent_manager_start_gone");
        details.push(err.details.unwrap());
    }
    assert_eq!(
        details,
        [
            json!({"workerId":busy.runs[0].plan.agent_id,"workerName":"orphan"}),
            json!({"workerId":quiet.plan.agent_id,"workerName":"quiet"}),
        ]
    );
}

#[tokio::test]
async fn listing_skips_a_removed_parent_and_a_quiet_worker() {
    let (_root, state, _, _) = fixture(vec![LaunchOutcome::Succeed; 3]).await;
    let busy = workers_without_a_listener(&state).await;
    let quiet = &busy.runs[1];
    let lead = &busy.runs[2].plan.agent_id;
    let children = [&busy.runs[0].plan.agent_id, &quiet.plan.agent_id];
    let answer = super::agent_manager_tests::choose(
        &state,
        &children.map(|id| id.as_str()),
        json!({"agentId":lead}),
    )
    .await
    .unwrap();
    assert_eq!(answer["listingOnly"], json!(children));
    assert!(answer.get("noticeParents").is_none());
}

#[tokio::test]
async fn reading_a_moved_result_quiets_the_workers_stop() {
    use super::child_result_delivery_tests::{finish_chat_turn, stop_via_api};
    let (_root, mut state, _, wakes) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 4],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let terminal = manage_coordinator(&state).await;
    let busy = BusyLead::start(&state, &["worker"]).await;
    let worker = &busy.runs[0].plan.agent_id;
    let to = json!({"agentId":terminal});
    change(&state, worker, to.clone(), Value::Null)
        .await
        .unwrap();
    finish_chat_turn(&mut state, worker).await;
    let mut deliveries = ChildResultDeliveries::new(&state);
    tick(&state, &mut deliveries).await.unwrap();
    assert_eq!(wakes.requests().len(), 1);
    change(&state, worker, json!({"runParent":true}), Value::Null)
        .await
        .unwrap();
    change(&state, worker, to, Value::Null).await.unwrap();
    tick(&state, &mut deliveries).await.unwrap();
    assert_eq!(wakes.requests().len(), 2);
    parent_reads_inbox(&state, &context, "read-transfer").await;
    stop_via_api(
        &state,
        "keep",
        "agent_runtime.stop",
        json!({"schemaVersion":1,"agentId":worker}),
    )
    .await
    .unwrap();
    tick(&state, &mut deliveries).await.unwrap();
    tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    assert_eq!(wakes.requests().len(), 2);
}
