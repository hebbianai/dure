use super::*;
use crate::workflow_tests::inbox_digest_tests::worker_read;
use dure_provider_profile::transcript::inbox_wake::InboxWake;

const DRAFT: DeliveryOutcome = DeliveryOutcome::Fail("hmux_input_draft_pending", false);

struct Lead {
    root: TempDir,
    state: ServiceState,
    prompts: FakePromptDeliverer,
    context: Value,
    child: AgentSpawnJournalReceiptV1,
    host: AgentCheckpointBindingAuthorityV1,
    _repository: TempDir,
}

impl Lead {
    async fn new(outcomes: Vec<DeliveryOutcome>) -> Self {
        let (root, state, _, prompts) =
            fixture_with_delivery(vec![LaunchOutcome::Succeed; 2], outcomes).await;
        let (context, _) = prepare_exact_session_run(&state).await;
        let (child, _repository) = spawn_linked_child(&state).await;
        let host = state
            .store
            .agent_checkpoint_binding_authority(&child.plan.agent_id)
            .await
            .unwrap()
            .unwrap();
        Self {
            root,
            state,
            prompts,
            context,
            child,
            host,
            _repository,
        }
    }

    /// Each call starts with a fresh delivery pass, as after a backend restart.
    async fn observe(&self, attention: (&str, Option<&str>)) {
        report_child(&self.state, &self.host, "ready", "working", attention, "0");
        pass(&self.state, &mut ChildResultDeliveries::new(&self.state)).await;
    }

    async fn restart(&mut self) {
        self.state.store.close().await;
        let (mut state, _) =
            reopen_fixture_service_state(&self.state, &self.root.path().join("domain.sqlite"))
                .await;
        state.workflow_prompt_deliverer = Arc::new(self.prompts.clone());
        self.state = state;
    }

    async fn read(&self) -> Vec<Value> {
        let (state, context) = (&self.state, &self.context);
        let read = worker_read(state, context, "read-requests", &json!(0), 128, None).await;
        let mut messages = Vec::new();
        for event in read["events"].as_array().unwrap() {
            if let Some(id) = event["kind"]["interactionId"].as_str() {
                let message = parent_message(state, context, id).await;
                messages.push(message["common"].clone());
            }
        }
        messages
    }

    fn message_id(&self, marker: &str) -> String {
        child_result_delivery::interaction_id(
            &self.child.operation_id,
            &ChildParent::of(&self.child.plan.request).unwrap(),
            marker,
        )
    }

    async fn retry(&self) {
        let later = crate::now_ms().unwrap() + 60_000;
        crate::interaction_wake::retry_queued_wakes(&self.state, later, &mut Default::default())
            .await;
    }

    fn delay_host(&mut self, delay: &str) {
        let host = self.root.path().join("hmux-fixture");
        let script = crate::fixture_programs::script_at(&host);
        write_fixture_executable(
            &host,
            format!(
                "#!/bin/sh\nif [ \"$6\" = '{}' ]; then {delay}; fi\n{script}",
                self.host.binding.session_id
            ),
        );
        self.state.hmux_identity = resolve_hmux_toolchain_identity(
            &host,
            &self.state.hmux_identity.runtime_executable_path,
            &self.state.hmux_identity.discovery_root,
        )
        .unwrap();
    }

    async fn db(&self) -> sqlx::SqlitePool {
        sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(self.root.path().join("domain.sqlite")),
        )
        .await
        .unwrap()
    }
}

#[tokio::test]
async fn a_new_request_wakes_immediately_after_a_held_one_was_answered() {
    let lead = Lead::new(vec![DRAFT, DeliveryOutcome::Succeed]).await;
    lead.observe(("approval_required", Some("first"))).await;
    lead.observe(("none", None)).await;
    lead.retry().await;
    assert_eq!(lead.prompts.requests().len(), 1, "answer stays quiet");
    lead.observe(("input_required", Some("next"))).await;
    assert_eq!(lead.prompts.requests().len(), 2, "no wait for a retry");
}

#[tokio::test]
async fn a_replacement_has_its_own_retry_window_after_a_day() {
    let lead = Lead::new(vec![DRAFT, DRAFT, DeliveryOutcome::Succeed]).await;
    lead.observe(("input_required", Some("first"))).await;
    let db = lead.db().await;
    let aged = sqlx::query(
        "UPDATE workflow_interaction_events SET event_json=json_set(event_json, '$.recordedAtMs', 1)
         WHERE json_extract(event_json, '$.kind.kind')='interaction_opened'",
    ).execute(&db).await.unwrap();
    assert_eq!(aged.rows_affected(), 1);
    lead.observe(("approval_required", Some("next"))).await;
    lead.retry().await;
    let attempts = lead.prompts.requests();
    assert_eq!(attempts.len(), 3);
    assert_ne!(attempts[0].handoff, attempts[1].handoff);
    assert_eq!(attempts[1].handoff, attempts[2].handoff);
}

async fn unreadable_child() -> Lead {
    let lead = Lead::new(vec![DRAFT, DRAFT, DRAFT, DRAFT, DeliveryOutcome::Succeed]).await;
    let (state, host) = (&lead.state, &lead.host);
    let mut deliveries = ChildResultDeliveries::new(state);
    for turn in 1..=4 {
        report_child(
            state,
            host,
            "ready",
            "waiting",
            ("none", None),
            &turn.to_string(),
        );
        pass(state, &mut deliveries).await;
    }
    lead.observe(("approval_required", Some("first"))).await;
    fs::remove_file(
        state
            .hmux_identity
            .discovery_root
            .join(format!("session-{}.json", host.binding.session_id)),
    )
    .unwrap();
    pass(state, &mut ChildResultDeliveries::new(state)).await;
    lead
}

#[tokio::test]
async fn an_unreadable_child_does_not_prevent_get_after_events_read() {
    let lead = unreadable_child().await;
    let read = lead.read().await;
    assert_eq!(read.len(), 5);
    assert_eq!(read[4]["title"], "fix-12 needs approval");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unreadable_child_does_not_hide_a_digest_or_its_other_messages() {
    let lead = unreadable_child().await;
    let wake = InboxWake::read(&lead.prompts.requests().last().unwrap().handoff).unwrap();
    assert_eq!(wake.messages, 5);
    let state = Arc::new(lead.state);
    let inspected = invoke_orchestration(
        &state,
        "inspect-child",
        "interaction.wake.inspect",
        json!({ "schemaVersion": 1, "reference": wake.reference }),
    )
    .await;
    let inbox = crate::phone_hub::PhoneHubService::inbox_wakes(Arc::downgrade(&state));
    let phone = tokio::task::spawn_blocking(move || inbox.told(&wake.reference, wake.messages))
        .await
        .unwrap();
    let shown = inspected["receipt"]["messages"].as_array().unwrap();
    assert_eq!(shown.len(), 5);
    assert_eq!(phone.len(), 5);
    for (row, message) in shown.iter().zip(phone) {
        assert_eq!(row["text"], message.text);
    }
}

async fn pass(state: &ServiceState, deliveries: &mut ChildResultDeliveries) {
    child_result_delivery::tick(state, deliveries)
        .await
        .unwrap();
}

#[tokio::test]
async fn quiet_child_reports_once_across_restarts_and_still_finishes_its_turn() {
    let mut lead = Lead::new(vec![DeliveryOutcome::Succeed; 3]).await;
    let mut deliveries = ChildResultDeliveries::new(&lead.state);
    let mut hosts = HostPass::default();
    let state = &lead.state;
    report_child(state, &lead.host, "ready", "working", ("none", None), "0");
    quiet_pass(state, &mut deliveries).await;
    host_pass_reads_child(state, &mut hosts, &lead.host, true).await;
    assert!(lead.prompts.requests().is_empty());

    // The Host still reports working. Only the quiet window changed.
    let since = crate::now_ms().unwrap() - 8_000_000;
    report_quiet_child(state, &lead.host, since);
    host_pass_reads_child(state, &mut hosts, &lead.host, true).await;
    quiet_pass(state, &mut deliveries).await;
    assert_eq!(lead.prompts.requests().len(), 1);
    assert!(!state.run_links.is_settled(&lead.child.operation_id));
    assert_eq!(
        lead.read().await[0]["title"],
        "fix-12 has had no output for at least an hour"
    );

    lead.restart().await;
    let state = &lead.state;
    let mut deliveries = ChildResultDeliveries::new(state);
    quiet_pass(state, &mut deliveries).await;
    assert_eq!(lead.prompts.requests().len(), 1);

    // More work and then a second wait, with no completed turn between them.
    report_child(state, &lead.host, "ready", "working", ("none", None), "0");
    quiet_pass(state, &mut deliveries).await;
    report_quiet_child(state, &lead.host, since + 4_000_000);
    quiet_pass(state, &mut deliveries).await;
    assert_eq!(lead.prompts.requests().len(), 2);
    assert_eq!(lead.read().await.len(), 2);
    report_child(state, &lead.host, "ready", "waiting", ("none", None), "1");
    quiet_pass(state, &mut deliveries).await;
    assert_eq!(lead.read().await[2]["title"], "fix-12 finished a turn");
    assert!(state.run_links.is_settled(&lead.child.operation_id));
}

#[tokio::test]
async fn quiet_chat_child_reports_once_per_wait_and_still_finishes() {
    let lead = Lead::new(vec![DeliveryOutcome::Succeed; 3]).await;
    let state = &lead.state;
    let agent = &lead.child.plan.agent_id;
    let mut chat = ChatConversation {
        binding: move_child_to_chat(state, agent).await,
        sequence: 0,
    };
    let provider = Arc::new(RecordingCommands::default());
    state
        .agent_conversation_runtimes
        .register(chat.binding.clone(), provider.clone())
        .unwrap();
    chat.commit(
        state,
        vec![chat.lifecycle("started", AgentTimelineLifecycleStateV1::TurnStarted)],
    )
    .await;
    let mut deliveries = ChildResultDeliveries::new(state);
    pass(state, &mut deliveries).await;
    assert!(lead.prompts.requests().is_empty());

    let since = crate::now_ms().unwrap() as u64 - 8_000_000;
    for (index, start) in [since, since + 4_000_000].into_iter().enumerate() {
        *provider.quiet_since.lock().unwrap() = Some(start);
        state
            .agent_conversations
            .service()
            .invalidate_runtime(&chat.binding)
            .await
            .unwrap();
        pass(state, &mut deliveries).await;
        assert_eq!(lead.prompts.requests().len(), index + 1);
        deliveries = ChildResultDeliveries::new(state);
        pass(state, &mut deliveries).await;
        let read = lead.read().await;
        assert_eq!(read.len(), index + 1);
        assert_eq!(
            read[index]["title"],
            "fix-12 has had no output for at least an hour"
        );
        assert!(
            read[index]["descriptionMarkdown"]
                .as_str()
                .unwrap()
                .contains(&format!("dure transcript {agent}"))
        );
        assert!(!state.run_links.is_settled(&lead.child.operation_id));
    }

    chat.commit(
        state,
        vec![chat.lifecycle("done", AgentTimelineLifecycleStateV1::TurnCompleted)],
    )
    .await;
    pass(state, &mut deliveries).await;
    assert_eq!(lead.read().await[2]["title"], "fix-12 finished a turn");
}

#[tokio::test]
async fn quiet_child_reaches_a_running_chat_parent_once() {
    let (_root, state, _, _) = fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![]).await;
    let lead = BusyLead::start(&state, &["worker"]).await;
    report_quiet_child(
        &state,
        &lead.children[0],
        crate::now_ms().unwrap() - 3_700_000,
    );
    for _ in 0..2 {
        quiet_pass(&state, &mut ChildResultDeliveries::new(&state)).await;
    }
    let messages = lead.provider.steered();
    assert_eq!(messages.len(), 1);
    assert!(messages[0].contains("worker"));
    assert!(messages[0].contains("no output"));
    assert!(lead.queue(&state).await.is_empty());
}

#[tokio::test]
async fn quiet_child_respects_the_run_policy_and_an_explicit_queue_wait() {
    use crate::heavy_turn::{HardwareProfile, HeavyTurns, TurnInfo};
    use crate::workflow_tests::child_result_policy_tests::set_policy;
    let (_root, mut state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![]).await;
    let lead = BusyLead::start(&state, &["worker"]).await;
    let run = &lead.runs[0];
    let since = crate::now_ms().unwrap() - 8_000_000;
    report_quiet_child(&state, &lead.children[0], since);
    let mut deliveries = ChildResultDeliveries::new(&state);
    set_policy(&state, run, "none").await;
    quiet_pass(&state, &mut deliveries).await;
    assert!(lead.provider.steered().is_empty());

    set_policy(&state, run, "attention").await;
    state.heavy_turns = Arc::new(HeavyTurns::with_hardware(
        HardwareProfile {
            logical_cores: None,
            physical_memory_bytes: None,
        },
        Some(1),
    ));
    let enter = |agent_id| {
        state
            .heavy_turns
            .enter(
                TurnInfo {
                    turn_id: String::new(),
                    agent_id,
                    holder: None,
                    command: "build".into(),
                    cwd: None,
                    enqueued_at_ms: since,
                    started_at_ms: None,
                    position: None,
                },
                None,
            )
            .1
    };
    let slot = enter(None);
    let _waiting = enter(Some(run.plan.agent_id.clone()));
    quiet_pass(&state, &mut deliveries).await;
    drop(slot);
    quiet_pass(&state, &mut deliveries).await;
    assert!(lead.provider.steered().is_empty());

    report_quiet_child(&state, &lead.children[0], since + 4_000_000);
    quiet_pass(&state, &mut deliveries).await;
    assert_eq!(lead.provider.steered().len(), 1);
}

#[tokio::test]
async fn quiet_child_defers_an_unreadable_tree_without_delaying_the_result() {
    use crate::agent_runtime_transition_apply::left_work::QUIET_WAIT;
    let lead = Lead::new(vec![DeliveryOutcome::Succeed; 2]).await;
    let state = &lead.state;
    let mut deliveries = ChildResultDeliveries::new(state);
    let since = crate::now_ms().unwrap() - 8_000_000;
    report_quiet_child(state, &lead.host, since);
    QUIET_WAIT.scope(None, pass(state, &mut deliveries)).await;
    quiet_pass(state, &mut deliveries).await;
    assert!(lead.prompts.requests().is_empty());
    deliveries.minutes_later(5);
    quiet_pass(state, &mut deliveries).await;
    assert_eq!(lead.read().await.len(), 1);
    report_quiet_child(state, &lead.host, since + 4_000_000);
    QUIET_WAIT.scope(None, pass(state, &mut deliveries)).await;
    report_child(state, &lead.host, "ready", "waiting", ("none", None), "1");
    pass(state, &mut deliveries).await;
    assert_eq!(lead.read().await[1]["title"], "fix-12 finished a turn");
}

#[tokio::test]
async fn quiet_child_reaches_a_plain_terminal_once_per_wait_across_restarts() {
    let (root, mut state, _, prompts) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed; 2],
        vec![
            DRAFT,
            DeliveryOutcome::Succeed,
            DeliveryOutcome::Fail("hmux_write_failed", true),
            DeliveryOutcome::Succeed,
        ],
    )
    .await;
    let _repo = register_child_project(&state).await;
    let lead =
        spawn_registered_child(&state, json!({"agentName":"lead","idempotencyKey":"lead"})).await;
    let parent = state
        .store
        .agent_checkpoint_binding_authority(&lead.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    super::super::terminal_inbox_tests::report(&state, &parent, "waiting", ("none", None));
    let child = spawn_registered_child(
        &state,
        json!({"parentAgent":{"agentId":lead.plan.agent_id}}),
    )
    .await;
    let host = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    let since = crate::now_ms().unwrap() - 8_000_000;
    report_quiet_child(&state, &host, since);
    quiet_pass(&state, &mut ChildResultDeliveries::new(&state)).await;
    assert_eq!(prompts.requests().len(), 1, "the draft held the first try");
    for (elapsed, attempts) in [(0, 2), (4_000_000, 3)] {
        report_quiet_child(&state, &host, since + elapsed);
        quiet_pass(&state, &mut ChildResultDeliveries::new(&state)).await;
        assert_eq!(prompts.requests().len(), attempts);
        assert!(!state.run_links.is_settled(&child.operation_id));
        state.store.close().await;
        (state, _) = reopen_fixture_service_state(&state, &root.path().join("domain.sqlite")).await;
        state.workflow_prompt_deliverer = Arc::new(prompts.clone());
        quiet_pass(&state, &mut ChildResultDeliveries::new(&state)).await;
        assert_eq!(
            prompts.requests().len(),
            attempts,
            "never repeat a possible write"
        );
    }
    let attempts = prompts.requests();
    let key = |i: usize| &attempts[i].delivery_idempotency_key;
    assert_eq!(key(0), key(1));
    assert_ne!(key(1), key(2));
    assert_eq!(attempts[1].session.terminal_epoch, parent.terminal_epoch);
    assert!(attempts[1].handoff.contains("fix-12 has had no output"));
    assert!(
        attempts[1]
            .handoff
            .contains(&format!("dure read {}", child.plan.agent_id))
    );
    report_child(&state, &host, "ready", "waiting", ("none", None), "1");
    quiet_pass(&state, &mut ChildResultDeliveries::new(&state)).await;
    assert!(
        prompts.requests()[3]
            .handoff
            .contains("fix-12 finished a turn")
    );
}

#[tokio::test]
async fn unread_requests_follow_each_child_across_restarts() {
    let lead = Lead::new(vec![DeliveryOutcome::Succeed; 6]).await;
    let state = &lead.state;
    let host = other_child(state).await;
    let first = ("approval_required", Some("first"));
    report_child(state, &host, "ready", "working", first, "0");
    lead.observe(first).await;
    assert_eq!(lead.prompts.requests().len(), 1);
    lead.observe(("input_required", Some("second"))).await;
    let read = lead.read().await;
    let mut titles: Vec<_> = read.iter().map(|m| m["title"].as_str().unwrap()).collect();
    titles.sort_unstable();
    assert_eq!(
        titles,
        [
            "beta needs approval",
            "fix-12 needs input",
            "fix-12 no longer waits for an answer"
        ]
    );
    // A lead moving into Chat checks the terminal read by outcome key.
    let key = lead.message_id(&format!(
        "input_required:{}:0:second",
        lead.host.terminal_epoch
    ));
    assert!(state.store.orchestration_message_read(&key).await.unwrap());
    lead.observe(("input_required", Some("second"))).await;
    assert_eq!(
        lead.prompts.requests().len(),
        1,
        "reading a replacement survives a restart"
    );
}

#[tokio::test]
async fn a_restart_finishes_a_missing_wake_once_for_either_kind_of_request() {
    for kind in ["approval_required", "input_required"] {
        let mut lead = Lead::new(vec![DeliveryOutcome::Succeed]).await;
        // Simulate a crash after the open committed but before the wake request.
        let db = lead.db().await;
        sqlx::query(
            "CREATE TRIGGER refuse_wake BEFORE UPDATE ON workflow_interaction_deliveries
            WHEN json_extract(NEW.delivery_json, '$.receipt.wake') IS NOT NULL
            BEGIN SELECT RAISE(ABORT, 'wake unavailable'); END",
        )
        .execute(&db)
        .await
        .unwrap();
        lead.observe((kind, Some("first"))).await;
        assert!(lead.prompts.requests().is_empty());
        let id = lead.message_id(&format!("{kind}:{}:0:first", lead.host.terminal_epoch));
        let store = &lead.state.store;
        let committed = store.orchestration_message_progress(&id).await.unwrap();
        assert_eq!(committed.len(), 1);
        assert!(committed[0].receipt.wake.is_none());
        sqlx::query("DROP TRIGGER refuse_wake")
            .execute(&db)
            .await
            .unwrap();
        for _ in 0..2 {
            lead.restart().await;
            lead.observe((kind, Some("first"))).await;
            assert_eq!(lead.prompts.requests().len(), 1);
        }
        let read = lead.read().await;
        assert_eq!(read.len(), 1);
        assert!(read[0]["title"].as_str().unwrap().contains("needs"));
    }
}

#[tokio::test]
async fn a_held_wake_after_restart_only_fires_for_a_still_open_request() {
    for answered in [true, false] {
        let lead = Lead::new(vec![DRAFT, DeliveryOutcome::Succeed]).await;
        let state = &lead.state;
        let binding = move_child_to_chat(state, &lead.child.plan.agent_id).await;
        let mut chat = ChatConversation {
            binding,
            sequence: 0,
        };
        chat.commit(
            state,
            vec![
                chat.lifecycle("started", AgentTimelineLifecycleStateV1::TurnStarted),
                chat.ask("question", AgentPendingRequestKindV1::Question),
            ],
        )
        .await;
        pass(state, &mut ChildResultDeliveries::new(state)).await;
        assert_eq!(lead.prompts.requests().len(), 1);
        if answered {
            chat.commit(state, vec![chat.answer("question")]).await;
        }
        pass(state, &mut ChildResultDeliveries::new(state)).await;
        lead.retry().await;
        lead.retry().await;
        assert_eq!(lead.prompts.requests().len(), if answered { 1 } else { 2 });
        let read = lead.read().await;
        assert_eq!(read.len(), 1);
        assert_eq!(read[0]["title"] == "fix-12 needs input", !answered);
    }
}

#[tokio::test]
async fn an_unread_request_never_replaces_a_turn_failure_or_exit() {
    let lead = Lead::new(vec![DeliveryOutcome::Succeed; 5]).await;
    let state = &lead.state;
    let mut deliveries = ChildResultDeliveries::new(state);
    for (lifecycle, activity, attention) in [
        ("ready", "waiting", ("none", None)),
        ("ready", "working", ("approval_required", Some("approval"))),
        ("ready", "waiting", ("error", Some("error"))),
        ("ready", "working", ("input_required", Some("question"))),
        ("exited", "waiting", ("none", None)),
    ] {
        report_child(state, &lead.host, lifecycle, activity, attention, "1");
        pass(state, &mut deliveries).await;
    }
    let read = lead.read().await;
    assert_eq!(read.len(), 5);
    for outcome in [
        dure_app::ChildOutcomeV1::TurnCompleted,
        dure_app::ChildOutcomeV1::Error,
        dure_app::ChildOutcomeV1::Exited,
    ] {
        let title = format!("fix-12 {}", outcome.phrase());
        assert_eq!(
            read.iter().filter(|m| m["title"] == title).count(),
            1,
            "{title}"
        );
    }
    assert_eq!(
        read.iter()
            .filter(|m| m["title"] == "fix-12 no longer waits for an answer")
            .count(),
        2
    );
}

#[tokio::test]
async fn five_requests_answered_before_the_lead_reads_leave_one_wake_and_no_wait() {
    for kind in ["approval_required", "input_required"] {
        let lead = Lead::new(vec![DeliveryOutcome::Succeed; 5]).await;
        let (state, host) = (&lead.state, &lead.host);
        let mut deliveries = ChildResultDeliveries::new(state);
        for i in 0..5 {
            let id = format!("request-{i}");
            report_child(state, host, "ready", "working", (kind, Some(&id)), "0");
            pass(state, &mut deliveries).await;
            assert_eq!(lead.prompts.requests().len(), 1);
            report_child(state, host, "ready", "working", ("none", None), "0");
            pass(state, &mut deliveries).await;
        }
        assert_eq!(lead.prompts.requests().len(), 1);
        let read = lead.read().await;
        assert_eq!(read.len(), 5);
        for message in read {
            assert_eq!(message["title"], "fix-12 no longer waits for an answer");
            let body = message["descriptionMarkdown"].as_str().unwrap();
            assert!(!body.contains("waiting"));
        }
    }
}

#[tokio::test]
async fn a_new_request_wakes_after_the_first_unread_wake_window() {
    let lead = Lead::new(vec![DeliveryOutcome::Succeed; 3]).await;
    lead.observe(("approval_required", Some("first"))).await;
    lead.observe(("approval_required", Some("second"))).await;
    assert_eq!(lead.prompts.requests().len(), 1);
    let aged = sqlx::query(
        "UPDATE workflow_interaction_deliveries
         SET delivery_json=json_set(delivery_json, '$.receipt.wake.updatedAtMs', 1)
         WHERE json_extract(delivery_json, '$.receipt.wake.state')='triggered'",
    )
    .execute(&lead.db().await)
    .await
    .unwrap();
    assert_eq!(aged.rows_affected(), 1);
    lead.retry().await;
    assert_eq!(lead.prompts.requests().len(), 2);
    let read = lead.read().await;
    assert_eq!(read[0]["title"], "fix-12 no longer waits for an answer");
    assert_eq!(read[1]["title"], "fix-12 needs approval");
    lead.observe(("input_required", Some("third"))).await;
    assert_eq!(
        lead.prompts.requests().len(),
        3,
        "the lead read the first wake"
    );
    let id = read[1]["id"].as_str().unwrap();
    assert_eq!(
        parent_message(&lead.state, &lead.context, id).await["common"],
        read[1]
    );
}

#[tokio::test]
async fn an_uncertain_attempt_is_not_retried_or_inherited_by_the_next_request() {
    let lead = Lead::new(vec![
        DeliveryOutcome::Fail("hmux_timeout", true),
        DeliveryOutcome::Succeed,
    ])
    .await;
    lead.observe(("input_required", Some("first"))).await;
    lead.observe(("input_required", Some("first"))).await;
    assert_eq!(lead.prompts.requests().len(), 1);
    lead.observe(("input_required", Some("second"))).await;
    assert_eq!(
        lead.prompts.requests().len(),
        1,
        "a possible write also holds the next wake for two minutes"
    );
    let aged = sqlx::query(
        "UPDATE workflow_interaction_deliveries
         SET delivery_json=json_set(delivery_json, '$.receipt.wake.updatedAtMs', 1)
         WHERE json_extract(delivery_json, '$.receipt.wake.state')='uncertain'",
    )
    .execute(&lead.db().await)
    .await
    .unwrap();
    assert_eq!(
        aged.rows_affected(),
        1,
        "the uncertain attempt is still recorded"
    );
    lead.retry().await;
    assert_eq!(lead.prompts.requests().len(), 2);
    assert_ne!(
        lead.prompts.requests()[0].handoff,
        lead.prompts.requests()[1].handoff
    );
}

async fn other_child(state: &ServiceState) -> AgentCheckpointBindingAuthorityV1 {
    let other = spawn_registered_child(
        state,
        json!({
            "parent": {"sessionId": PARENT_SESSION, "workspaceId": PARENT_WORKSPACE},
            "agentName": "beta", "idempotencyKey": "beta",
        }),
    )
    .await;
    state
        .store
        .agent_checkpoint_binding_authority(&other.plan.agent_id)
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn an_answer_while_notifications_are_off_retires_the_held_wake() {
    let lead = Lead::new(vec![DRAFT, DeliveryOutcome::Succeed]).await;
    lead.observe(("input_required", Some("first"))).await;
    for notify in ["none", "all"] {
        crate::workflow_tests::child_result_policy_tests::set_policy(
            &lead.state,
            &lead.child,
            notify,
        )
        .await;
        lead.observe(("none", None)).await;
        lead.retry().await;
        assert_eq!(lead.prompts.requests().len(), 1, "{notify}");
    }
    assert_eq!(
        lead.read().await[0]["title"],
        "fix-12 no longer waits for an answer"
    );
}

#[tokio::test]
async fn a_new_session_does_not_reannounce_an_answered_request() {
    for outcome in [
        DeliveryOutcome::Succeed,
        DeliveryOutcome::Fail("hmux_timeout", true),
    ] {
        let lead = Lead::new(vec![outcome, DeliveryOutcome::Succeed]).await;
        lead.observe(("approval_required", Some("first"))).await;
        lead.observe(("none", None)).await;
        let source = lead.prompts.requests()[0].session.clone();
        crate::workflow_tests::inbox_digest_tests::resume_inbox(
            &lead.state,
            &source,
            crate::now_ms().unwrap(),
        )
        .await;
        lead.retry().await;
        assert_eq!(lead.prompts.requests().len(), 1);
    }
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
async fn an_answer_during_a_write_keeps_the_one_written_wake() {
    let mut lead = Lead::new(vec![DeliveryOutcome::Succeed]).await;
    let write = Arc::new(PausedWrite {
        prompts: lead.prompts.clone(),
        started: Default::default(),
        resume: Default::default(),
    });
    lead.state.workflow_prompt_deliverer = write.clone();
    tokio::join!(lead.observe(("input_required", Some("first"))), async {
        write.started.notified().await;
        lead.observe(("none", None)).await;
        write.resume.notify_one();
    });
    lead.retry().await;
    let message = &lead.read().await[0];
    assert_eq!(message["title"], "fix-12 no longer waits for an answer");
    let progress = lead
        .state
        .store
        .orchestration_message_progress(message["id"].as_str().unwrap())
        .await
        .unwrap();
    let wake = progress[0].receipt.wake.as_ref().unwrap();
    assert_eq!(
        wake.state,
        agent_orchestration::contract::DeliveryWakeState::Triggered
    );
    assert!(wake.effect_ref.is_some());
    assert_eq!(lead.prompts.requests().len(), 1);
}

#[tokio::test]
async fn a_failed_request_read_or_settlement_leaves_the_other_child_its_turn() {
    for failure in [
        "UPDATE workflow_interactions SET record_json=json_set(record_json, '$.common.title', 42)
         WHERE json_extract(record_json, '$.common.title')='fix-12 needs approval'",
        "CREATE TRIGGER refuse_settlement BEFORE UPDATE ON workflow_interactions
         WHEN json_extract(NEW.record_json, '$.common.title')='fix-12 no longer waits for an answer'
         BEGIN SELECT RAISE(ABORT, 'cannot settle'); END",
    ] {
        let lead = Lead::new(vec![DeliveryOutcome::Succeed; 2]).await;
        let state = &lead.state;
        let other = other_child(state).await;
        report_child(
            state,
            &other,
            "ready",
            "working",
            ("input_required", Some("question")),
            "0",
        );
        lead.observe(("approval_required", Some("first"))).await;
        let db = lead.db().await;
        sqlx::query(failure).execute(&db).await.unwrap();
        report_child(state, &other, "ready", "working", ("none", None), "0");
        lead.observe(("none", None)).await;
        let answered: Vec<String> = sqlx::query_scalar(
            "SELECT json_extract(record_json, '$.common.title') FROM workflow_interactions
             WHERE json_extract(record_json, '$.common.revision') = 2",
        )
        .fetch_all(&db)
        .await
        .unwrap();
        assert_eq!(answered, ["beta no longer waits for an answer"]);
    }
}

#[tokio::test]
async fn a_silent_host_does_not_hold_up_another_child_or_settle_its_own_request() {
    let mut lead = Lead::new(vec![DRAFT, DeliveryOutcome::Succeed]).await;
    let state = &lead.state;
    lead.observe(("input_required", Some("first"))).await;
    let other = other_child(state).await;
    report_child(
        state,
        &other,
        "ready",
        "working",
        ("approval_required", Some("other")),
        "0",
    );
    lead.delay_host("exec sleep 6");
    let pass = lead.observe(("none", None));
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        crate::workflow_tests::hmux_query::QUERY_TIMEOUT
            .scope(std::time::Duration::from_millis(500), pass),
    )
    .await
    .expect("a silent Host only costs its child's turn");
    let messages = lead.read().await;
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["title"], "fix-12 needs input");
    assert_eq!(messages[1]["title"], "beta needs approval");
    assert_eq!(lead.prompts.requests().len(), 2);
}

#[tokio::test]
async fn a_restart_between_request_and_claim_only_wakes_an_open_request() {
    for answered in [false, true] {
        let mut lead = Lead::new(vec![DeliveryOutcome::Succeed; 2]).await;
        let db = lead.db().await;
        sqlx::query(
            "CREATE TRIGGER refuse_claim BEFORE UPDATE ON workflow_interaction_deliveries
             WHEN json_extract(NEW.delivery_json, '$.receipt.wake.state')='uncertain'
             BEGIN SELECT RAISE(ABORT, 'claim unavailable'); END",
        )
        .execute(&db)
        .await
        .unwrap();
        let question = ("approval_required", Some("first"));
        lead.observe(question).await;
        assert!(lead.prompts.requests().is_empty());
        sqlx::query("DROP TRIGGER refuse_claim")
            .execute(&db)
            .await
            .unwrap();
        for _ in 0..2 {
            lead.restart().await;
            lead.observe(if answered { ("none", None) } else { question })
                .await;
            lead.retry().await;
            assert_eq!(lead.prompts.requests().len(), usize::from(!answered));
        }
        let messages = lead.read().await;
        assert_eq!(messages.len(), 1);
        assert_eq!(
            messages[0]["title"] == "fix-12 no longer waits for an answer",
            answered
        );
    }
}

#[tokio::test]
async fn a_restart_observes_requests_before_retrying_an_old_held_wake() {
    for answered in [true, false] {
        let mut lead = Lead::new(vec![DRAFT, DeliveryOutcome::Succeed]).await;
        let open = ("approval_required", Some("first"));
        lead.observe(open).await;
        if answered {
            report_child(
                &lead.state,
                &lead.host,
                "ready",
                "working",
                ("none", None),
                "0",
            );
        }
        // Crash before settlement. The retry task can run before delivery.
        lead.restart().await;
        lead.retry().await;
        assert_eq!(lead.prompts.requests().len(), 1);
        pass(&lead.state, &mut ChildResultDeliveries::new(&lead.state)).await;
        lead.retry().await;
        assert_eq!(lead.prompts.requests().len(), if answered { 1 } else { 2 });
    }
}

#[tokio::test]
async fn a_question_keeps_its_message_and_wake_while_a_permission_takes_priority() {
    for first in [DRAFT, DeliveryOutcome::Succeed] {
        let lead = Lead::new(vec![first, DRAFT, DeliveryOutcome::Succeed]).await;
        let state = &lead.state;
        let mut chat = ChatConversation {
            binding: move_child_to_chat(state, &lead.child.plan.agent_id).await,
            sequence: 0,
        };
        chat.commit(
            state,
            vec![
                chat.lifecycle("started", AgentTimelineLifecycleStateV1::TurnStarted),
                chat.ask("q", AgentPendingRequestKindV1::Question),
            ],
        )
        .await;
        pass(state, &mut ChildResultDeliveries::new(state)).await;
        let id = lead.message_id(&format!(
            "input_required:{}:q",
            chat.binding.interaction_session_id
        ));
        let db = lead.db().await;
        let get = || {
            sqlx::query_scalar::<_, String>(
                "SELECT record_json FROM workflow_interactions WHERE interaction_id=?",
            )
            .bind(&id)
            .fetch_one(&db)
        };
        let original = get().await.unwrap();
        let wake = || state.store.orchestration_message_progress(&id);
        let before = wake().await.unwrap()[0].receipt.clone();
        chat.commit(
            state,
            vec![chat.ask("p", AgentPendingRequestKindV1::Permission)],
        )
        .await;
        pass(state, &mut ChildResultDeliveries::new(state)).await;
        assert_eq!(get().await.unwrap(), original);
        assert_eq!(wake().await.unwrap()[0].receipt, before);
        chat.commit(state, vec![chat.answer("p")]).await;
        pass(state, &mut ChildResultDeliveries::new(state)).await;
        assert_eq!(get().await.unwrap(), original);
        assert_eq!(wake().await.unwrap()[0].receipt, before);
        lead.retry().await;
        let messages = lead.read().await;
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["title"], "fix-12 needs input");
        assert_eq!(messages[1]["title"], "fix-12 no longer waits for an answer");
        let attempts = lead.prompts.requests();
        if before.wake.unwrap().state == agent_orchestration::contract::DeliveryWakeState::Triggered
        {
            assert_eq!(attempts.len(), 1);
        } else {
            assert_eq!(attempts.len(), 3);
            assert_eq!(attempts[0].handoff, attempts[2].handoff);
        }
    }
}

#[tokio::test]
async fn a_settled_marker_that_is_open_again_regains_its_text_and_wake() {
    let mut lead = Lead::new(vec![DRAFT, DeliveryOutcome::Succeed]).await;
    let question = ("input_required", Some("same"));
    lead.observe(question).await;
    lead.observe(("none", None)).await;
    lead.restart().await;
    lead.observe(question).await;
    lead.observe(question).await;
    lead.retry().await;
    assert_eq!(lead.prompts.requests().len(), 2);
    let messages = lead.read().await;
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["title"], "fix-12 needs input");
    assert!(
        messages[0]["descriptionMarkdown"]
            .as_str()
            .unwrap()
            .contains("is waiting for input")
    );
    assert_eq!(messages[0]["revision"], 3);
}

#[tokio::test]
async fn a_session_move_promotes_the_open_request_behind_a_settled_one() {
    for old in [false, true] {
        let lead = Lead::new(vec![DeliveryOutcome::Succeed; 2]).await;
        lead.observe(("input_required", Some("one"))).await;
        lead.observe(("approval_required", Some("two"))).await;
        assert_eq!(lead.prompts.requests().len(), 1);
        if old {
            let aged=sqlx::query("UPDATE workflow_interaction_events SET event_json=json_set(event_json, '$.recordedAtMs', 1)
                WHERE json_extract(event_json, '$.kind.kind')='interaction_opened'").execute(&lead.db().await).await.unwrap();
            assert_eq!(aged.rows_affected(), 2);
        }
        let now = crate::now_ms().unwrap();
        let source = lead.prompts.requests()[0].session.clone();
        let target =
            crate::workflow_tests::inbox_digest_tests::resume_inbox(&lead.state, &source, now)
                .await;
        let rebound = lead
            .state
            .store
            .queued_orchestration_wakes(
                &[dure_app_sqlite::SESSION_REBOUND_WAKE_REASON],
                i64::MAX,
                now - 86_400_000,
                16,
            )
            .await
            .unwrap();
        assert_eq!(rebound.len(), 1);
        let id = lead.message_id(&format!(
            "approval_required:{}:0:two",
            lead.host.terminal_epoch
        ));
        assert_eq!(rebound[0].interaction_id.as_deref(), Some(id.as_str()));
        crate::interaction_wake::flush_session_wakes(
            &lead.state,
            now + 600,
            &std::collections::BTreeSet::from([
                crate::interaction_wake::SessionWatchKey::of_session(&target),
            ]),
            &mut Default::default(),
        )
        .await;
        assert_eq!(lead.prompts.requests().len(), 2);
        assert_eq!(lead.prompts.requests()[1].session, target);
    }
}

#[tokio::test]
async fn an_answer_while_delivery_is_paused_for_an_away_lead_retires_the_request() {
    let lead = Lead::new(vec![DRAFT, DeliveryOutcome::Succeed]).await;
    let state = &lead.state;
    lead.observe(("input_required", Some("first"))).await;
    let path = state
        .hmux_identity
        .discovery_root
        .join(format!("session-{PARENT_SESSION}.json"));
    fs::write(&path, exited_parent_session().to_string()).unwrap();
    let mut deliveries = ChildResultDeliveries::new(state);
    pass(state, &mut deliveries).await;
    report_child(state, &lead.host, "ready", "working", ("none", None), "0");
    pass(state, &mut deliveries).await;
    fs::remove_file(path).unwrap();
    lead.retry().await;
    assert_eq!(lead.prompts.requests().len(), 1);
    assert_eq!(
        lead.read().await[0]["title"],
        "fix-12 no longer waits for an answer"
    );
}

#[tokio::test]
async fn the_first_pass_reads_requests_once_for_many_runs() {
    let (_root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 6], Vec::new()).await;
    let _lead = BusyLead::start(&state, &["alpha", "beta", "gamma", "delta", "epsilon"]).await;
    let reads = &child_result_delivery::REQUEST_READS;
    reads
        .scope(Default::default(), async {
            let mut deliveries = ChildResultDeliveries::new(&state);
            pass(&state, &mut deliveries).await;
            assert_eq!(reads.with(std::cell::Cell::get), 1);
        })
        .await;
}

#[tokio::test]
async fn a_finished_turn_has_the_full_host_query_budget() {
    let mut lead = Lead::new(vec![DeliveryOutcome::Succeed]).await;
    lead.delay_host("sleep 0.3");
    report_child(
        &lead.state,
        &lead.host,
        "ready",
        "waiting",
        ("none", None),
        "1",
    );
    child_result_delivery::with_settlement_timeout(
        std::time::Duration::from_millis(100),
        pass(&lead.state, &mut ChildResultDeliveries::new(&lead.state)),
    )
    .await;
    assert_eq!(lead.prompts.requests().len(), 1);
}

async fn reopen_after_read(restart: bool) {
    let mut lead = Lead::new(vec![DeliveryOutcome::Succeed; 2]).await;
    let mut deliveries = ChildResultDeliveries::new(&lead.state);
    let question = ("input_required", Some("same"));
    for attention in [question, ("none", None)] {
        report_child(&lead.state, &lead.host, "ready", "working", attention, "0");
        pass(&lead.state, &mut deliveries).await;
    }
    let original = lead.read().await.remove(0);
    assert_eq!(original["title"], "fix-12 no longer waits for an answer");
    if restart {
        lead.restart().await;
        deliveries = ChildResultDeliveries::new(&lead.state);
    }
    report_child(&lead.state, &lead.host, "ready", "working", question, "0");
    pass(&lead.state, &mut deliveries).await;
    assert_eq!(lead.prompts.requests().len(), 2);
    pass(&lead.state, &mut deliveries).await;
    lead.restart().await;
    lead.observe(question).await;
    let messages = lead.read().await;
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0], original);
    assert_ne!(messages[1]["id"], original["id"]);
    assert_eq!(messages[1]["title"], "fix-12 needs input");
    lead.observe(question).await;
    assert_eq!(lead.prompts.requests().len(), 2);
}

#[tokio::test]
async fn a_read_settlement_does_not_hide_the_same_request_in_the_same_backend() {
    reopen_after_read(false).await;
}

#[tokio::test]
async fn a_read_settlement_does_not_hide_the_same_request_after_restart() {
    reopen_after_read(true).await;
}

#[tokio::test]
async fn reporting_a_lost_client_preserves_the_next_turns_open_question() {
    use dure_app::CodexCloudContactLostV1;
    let lead = Lead::new(vec![DRAFT, DeliveryOutcome::Succeed]).await;
    let state = &lead.state;
    let mut chat = ChatConversation {
        binding: move_child_to_chat(state, &lead.child.plan.agent_id).await,
        sequence: 0,
    };
    chat.commit(
        state,
        vec![
            chat.lifecycle("started", AgentTimelineLifecycleStateV1::TurnStarted),
            chat.ask("q", AgentPendingRequestKindV1::Question),
        ],
    )
    .await;
    pass(state, &mut ChildResultDeliveries::new(state)).await;
    chat.commit(
        state,
        vec![
            chat.session_ended("lost", json!(CodexCloudContactLostV1::new("ended", true))),
            chat.lifecycle("ready", AgentTimelineLifecycleStateV1::SessionReady),
            chat.row(
                "dispatch",
                AgentTimelineItemBodyV1::QueuedInput {
                    state: AgentQueuedTurnStateV1::Dispatched,
                },
            ),
            chat.lifecycle("next", AgentTimelineLifecycleStateV1::TurnStarted),
        ],
    )
    .await;
    pass(state, &mut ChildResultDeliveries::new(state)).await;
    let messages = lead.read().await;
    assert_eq!(messages.len(), 2);
    assert_eq!(
        messages[1]["title"],
        "Dure lost contact with fix-12 on Codex Cloud"
    );
    assert_eq!(messages[0]["title"], "fix-12 needs input");
    assert_eq!(messages[0]["revision"], 1);
}

async fn pause_lead(lead: &Lead) -> ChildResultDeliveries {
    let state = &lead.state;
    let path = state
        .hmux_identity
        .discovery_root
        .join(format!("session-{PARENT_SESSION}.json"));
    fs::write(path, exited_parent_session().to_string()).unwrap();
    let mut deliveries = ChildResultDeliveries::new(state);
    pass(state, &mut deliveries).await;
    deliveries
}

#[tokio::test]
async fn a_paused_child_keeps_one_inspection_until_changed_and_stops_after_settlement() {
    let mut lead = Lead::new(vec![DRAFT]).await;
    lead.observe(("input_required", Some("first"))).await;
    let log = lead.root.path().join("queries");
    lead.delay_host(&format!("echo query >> '{}'", log.display()));
    let state = &lead.state;
    let mut deliveries = pause_lead(&lead).await;
    let mut hosts = HostPass::default();
    for _ in 0..3 {
        host_pass_reads_child(state, &mut hosts, &lead.host, true).await;
        pass(state, &mut deliveries).await;
    }
    assert_eq!(fs::read_to_string(&log).unwrap().lines().count(), 1);
    report_child(state, &lead.host, "ready", "working", ("none", None), "0");
    host_pass_reads_child(state, &mut hosts, &lead.host, true).await;
    pass(state, &mut deliveries).await;
    for _ in 0..3 {
        host_pass_reads_child(state, &mut hosts, &lead.host, false).await;
        pass(state, &mut deliveries).await;
    }
    assert_eq!(fs::read_to_string(&log).unwrap().lines().count(), 2);
    assert_eq!(
        lead.read().await[0]["title"],
        "fix-12 no longer waits for an answer"
    );
}

#[tokio::test]
async fn a_paused_child_backs_off_after_its_host_fails() {
    let mut lead = Lead::new(vec![DRAFT]).await;
    lead.observe(("input_required", Some("first"))).await;
    let mut deliveries = pause_lead(&lead).await;
    let log = lead.root.path().join("queries");
    lead.delay_host(&format!("echo query >> '{}'; exit 3", log.display()));
    for _ in 0..3 {
        pass(&lead.state, &mut deliveries).await;
    }
    assert_eq!(fs::read_to_string(&log).unwrap().lines().count(), 1);
}

#[tokio::test]
async fn a_removal_waiting_for_a_stop_leaves_the_request_open() {
    let lead = Lead::new(vec![DRAFT]).await;
    lead.observe(("input_required", Some("first"))).await;
    let agent = &lead.child.plan.agent_id;
    crate::workflow_tests::agent_stake_tests::remove(&lead.state, agent).await;
    assert!(matches!(
        child_runtime(&lead.state, agent).await.unwrap(),
        ChildRuntime::Changing
    ));
    pass(&lead.state, &mut ChildResultDeliveries::new(&lead.state)).await;
    assert_eq!(lead.read().await[0]["title"], "fix-12 needs input");
}

#[tokio::test]
async fn removing_a_child_retires_its_open_request() {
    let lead = Lead::new(vec![DRAFT]).await;
    lead.observe(("input_required", Some("first"))).await;
    let agent = &lead.child.plan.agent_id;
    sqlx::query("DELETE FROM agent_runtime_selections WHERE agent_id = ?1")
        .bind(agent.as_str())
        .execute(&lead.db().await)
        .await
        .unwrap();
    assert!(matches!(
        child_runtime(&lead.state, agent).await.unwrap(),
        ChildRuntime::Gone
    ));
    pass(&lead.state, &mut ChildResultDeliveries::new(&lead.state)).await;
    assert_eq!(
        lead.read().await[0]["title"],
        "fix-12 no longer waits for an answer"
    );
}

#[tokio::test]
async fn a_failed_request_read_on_exit_is_retried_next_pass() {
    let lead = Lead::new(vec![DRAFT, DeliveryOutcome::Succeed]).await;
    lead.observe(("input_required", Some("first"))).await;
    let state = &lead.state;
    let mut deliveries = ChildResultDeliveries::new(state);
    report_child(state, &lead.host, "exited", "waiting", ("none", None), "0");
    child_result_delivery::FAIL_REQUEST_READ
        .scope((), pass(state, &mut deliveries))
        .await;
    assert_eq!(lead.prompts.requests().len(), 2);
    pass(state, &mut deliveries).await;
    let messages = lead.read().await;
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["title"], "fix-12 no longer waits for an answer");
    assert_eq!(messages[1]["title"], "fix-12 exited");
}

#[tokio::test]
async fn a_new_turn_after_a_session_move_wakes_despite_a_settled_request() {
    let (_root, state, _, prompts) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 2],
    )
    .await;
    prepare_exact_session_run(&state).await;
    let coordinator = manage_coordinator(&state).await;
    let (child, _repository) = spawn_child_linked_to(
        &state,
        json!({ "parentAgent": { "agentId": coordinator.as_str() } }),
    )
    .await;
    let host = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    let mut deliveries = ChildResultDeliveries::new(&state);
    for attention in [("input_required", Some("q")), ("none", None)] {
        report_child(&state, &host, "ready", "working", attention, "0");
        pass(&state, &mut deliveries).await;
    }
    let source = prompts.requests()[0].session.clone();
    let target = crate::workflow_tests::inbox_digest_tests::resume_inbox(
        &state,
        &source,
        crate::now_ms().unwrap(),
    )
    .await;
    report_child(&state, &host, "ready", "waiting", ("none", None), "1");
    pass(&state, &mut deliveries).await;
    assert_eq!(prompts.requests().len(), 2);
    assert_eq!(prompts.requests()[1].session, target);
}

#[tokio::test(start_paused = true)]
async fn retry_waits_at_most_one_minute_for_the_first_delivery_pass() {
    let links = crate::run_links::RunLinks::default();
    assert!(links.awaiting_first_delivery_pass());
    tokio::time::advance(std::time::Duration::from_secs(59)).await;
    assert!(links.awaiting_first_delivery_pass());
    tokio::time::advance(std::time::Duration::from_secs(1)).await;
    assert!(!links.awaiting_first_delivery_pass());
}

#[tokio::test]
async fn each_read_settlement_of_one_marker_allows_one_more_message() {
    let lead = Lead::new(vec![DeliveryOutcome::Succeed; 3]).await;
    for n in 1..=3 {
        lead.observe(("approval_required", Some("same"))).await;
        lead.observe(("none", None)).await;
        let messages = lead.read().await;
        assert_eq!(messages.len(), n);
        assert_eq!(lead.prompts.requests().len(), n);
        assert!(
            messages
                .iter()
                .all(|m| m["title"] == "fix-12 no longer waits for an answer")
        );
    }
}
