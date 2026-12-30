use super::super::child_result_policy_tests::set_policy;
use super::super::inbox_digest_tests::worker_read;
use super::*;
use crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1;

const ACCEPTANCE: &[&str] = &[hmux_runtime_contract::MANAGED_STOP_ACCEPTANCE_CAPABILITY];

fn pin_broker(state: &mut ServiceState, build: &str, capabilities: &[&str], replies: &str) {
    let info = json!({ "buildId": build, "capabilities": capabilities });
    let runtime = &state.hmux_identity.runtime_executable_path;
    write_fixture_executable(
        runtime,
        format!(
            r#"#!/bin/sh
if [ "$1" = hmux-build-info ]; then echo '{info}'; exit 0; fi
{replies}
"#
        ),
    );
    state.hmux_identity = resolve_hmux_toolchain_identity(
        &state.hmux_identity.executable_path,
        runtime,
        &state.hmux_identity.discovery_root,
    )
    .unwrap();
}

fn stop_body(agent: &AgentIdV1) -> AgentRuntimeStopBodyV1 {
    AgentRuntimeStopBodyV1 {
        schema_version: 1,
        agent_id: agent.clone(),
    }
}

pub(super) async fn stop(state: &ServiceState, agent: &AgentIdV1) {
    agent_runtime_close_apply::apply(state, &format!("stop-{agent}"), stop_body(agent))
        .await
        .unwrap();
}

pub(in crate::workflow_tests) async fn finish_chat_turn(
    state: &mut ServiceState,
    agent: &AgentIdV1,
) -> ChatConversation {
    let mut chat = ChatConversation {
        binding: move_child_to_chat(state, agent).await,
        sequence: 0,
    };
    chat.commit(
        state,
        vec![
            chat.lifecycle("started", AgentTimelineLifecycleStateV1::TurnStarted),
            chat.lifecycle("done", AgentTimelineLifecycleStateV1::TurnCompleted),
        ],
    )
    .await;
    install_runtime(state, chat.binding.provider_id.clone(), None);
    pin_broker(state, "fixture-host", ACCEPTANCE, "");
    chat
}

#[tokio::test]
async fn an_older_broker_or_self_retiring_host_cannot_quiet_a_chat_stop() {
    for (build, capabilities) in [("fixture-host", &[][..]), ("newer", ACCEPTANCE)] {
        let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
        let busy = BusyCoordinator::start(&state).await;
        let agent = &busy.authority.binding.agent_id;
        finish_chat_turn(&mut state, agent).await;
        let mut deliveries = ChildResultDeliveries::new(&state);
        child_result_delivery::tick(&state, &mut deliveries)
            .await
            .unwrap();
        assert_eq!(busy.provider.steered().len(), 1);

        // The old Host can acknowledge a request after its own retirement
        // started. The conversation and the reported outcome stay the same.
        pin_broker(&mut state, build, capabilities, "");
        stop(&state, agent).await;
        let close = state
            .store
            .effective_agent_runtime_close(agent)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(close.state, AgentRuntimeCloseStateV1::Stopped);
        assert_eq!(
            state
                .store
                .resting_turn_at_close(&close.intent.operation_id)
                .await
                .unwrap(),
            None
        );
        child_result_delivery::tick(&state, &mut deliveries)
            .await
            .unwrap();
        assert!(busy.provider.steered()[1].contains("was stopped"));
    }
}

#[tokio::test]
async fn a_local_chat_stop_without_a_known_host_cannot_confirm_rest() {
    let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let chat = finish_chat_turn(&mut state, &child.plan.agent_id).await;
    let turn = child_result_delivery::resting_chat(&state, &chat.binding)
        .await
        .unwrap();
    let stopped =
        structured_provider_runtime::StructuredStop::new(ManagedStopOutcome::Stopped, None);
    assert!(
        turn.confirm(&state, &chat.binding, &stopped)
            .await
            .is_none()
    );
}

#[tokio::test]
async fn a_chat_reading_lapses_when_the_conversation_moves_before_stop() {
    let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let mut chat = finish_chat_turn(&mut state, &child.plan.agent_id).await;
    let turn = child_result_delivery::resting_chat(&state, &chat.binding)
        .await
        .unwrap();
    chat.write_unannounced(
        &state,
        vec![chat.lifecycle("resumed", AgentTimelineLifecycleStateV1::TurnStarted)],
    )
    .await;
    let stopped = crate::structured_provider_runtime::StructuredStop::fixture();
    assert!(
        turn.confirm(&state, &chat.binding, &stopped)
            .await
            .is_none()
    );
    assert!(
        child_result_delivery::resting_chat(&state, &chat.binding)
            .await
            .is_none()
    );
}

/// A Chat child whose provider still runs work it started after the turn is
/// not resting, as one whose Host shows background work isn't (#2723).
#[tokio::test]
async fn a_chat_child_whose_background_work_still_runs_is_not_resting() {
    let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let chat = finish_chat_turn(&mut state, &child.plan.agent_id).await;
    run_chat_provider(
        &mut state,
        &chat.binding,
        ProviderActivity::background_work(Some(true)),
    );
    assert!(
        child_result_delivery::resting_chat(&state, &chat.binding)
            .await
            .is_none()
    );
    run_chat_provider(
        &mut state,
        &chat.binding,
        ProviderActivity::background_work(Some(false)),
    );
    assert!(
        child_result_delivery::resting_chat(&state, &chat.binding)
            .await
            .is_some()
    );

    // One that can't say leaves it resting, also under the stop's own lock.
    run_chat_provider(&mut state, &chat.binding, ProviderActivity::Reports(None));
    let _stop = state.agent_operations.acquire(&chat.binding.agent_id).await;
    assert!(
        child_result_delivery::resting_chat(&state, &chat.binding)
            .await
            .is_some()
    );
}

#[tokio::test]
async fn stopping_a_resting_child_keeps_the_stop_without_waking_its_parent_again() {
    let (_root, mut state, _, wakes) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 2],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let agent = &child.plan.agent_id;
    finish_chat_turn(&mut state, agent).await;
    let mut deliveries = ChildResultDeliveries::new(&state);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(wakes.requests().len(), 1);
    let read = worker_read(&state, &context, "read-done", &json!(0), 128, None).await;
    let turn = child_result_delivery::settlement(&state, agent).await;
    stop(&state, agent).await;
    let stopped = child_result_delivery::settlement(&state, agent).await;
    assert_eq!(stopped.reading, json!({"state": "stopped"}));
    assert_ne!(stopped.outcome_id.unwrap(), turn.outcome_id.unwrap());
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(wakes.requests().len(), 1);
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    assert_eq!(wakes.requests().len(), 1);
    let after = worker_read(
        &state,
        &context,
        "read-stop",
        &read["nextCursor"],
        128,
        None,
    )
    .await;
    assert_eq!(after["events"], json!([]));
}

#[tokio::test]
async fn an_already_exited_chat_child_can_leave_its_completed_turn_unchanged() {
    let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let busy = BusyCoordinator::start(&state).await;
    let agent = &busy.authority.binding.agent_id;
    let chat = finish_chat_turn(&mut state, agent).await;
    let mut deliveries = ChildResultDeliveries::new(&state);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(busy.provider.steered().len(), 1);

    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            chat.binding.provider_id,
            Arc::new(CountingStructuredRuntime {
                supports_new_sessions: false,
                attach_count: Arc::new(AtomicUsize::new(0)),
                attach_error: None,
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    stop(&state, agent).await;
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let steers = busy.provider.steered();
    assert_eq!(steers.len(), 2);
    assert!(steers[1].contains("was stopped"));
}

#[tokio::test]
async fn a_stop_before_the_first_poll_reaches_the_parent_once() {
    let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let busy = BusyCoordinator::start(&state).await;
    report_child(
        &state,
        &busy.authority,
        "ready",
        "waiting",
        ("none", None),
        "1",
    );
    assert!(
        stop_terminal(&mut state, &busy.authority, Boundary::Resting)
            .await
            .is_some()
    );
    for _ in 0..2 {
        child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
            .await
            .unwrap();
        let steers = busy.provider.steered();
        assert_eq!(steers.len(), 1);
        assert!(steers[0].contains("was stopped"));
    }
}

#[tokio::test]
async fn after_restart_only_a_turn_delivered_to_the_other_computer_quiets_the_stop() {
    use super::super::client_outbox_tests::{COMPUTER, outbox_request, read_body_accepting};
    let read = || read_body_accepting(0, &["child_result"]);
    #[derive(PartialEq)]
    enum Delivery {
        Queued,
        BeforeStop,
        AfterStop,
        ReceiptExpired,
        PromptClosed,
    }
    use Delivery::*;
    for delivery in [Queued, BeforeStop, AfterStop, ReceiptExpired, PromptClosed] {
        let (root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
        let (child, _repository) = spawn_child_linked_to(
            &state,
            json!({ "parentClient": { "clientId": COMPUTER, "agentId": "remote-lead" } }),
        )
        .await;
        outbox_request(&state, "client_outbox.read", read())
            .await
            .unwrap();
        let agent = &child.plan.agent_id;
        let mut chat = finish_chat_turn(&mut state, agent).await;
        child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
            .await
            .unwrap();
        let page = outbox_request(&state, "client_outbox.read", read())
            .await
            .unwrap();
        let turn = &page["entries"][0];
        assert_eq!(turn["content"]["outcome"], "turn_completed");
        if delivery == AfterStop {
            stop(&state, agent).await;
        }
        if delivery != Queued {
            outbox_request(
                &state,
                "client_outbox.settle",
                json!({
                    "schemaVersion": 1, "clientId": COMPUTER,
                    "settlements": [{ "entryId": turn["entryId"], "outcome": "delivered" }]
                }),
            )
            .await
            .unwrap();
        }
        if delivery == PromptClosed {
            let mut poll = ChildResultDeliveries::new(&state);
            chat.commit(
                &state,
                vec![chat.ask("later", AgentPendingRequestKindV1::Question)],
            )
            .await;
            child_result_delivery::tick(&state, &mut poll)
                .await
                .unwrap();
            let waiting = outbox_request(&state, "client_outbox.read", read())
                .await
                .unwrap();
            assert_eq!(
                waiting["entries"][0]["content"]["outcome"],
                "input_required"
            );
            chat.commit(&state, vec![chat.answer("later")]).await;
        }
        if delivery != AfterStop {
            stop(&state, agent).await;
        }
        if delivery == ReceiptExpired {
            let later = now_ms().unwrap() + 2 * dure_app::CLIENT_OUTBOX_ENTRY_TTL_MS_V1;
            assert!(
                state
                    .store
                    .client_outbox_status(turn["entryId"].as_str().unwrap(), later)
                    .await
                    .unwrap()
                    .is_none()
            );
            // Re-link before the first poll, so a spurious wake would be delivered.
            outbox_request(&state, "client_outbox.read", read())
                .await
                .unwrap();
        }
        state.store.close().await;
        let (restarted, _) =
            reopen_fixture_service_state(&state, &root.path().join("domain.sqlite")).await;
        child_result_delivery::tick(&restarted, &mut ChildResultDeliveries::new(&restarted))
            .await
            .unwrap();
        let after = outbox_request(&restarted, "client_outbox.read", read())
            .await
            .unwrap();
        let entries = after["entries"].as_array().unwrap();
        if matches!(delivery, BeforeStop | ReceiptExpired | PromptClosed) {
            assert!(entries.is_empty());
        } else {
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0]["content"]["outcome"], "stopped");
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Boundary {
    Resting,
    Unfenced,
    OlderBroker,
    Resumed,
    Exited,
}

/// The fixture broker accepts only the expected stop identity. A child that
/// resumed between inspection and stop refuses the idle fence first.
pub(super) async fn stop_terminal(
    state: &mut ServiceState,
    authority: &AgentCheckpointBindingAuthorityV1,
    boundary: Boundary,
) -> Option<dure_app_sqlite::RestingTurn> {
    let agent = &authority.binding.agent_id;
    let intent = agent_runtime_close_apply::prepare_close_intent(
        state,
        &format!("stop-{agent}"),
        &stop_body(agent),
    )
    .await
    .unwrap();
    let op = &intent.operation_id;
    let receipt = stop_receipt(authority, op, boundary);
    let calls = install_stop_broker(state, op, receipt, boundary);
    stop(state, agent).await;
    let sent: Vec<ManagedStopRequest> = decode_frames(&fs::read(calls).unwrap());
    let idle = ManagedStopQuiescenceFence::new(&authority.terminal_epoch, 3, 9).unwrap();
    let expected = match boundary {
        Boundary::Resting | Boundary::Exited => vec![Some(&idle)],
        Boundary::Unfenced | Boundary::OlderBroker => vec![None],
        Boundary::Resumed => vec![Some(&idle), None],
    };
    assert_eq!(
        sent.iter()
            .map(ManagedStopRequest::expected_quiescence)
            .collect::<Vec<_>>(),
        expected
    );
    state.store.resting_turn_at_close(op).await.unwrap()
}

fn stop_receipt(
    authority: &AgentCheckpointBindingAuthorityV1,
    op: &OperationIdV1,
    boundary: Boundary,
) -> ManagedStopReceipt {
    let id = if matches!(boundary, Boundary::Resting | Boundary::Exited) {
        agent_runtime_transition_apply::quiescent_stop_identity(op, 3, 9)
    } else {
        agent_runtime_transition_apply::stop_identity(op, 0)
    };
    let request = ManagedStopRequest::new(
        format!("close-{id}"),
        &authority.binding.session_id,
        &authority.runtime_workspace_id,
    )
    .unwrap()
    .with_expected_fence(
        &authority.runner_principal,
        &authority.runner_instance,
        authority.channel_epoch.parse().unwrap(),
        &authority.host_instance_id,
        &authority.terminal_epoch,
    )
    .unwrap();
    let outcome = if boundary == Boundary::Exited {
        ManagedStopOutcome::AlreadyExited
    } else {
        ManagedStopOutcome::Stopped
    };
    ManagedStopReceipt::from_request(&request, outcome, "stopped").unwrap()
}

fn install_stop_broker(
    state: &mut ServiceState,
    op: &OperationIdV1,
    receipt: ManagedStopReceipt,
    boundary: Boundary,
) -> std::path::PathBuf {
    let root = &state.hmux_identity.discovery_root;
    let calls = root.join(op.as_str());
    let responses = [
        (
            "reconcile",
            ManagedStopBrokerResponse::refused(
                "hmux_managed_stop_intent_not_found",
                "no prior stop",
            ),
        ),
        (
            "refused",
            ManagedStopBrokerResponse::refused(
                "hmux_managed_stop_fence_mismatch",
                "the child resumed",
            ),
        ),
        (
            "accepted",
            ManagedStopBrokerResponse::Completed(Box::new(receipt)),
        ),
    ];
    for (file, response) in responses {
        fs::write(root.join(file), framed(&response)).unwrap();
    }
    let first = match boundary {
        Boundary::Resumed => "refused",
        _ => "accepted",
    };
    let script = fake_stop_runtime_replies(
        &root.join("reconcile"),
        &calls,
        &root.join(first),
        &root.join("accepted"),
    );
    let capabilities = if boundary == Boundary::OlderBroker {
        &[][..]
    } else {
        ACCEPTANCE
    };
    pin_broker(state, "fixture-host", capabilities, &script);
    calls.with_extension("requests")
}

#[tokio::test]
async fn a_chat_lead_hears_only_stops_that_add_news_after_a_restart() {
    use Boundary::*;
    for (activity, attention, count, boundary, quiet) in [
        ("waiting", ("none", None), "1", Resting, true),
        ("waiting", ("none", None), "2", Resting, false),
        ("waiting", ("none", None), "1", Resumed, false),
        ("waiting", ("none", None), "1", Exited, false),
        ("waiting", ("none", None), "1", OlderBroker, false),
        ("working", ("none", None), "1", Unfenced, false),
        (
            "waiting",
            ("input_required", Some("q")),
            "1",
            Unfenced,
            false,
        ),
        (
            "working",
            ("approval_required", Some("p")),
            "1",
            Unfenced,
            false,
        ),
    ] {
        let (_root, mut state, _, _) =
            fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
        let busy = BusyCoordinator::start(&state).await;
        report_child(
            &state,
            &busy.authority,
            "ready",
            "waiting",
            ("none", None),
            "1",
        );
        let mut deliveries = ChildResultDeliveries::new(&state);
        child_result_delivery::tick(&state, &mut deliveries)
            .await
            .unwrap();
        assert_eq!(busy.provider.steered().len(), 1);

        // No delivery poll sees what the child did between the turn and stop.
        report_child(&state, &busy.authority, "ready", activity, attention, count);
        let resting = stop_terminal(&mut state, &busy.authority, boundary).await;
        assert_eq!(resting.is_some(), boundary == Resting);
        for mut poll in [ChildResultDeliveries::new(&state), deliveries] {
            child_result_delivery::tick(&state, &mut poll)
                .await
                .unwrap();
            let steers = busy.provider.steered();
            assert_eq!(steers.len(), if quiet { 1 } else { 2 });
            if !quiet {
                assert!(steers[1].contains("was stopped"));
            }
            assert!(busy.queue(&state).await.is_empty());
        }
    }
}

#[tokio::test]
async fn each_parent_hears_a_stop_only_if_its_turn_was_still_waiting() {
    let (_root, mut state, _, wakes) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed; 2],
        vec![DeliveryOutcome::Succeed],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let busy = BusyCoordinator::start(&state).await;
    busy.provider.lack_steering();
    let other = spawn_registered_child(
        &state,
        json!({
            "parent": {"sessionId": PARENT_SESSION, "workspaceId": PARENT_WORKSPACE},
            "agentName": "other", "idempotencyKey": "other",
        }),
    )
    .await;
    let other = state
        .store
        .agent_checkpoint_binding_authority(&other.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    for child in [&busy.authority, &other] {
        report_child(&state, child, "ready", "waiting", ("none", None), "1");
    }
    let mut deliveries = ChildResultDeliveries::new(&state);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(wakes.requests().len(), 1);
    parent_reads_inbox(&state, &context, "read-other").await;
    assert_eq!(
        busy.queue(&state).await[0].preview.lines().next(),
        Some("Your child Run **fix-12** finished a turn and is waiting for more work.")
    );
    for child in [&busy.authority, &other] {
        assert!(
            stop_terminal(&mut state, child, Boundary::Resting)
                .await
                .is_some()
        );
    }
    for mut poll in [ChildResultDeliveries::new(&state), deliveries] {
        child_result_delivery::tick(&state, &mut poll)
            .await
            .unwrap();
        assert_eq!(wakes.requests().len(), 1);
        let queue = busy.queue(&state).await;
        assert_eq!(queue.len(), 1);
        assert!(
            queue[0]
                .preview
                .starts_with("Your child Run **fix-12** was stopped.")
        );
    }
}

#[tokio::test]
async fn a_quiet_stop_keeps_the_turn_chat_put_back_after_an_interrupt() {
    let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let lead = BusyLead::start(&state, &["work-5"]).await;
    lead.provider.drop_steers_on_stop();
    lead.report(&state, 0, "waiting", ("none", None), "1");
    let mut deliveries = ChildResultDeliveries::new(&state);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(lead.provider.steered().len(), 1);
    let evidence = stop_terminal(&mut state, &lead.children[0], Boundary::Resting)
        .await
        .unwrap();
    assert_eq!(evidence.heard_turn.as_ref(), Some(&evidence.turn));
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    interrupt_lead(&state, &lead.lead.binding, StopFrom::Connection).await;
    let queue = lead.queue(&state).await;
    assert_eq!(queue.len(), 1);
    assert!(queue[0].1.contains("finished a turn"));
    for mut poll in [ChildResultDeliveries::new(&state), deliveries] {
        child_result_delivery::tick(&state, &mut poll)
            .await
            .unwrap();
        assert_eq!(lead.queue(&state).await, queue);
        assert_eq!(lead.provider.steered().len(), 1);
    }
}

#[tokio::test]
async fn an_idle_host_left_by_another_build_cannot_confirm_the_stop_fence() {
    let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let lead = BusyLead::start(&state, &["work-5"]).await;
    lead.report(&state, 0, "waiting", ("none", None), "1");
    lead.rewrite_report(&state, 0, |session| {
        session["host_build_version"] = json!("old-host")
    });
    let mut deliveries = ChildResultDeliveries::new(&state);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(lead.provider.steered().len(), 1);
    assert!(
        stop_terminal(&mut state, &lead.children[0], Boundary::Unfenced)
            .await
            .is_none()
    );
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert!(lead.provider.steered()[1].contains("was stopped"));
}

/// Under `attention` a parent chose not to hear of finished turns, so having
/// heard none is no reason to tell it of the stop (#4626).
#[tokio::test]
async fn under_attention_stopping_a_resting_child_sends_no_message_and_no_wake() {
    let (_root, mut state, _, wakes) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 2],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    set_policy(&state, &child, "attention").await;
    let agent = &child.plan.agent_id;
    finish_chat_turn(&mut state, agent).await;
    let mut deliveries = ChildResultDeliveries::new(&state);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(wakes.requests().len(), 0);
    let before = worker_read(&state, &context, "read-before", &json!(0), 128, None).await;
    let turn = child_result_delivery::settlement(&state, agent).await;
    stop(&state, agent).await;

    // The first pass, a later one, and one after a restart of the backend.
    let mut restarted = ChildResultDeliveries::new(&state);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    child_result_delivery::tick(&state, &mut restarted)
        .await
        .unwrap();
    assert_eq!(wakes.requests().len(), 0);
    let after = worker_read(
        &state,
        &context,
        "read-stop",
        &before["nextCursor"],
        128,
        None,
    )
    .await;
    assert_eq!(after["events"], json!([]));

    // What `dure runs show` and `dure wait --children next` read: the stop is
    // an outcome of its own, which ends a wait that saw the turn.
    let stopped = child_result_delivery::settlement(&state, agent).await;
    assert_eq!(stopped.reading, json!({"state": "stopped"}));
    assert_ne!(stopped.outcome_id.unwrap(), turn.outcome_id.unwrap());

    // Held back like any other outcome: a later mode that covers it brings it,
    // once, also after passes that kept it quiet.
    set_policy(&state, &child, "all").await;
    for _ in 0..2 {
        child_result_delivery::tick(&state, &mut deliveries)
            .await
            .unwrap();
        assert_eq!(wakes.requests().len(), 1);
    }
}

/// What a child was doing when it was stopped, and whether its parent hears of
/// the stop. No finished turn was heard before: `attention` drops only the
/// stop of a child at rest.
#[tokio::test]
async fn each_notify_mode_reports_the_stops_it_covers() {
    use Boundary::*;
    let none = ("none", None);
    let unsent = |session: &mut Value| session["controllerInputPending"] = json!(true);
    let background =
        |session: &mut Value| session["agentRuntimeState"]["background_work"] = json!(true);
    let plain = |_: &mut Value| {};
    type Attention = (&'static str, Option<&'static str>);
    type Case = (
        &'static str,
        &'static str,
        Attention,
        Boundary,
        fn(&mut Value),
    );
    let cases: [Case; 10] = [
        ("resting", "waiting", none, Resting, plain),
        ("in a turn", "working", none, Unfenced, plain),
        (
            "a question",
            "waiting",
            ("input_required", Some("q")),
            Unfenced,
            plain,
        ),
        (
            "an approval",
            "working",
            ("approval_required", Some("p")),
            Unfenced,
            plain,
        ),
        ("failed", "waiting", ("error", Some("e")), Unfenced, plain),
        ("unsent text", "waiting", none, Unfenced, unsent),
        ("background work", "waiting", none, Unfenced, background),
        ("began a turn", "waiting", none, Resumed, plain),
        ("exited by itself", "waiting", none, Exited, plain),
        ("an older broker", "waiting", none, OlderBroker, plain),
    ];
    for mode in ["all", "attention", "none"] {
        for (did, activity, attention, boundary, change) in cases {
            let told = match mode {
                "all" => true,
                "attention" => did != "resting",
                _ => false,
            };
            let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
            let lead = BusyLead::start(&state, &["work-5"]).await;
            set_policy(&state, &lead.runs[0], mode).await;
            lead.report(&state, 0, activity, attention, "1");
            lead.rewrite_report(&state, 0, change);
            let evidence = stop_terminal(&mut state, &lead.children[0], boundary).await;
            assert_eq!(evidence.is_some(), did == "resting", "{mode}: {did}");
            for _ in 0..2 {
                child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
                    .await
                    .unwrap();
                let heard = lead.provider.steered();
                assert_eq!(heard.len(), usize::from(told), "{mode}: {did}");
                assert!(
                    heard.iter().all(|text| text.contains("was stopped")),
                    "{mode}: {did}: {heard:?}"
                );
                assert!(lead.queue(&state).await.is_empty(), "{mode}: {did}");
            }
        }
    }
}

#[tokio::test]
async fn under_attention_a_stop_with_unreadable_evidence_reaches_the_parent() {
    let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let lead = BusyLead::start(&state, &["work-5"]).await;
    set_policy(&state, &lead.runs[0], "attention").await;
    lead.report(&state, 0, "waiting", ("none", None), "1");
    assert!(
        stop_terminal(&mut state, &lead.children[0], Boundary::Resting)
            .await
            .is_some()
    );
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    let broken = sqlx::query("UPDATE agent_runtime_closes SET resting_turn_json = '{'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(broken.rows_affected(), 1);
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    let heard = lead.provider.steered();
    assert_eq!(heard.len(), 1);
    assert!(heard[0].contains("was stopped"));
}

/// Nobody ordered these, so no evidence of rest speaks for them.
#[tokio::test]
async fn under_attention_a_parent_hears_of_an_exit_nobody_ordered_and_of_a_failure() {
    for (lifecycle, attention, said) in [
        ("exited", ("none", None), "exited"),
        ("ready", ("error", Some("e")), "stopped on an error"),
    ] {
        let (_root, state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
        let lead = BusyLead::start(&state, &["work-5"]).await;
        set_policy(&state, &lead.runs[0], "attention").await;
        lead.report(&state, 0, "waiting", ("none", None), "1");
        child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
            .await
            .unwrap();
        assert!(lead.provider.steered().is_empty());
        report_child(
            &state,
            &lead.children[0],
            lifecycle,
            "waiting",
            attention,
            "1",
        );
        for _ in 0..2 {
            child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
                .await
                .unwrap();
            let heard = lead.provider.steered();
            assert_eq!(heard.len(), 1, "{said}");
            assert!(heard[0].contains(said), "{heard:?}");
        }
    }
}

/// The stop request names no one who ordered it, so a parent's own stop is
/// told like any other: which child, that it was stopped, and the command
/// that shows the turn it cut off.
#[tokio::test]
async fn a_parents_own_stop_in_the_middle_of_a_turn_still_says_what_was_cut_off() {
    for mode in ["all", "attention"] {
        let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
        let busy = BusyCoordinator::start(&state).await;
        set_policy(&state, &busy.child, mode).await;
        let agent = &busy.authority.binding.agent_id;
        let mut chat = finish_chat_turn(&mut state, agent).await;
        chat.commit(
            &state,
            vec![chat.lifecycle("next", AgentTimelineLifecycleStateV1::TurnStarted)],
        )
        .await;
        stop(&state, agent).await;
        for _ in 0..2 {
            child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
                .await
                .unwrap();
            let heard = busy.provider.steered();
            assert_eq!(heard.len(), 1, "{mode}");
            assert!(heard[0].contains("Your child Run **fix-12** was stopped."));
            assert!(heard[0].contains(&format!(
                "Read its conversation with `dure transcript {agent}`."
            )));
        }
    }
}

/// An agent of another computer hears by the same rule, and a question that
/// still waited for it there is withdrawn with the quiet stop.
#[tokio::test]
async fn under_attention_a_resting_childs_stop_leaves_nothing_for_the_other_computer() {
    let read = || read_body_accepting(0, &["child_result"]);
    let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let (child, _repository) = spawn_child_linked_to(
        &state,
        json!({ "parentClient": { "clientId": COMPUTER, "agentId": "remote-lead" } }),
    )
    .await;
    set_policy(&state, &child, "attention").await;
    outbox_request(&state, "client_outbox.read", read())
        .await
        .unwrap();
    let agent = &child.plan.agent_id;
    let mut chat = finish_chat_turn(&mut state, agent).await;
    let mut deliveries = ChildResultDeliveries::new(&state);
    chat.commit(
        &state,
        vec![chat.ask("later", AgentPendingRequestKindV1::Question)],
    )
    .await;
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let waiting = outbox_request(&state, "client_outbox.read", read())
        .await
        .unwrap();
    assert_eq!(
        waiting["entries"][0]["content"]["outcome"],
        "input_required"
    );
    chat.commit(&state, vec![chat.answer("later")]).await;
    stop(&state, agent).await;
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let after = outbox_request(&state, "client_outbox.read", read())
        .await
        .unwrap();
    assert_eq!(after["entries"], json!([]));
}

pub(in crate::workflow_tests) async fn stop_via_api(
    state: &ServiceState,
    request_id: &str,
    operation: &str,
    body: Value,
) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, request_id, "", Value::Null);
    wire.operation = operation.into();
    wire.expected.required_capabilities = vec![operation.into()];
    if body.get("caller").is_some() || body.get("callerClient").is_some() {
        wire.expected
            .required_capabilities
            .push("agent_runtime.stop.caller.v1".into());
    }
    wire.body = body;
    dispatch(state, &wire).await
}

/// Point 2 of #4626: the parent that ordered the stop of a resting child is
/// never woken for it in any notify mode (`all`, `attention`, `none`), even
/// when it had not heard the child's last turn and after a restart or policy
/// change to `all`.
#[tokio::test]
async fn a_parents_own_stop_of_a_resting_child_is_quiet_in_every_notify_mode() {
    for mode in ["all", "attention", "none"] {
        let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
        let busy = BusyCoordinator::start(&state).await;
        set_policy(&state, &busy.child, mode).await;
        let agent = &busy.authority.binding.agent_id;
        finish_chat_turn(&mut state, agent).await;

        // Parent has NOT heard the finished turn yet; parent itself stops the
        // resting child through `agent_runtime.stop`.
        stop_via_api(
            &state,
            &format!("stop-own-{mode}"),
            "agent_runtime.stop",
            json!({
                "schemaVersion": 1,
                "agentId": agent,
                "caller": { "agentId": busy.coordinator.binding.agent_id },
            }),
        )
        .await
        .unwrap();

        let settled = child_result_delivery::settlement(&state, agent).await;
        assert_eq!(settled.reading, json!({ "state": "stopped" }), "{mode}");

        let mut deliveries = ChildResultDeliveries::new(&state);
        for _ in 0..2 {
            child_result_delivery::tick(&state, &mut deliveries)
                .await
                .unwrap();
            assert!(
                busy.provider.steered().is_empty(),
                "{mode}: parent must not hear of its own resting stop"
            );
        }
        // Survives a control-plane restart and a later switch to `all`.
        if mode != "all" {
            set_policy(&state, &busy.child, "all").await;
        }
        child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
            .await
            .unwrap();
        assert!(
            busy.provider.steered().is_empty(),
            "{mode}: parent's own stop stays quiet after restart and under all"
        );
    }
}

/// Under `all`, a stop of a resting child ordered by someone else (another
/// agent or a person with no caller) still reaches the parent when it had not
/// heard the child's last turn.
#[tokio::test]
async fn someone_elses_stop_of_a_resting_child_still_reaches_the_parent_under_all() {
    for (idx, caller) in [None, Some(json!({ "agentId": "agent-sibling" }))]
        .into_iter()
        .enumerate()
    {
        let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
        let busy = BusyCoordinator::start(&state).await;
        set_policy(&state, &busy.child, "all").await;
        let agent = &busy.authority.binding.agent_id;
        finish_chat_turn(&mut state, agent).await;

        let mut body = json!({ "schemaVersion": 1, "agentId": agent });
        if let Some(caller) = &caller {
            body["caller"] = caller.clone();
        }
        stop_via_api(
            &state,
            &format!("stop-other-{idx}"),
            "agent_runtime.stop",
            body,
        )
        .await
        .unwrap();

        child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
            .await
            .unwrap();
        let heard = busy.provider.steered();
        assert_eq!(heard.len(), 1, "caller={caller:?}");
        assert!(heard[0].contains("was stopped"), "{heard:?}");
    }
}

/// Point 3 of #4626: even when the parent itself orders the stop, a child
/// stopped in the middle of a turn, with an open question or with an open
/// approval still tells the parent what was cut off.
#[tokio::test]
async fn a_parents_own_stop_while_working_or_waiting_for_answer_still_reaches_parent() {
    let cases = [
        (
            "in a turn",
            vec![AgentTimelineLifecycleStateV1::TurnStarted],
            None,
        ),
        (
            "open question",
            vec![],
            Some(AgentPendingRequestKindV1::Question),
        ),
        (
            "open approval",
            vec![],
            Some(AgentPendingRequestKindV1::Permission),
        ),
    ];
    for mode in ["all", "attention"] {
        for (idx, (label, lifecycles, request_kind)) in cases.iter().enumerate() {
            let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
            let busy = BusyCoordinator::start(&state).await;
            set_policy(&state, &busy.child, mode).await;
            let agent = &busy.authority.binding.agent_id;
            let mut chat = finish_chat_turn(&mut state, agent).await;
            let mut items = Vec::new();
            for state_kind in lifecycles {
                items.push(chat.lifecycle("mid", state_kind.clone()));
            }
            if let Some(kind) = request_kind {
                items.push(chat.ask("req-1", kind.clone()));
            }
            chat.commit(&state, items).await;

            stop_via_api(
                &state,
                &format!("stop-busy-{mode}-{idx}"),
                "agent_runtime.stop",
                json!({
                    "schemaVersion": 1,
                    "agentId": agent,
                    "caller": { "agentId": busy.coordinator.binding.agent_id },
                }),
            )
            .await
            .unwrap();

            child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
                .await
                .unwrap();
            let heard = busy.provider.steered();
            assert_eq!(heard.len(), 1, "{mode} / {label}");
            assert!(
                heard[0].contains("Your child Run **fix-12** was stopped."),
                "{mode} / {label}: {heard:?}"
            );
            assert!(
                heard[0].contains(&format!(
                    "Read its conversation with `dure transcript {agent}`."
                )),
                "{mode} / {label}: {heard:?}"
            );
        }
    }
}

/// Terminal parent stopping its resting child via `caller: { session }` is
/// quiet under `all` with no inbox message and no wake.
#[tokio::test]
async fn a_terminal_parents_own_stop_via_session_claim_is_quiet_under_all() {
    let (_root, mut state, _, wakes) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 2],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let before = worker_read(&state, &context, "read-before", &json!(0), 128, None).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let agent = &child.plan.agent_id;
    finish_chat_turn(&mut state, agent).await;

    // Parent has not heard the turn yet; parent stops the resting child from
    // its own terminal session.
    stop_via_api(
        &state,
        "stop-terminal-session",
        "agent_runtime.stop",
        json!({
            "schemaVersion": 1,
            "agentId": agent,
            "caller": {
                "session": {
                    "sessionId": PARENT_SESSION,
                    "workspaceId": PARENT_WORKSPACE,
                }
            },
        }),
    )
    .await
    .unwrap();

    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    assert_eq!(wakes.requests().len(), 0);
    let after = worker_read(
        &state,
        &context,
        "read-stop",
        &before["nextCursor"],
        128,
        None,
    )
    .await;
    assert_eq!(after["events"], json!([]));
}

/// Both `agent_runtime.remove` and `dispatch.stop.apply` accept `caller` and
/// keep the parent's own stop of a resting child quiet under `all`.
#[tokio::test]
async fn a_parents_own_remove_and_dispatch_stop_are_quiet_under_all() {
    // 1. agent_runtime.remove
    {
        let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
        let busy = BusyCoordinator::start(&state).await;
        let agent = &busy.authority.binding.agent_id;
        finish_chat_turn(&mut state, agent).await;
        stop_via_api(
            &state,
            "remove-own",
            "agent_runtime.remove",
            json!({
                "schemaVersion": 1,
                "agentId": agent,
                "caller": { "agentId": busy.coordinator.binding.agent_id },
            }),
        )
        .await
        .unwrap();
        child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
            .await
            .unwrap();
        assert!(busy.provider.steered().is_empty());
    }

    // 2. dispatch.stop.preview + dispatch.stop.apply
    {
        let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
        let busy = BusyCoordinator::start(&state).await;
        let agent = &busy.authority.binding.agent_id;
        finish_chat_turn(&mut state, agent).await;

        let preview = stop_via_api(
            &state,
            "dispatch-preview-1",
            "dispatch.stop.preview",
            json!({
                "schemaVersion": 1,
                "spawnOperationId": busy.child.operation_id,
                "workspaceDisposition": "preserve",
            }),
        )
        .await
        .unwrap();
        let receipt = &preview["receipt"];
        stop_via_api(
            &state,
            "dispatch-apply-1",
            "dispatch.stop.apply",
            json!({
                "schemaVersion": 1,
                "operationId": receipt["plan"]["operationId"],
                "planToken": receipt["plan"]["planToken"],
                "expectedJournalRevision": receipt["journalRevision"],
                "caller": { "agentId": busy.coordinator.binding.agent_id },
            }),
        )
        .await
        .unwrap();
        child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
            .await
            .unwrap();
        assert!(busy.provider.steered().is_empty());
    }
}

/// A remote computer parent (`parentClient`) stopping its resting child with
/// `callerClient` gets no stop entry under `all`, and any pending question in
/// the outbox is withdrawn.
#[tokio::test]
async fn a_remote_parents_own_stop_of_a_resting_child_is_quiet_under_all() {
    let read = || read_body_accepting(0, &["child_result"]);
    let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let (child, _repository) = spawn_child_linked_to(
        &state,
        json!({ "parentClient": { "clientId": COMPUTER, "agentId": "remote-lead" } }),
    )
    .await;
    outbox_request(&state, "client_outbox.read", read())
        .await
        .unwrap();
    let agent = &child.plan.agent_id;
    finish_chat_turn(&mut state, agent).await;

    stop_via_api(
        &state,
        "stop-remote-own",
        "agent_runtime.stop",
        json!({
            "schemaVersion": 1,
            "agentId": agent,
            "callerClient": { "clientId": COMPUTER, "agentId": "remote-lead" },
        }),
    )
    .await
    .unwrap();
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    let after = outbox_request(&state, "client_outbox.read", read())
        .await
        .unwrap();
    assert_eq!(after["entries"], json!([]));
}

/// Invalid caller shapes are rejected before any stop is admitted.
#[tokio::test]
async fn invalid_stop_caller_is_refused() {
    let (_root, state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let agent = &child.plan.agent_id;
    let bad_bodies = [
        json!({ "schemaVersion": 1, "agentId": agent, "caller": {} }),
        json!({
            "schemaVersion": 1,
            "agentId": agent,
            "caller": { "agentId": "agent-lead" },
            "callerClient": { "clientId": COMPUTER, "agentId": "remote-lead" },
        }),
        json!({
            "schemaVersion": 1,
            "agentId": agent,
            "callerClient": { "clientId": "bad id with spaces", "agentId": "remote-lead" },
        }),
    ];
    for operation in ["agent_runtime.stop", "agent_runtime.remove"] {
        for (idx, body) in bad_bodies.iter().enumerate() {
            let err = stop_via_api(
                &state,
                &format!("bad-{operation}-{idx}"),
                operation,
                body.clone(),
            )
            .await
            .unwrap_err();
            assert_eq!(err.disposition, BackendFailureDispositionV1::Terminal);
        }
    }
}

/// A removal that attaches to an already-stopped close keeps the requester of
/// the stop itself: parent stop + someone else's remove stays quiet, while
/// someone else's stop + parent remove still notifies the parent under `all`.
#[tokio::test]
async fn stop_then_remove_keeps_the_first_stop_requester() {
    // Parent stops first, then a person removes (no caller) -> stays quiet.
    {
        let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
        let busy = BusyCoordinator::start(&state).await;
        let agent = &busy.authority.binding.agent_id;
        finish_chat_turn(&mut state, agent).await;
        stop_via_api(
            &state,
            "stop-first-own",
            "agent_runtime.stop",
            json!({
                "schemaVersion": 1,
                "agentId": agent,
                "caller": { "agentId": busy.coordinator.binding.agent_id },
            }),
        )
        .await
        .unwrap();
        stop_via_api(
            &state,
            "remove-second-person",
            "agent_runtime.remove",
            json!({ "schemaVersion": 1, "agentId": agent }),
        )
        .await
        .unwrap();
        child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
            .await
            .unwrap();
        assert!(busy.provider.steered().is_empty());
    }

    // Person stops first (no caller), then parent removes -> parent is told.
    {
        let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
        let busy = BusyCoordinator::start(&state).await;
        let agent = &busy.authority.binding.agent_id;
        finish_chat_turn(&mut state, agent).await;
        stop_via_api(
            &state,
            "stop-first-person",
            "agent_runtime.stop",
            json!({ "schemaVersion": 1, "agentId": agent }),
        )
        .await
        .unwrap();
        stop_via_api(
            &state,
            "remove-second-own",
            "agent_runtime.remove",
            json!({
                "schemaVersion": 1,
                "agentId": agent,
                "caller": { "agentId": busy.coordinator.binding.agent_id },
            }),
        )
        .await
        .unwrap();
        child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
            .await
            .unwrap();
        let heard = busy.provider.steered();
        assert_eq!(heard.len(), 1);
        assert!(heard[0].contains("was stopped"));
    }
}

/// A parent whose Run recorded only its earlier terminal Session (`parent`,
/// no `parentAgent`) still silences its own resting stop of a terminal child
/// after moving to Chat.
#[tokio::test]
async fn a_parent_that_moved_from_terminal_session_to_chat_still_silences_its_own_stop() {
    let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let coordinator = manage_coordinator(&state).await;
    prepare_exact_session_run(&state).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let child_authority = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    // Move the lead from its terminal session to Chat.
    let lead_chat = move_child_to_chat(&state, &coordinator).await;
    let commands = Arc::new(RecordingCommands::default());
    state
        .agent_conversation_runtimes
        .register(lead_chat.clone(), commands.clone())
        .unwrap();

    // Terminal child rests after turn 1 (lead has not heard it yet).
    report_child(
        &state,
        &child_authority,
        "ready",
        "waiting",
        ("none", None),
        "1",
    );
    let agent = &child.plan.agent_id;
    let attempt_id = format!("req-moved-stop-{agent}");
    let intent =
        agent_runtime_close_apply::prepare_close_intent(&state, &attempt_id, &stop_body(agent))
            .await
            .unwrap();
    let op = &intent.operation_id;
    let receipt = stop_receipt(&child_authority, op, Boundary::Resting);
    let _calls = install_stop_broker(&mut state, op, receipt, Boundary::Resting);

    stop_via_api(
        &state,
        &attempt_id,
        "agent_runtime.stop",
        json!({
            "schemaVersion": 1,
            "agentId": agent,
            "caller": { "agentId": coordinator },
        }),
    )
    .await
    .unwrap();

    assert!(
        state
            .store
            .resting_turn_at_close(op)
            .await
            .unwrap()
            .is_some()
    );
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    assert!(commands.inputs().is_empty());
    let queued = state
        .store
        .read_queued_agent_turns(&lead_chat.interaction_session_id, 0)
        .await
        .unwrap()
        .inputs;
    assert!(queued.is_empty());
}
