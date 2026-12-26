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
async fn unread_requests_follow_each_child_across_restarts() {
    let lead = Lead::new(vec![DeliveryOutcome::Succeed; 6]).await;
    let state = &lead.state;
    let other = spawn_registered_child(
        state,
        json!({
            "parent": {"sessionId": PARENT_SESSION, "workspaceId": PARENT_WORKSPACE},
            "agentName": "beta", "idempotencyKey": "beta",
        }),
    )
    .await;
    let host = state
        .store
        .agent_checkpoint_binding_authority(&other.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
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
            "fix-12 request answered"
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
        let lead = Lead::new(vec![DeliveryOutcome::Succeed]).await;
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
            .filter(|m| m["title"] == "fix-12 request answered")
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
            assert_eq!(message["title"], "fix-12 request answered");
            let body = message["descriptionMarkdown"].as_str().unwrap();
            assert!(!body.contains("waiting"));
        }
    }
}

#[tokio::test]
async fn a_triggered_unread_request_covers_replacements_even_after_the_usual_window() {
    let lead = Lead::new(vec![DeliveryOutcome::Succeed; 2]).await;
    lead.observe(("approval_required", Some("first"))).await;
    let aged = sqlx::query(
        "UPDATE workflow_interaction_deliveries
         SET delivery_json=json_set(delivery_json, '$.receipt.wake.updatedAtMs', 1)
         WHERE json_extract(delivery_json, '$.receipt.wake.state')='triggered'",
    )
    .execute(&lead.db().await)
    .await
    .unwrap();
    assert_eq!(aged.rows_affected(), 1);
    lead.observe(("approval_required", Some("second"))).await;
    lead.retry().await;
    assert_eq!(lead.prompts.requests().len(), 1);
    let read = lead.read().await;
    assert_eq!(read[0]["title"], "fix-12 request answered");
    assert_eq!(read[1]["title"], "fix-12 needs approval");
    lead.observe(("input_required", Some("third"))).await;
    assert_eq!(
        lead.prompts.requests().len(),
        2,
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
    assert_eq!(lead.prompts.requests().len(), 2);
}
