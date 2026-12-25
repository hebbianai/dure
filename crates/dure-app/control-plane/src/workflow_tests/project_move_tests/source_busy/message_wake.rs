//! A Message wakes an Agent that rests in its terminal (#3928): the sender
//! asks once, and is told at once when the Agent sleeps on.
use super::*;
use crate::agent_inbox::{AgentInbox, Hearing, InboxMessage, InboxMessageIds};
use crate::child_result_delivery::ChildParent;
use crate::phone_hub::personal_route::{AgentTurns, Runtimes, TurnReader as _};
use agent_runtime_transition_apply::deferred::{WakeBodyV1, WakeMessageV1, wake};

/// An Agent with an inbox on its Session, hibernated there, whose next start
/// the fake Host shows ready.
async fn rested(provider: &'static str) -> Rested {
    let (root, destination, mut state, launcher) =
        setup_provider(vec![LaunchOutcome::Succeed], provider).await;
    make_fixture_mutation_authority(&mut state);
    let deliverer = FakePromptDeliverer::new(vec![DeliveryOutcome::Succeed; 4]);
    state.workflow_prompt_deliverer = Arc::new(deliverer);
    write_restart_inspection(&mut state, provider, json!({}), false, None);
    let mut run = existing_session_run_body();
    run["session"]["providerId"] = json!(provider);
    invoke_orchestration(&state, "rested-inbox", "run.create", run).await;
    let agent = AgentIdV1::new("coordinator-1").unwrap();
    let source = state.store.agent_runtime_selection(&agent).await;
    let source = source.unwrap().unwrap();
    let authority = state.store.agent_checkpoint_binding_authority(&agent).await;
    let operation_id = OperationIdV1::new("rest-once").unwrap();
    let intent = AgentRuntimeTransitionIntentV1 {
        schema_version: 1,
        operation_id: operation_id.clone(),
        idempotency_key: "rest-once-key".into(),
        target_execution_profile: source.execution_profile.clone(),
        source,
        source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
            authority: authority.unwrap().unwrap(),
        },
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(CONVERSATION)
            .unwrap(),
        target_interaction_profile: AgentInteractionProfileV1::NativeCli,
        target_launch_selection: None,
        workspace_move: None,
        requested_at_ms: 20,
        pending_scheduled_prompts: None,
        continues_turn_stopped_by: None,
        target_provider_id: None,
    };
    let admitted = state.store.admit_deferred_agent_runtime_transition(&intent);
    let admitted = admitted.await.unwrap();
    let asleep = state
        .store
        .advance_agent_runtime_transition(&dure_app::AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: operation_id.clone(),
            expected_journal_revision: 1,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: 21,
        })
        .await
        .unwrap();
    assert!(asleep.is_dormant(), "{admitted:?}");
    write_restart_inspection(&mut state, provider, json!({}), false, Some(&operation_id));
    Rested {
        _roots: (root, destination),
        state,
        launcher,
        agent,
        asleep,
    }
}

struct Rested {
    _roots: (TempDir, TempDir),
    state: ServiceState,
    launcher: FakeLauncher,
    agent: AgentIdV1,
    asleep: AgentRuntimeTransitionRecordV1,
}

impl Rested {
    fn body(&self, text: &str) -> WakeBodyV1 {
        WakeBodyV1 {
            schema_version: 1,
            agent_id: self.agent.clone(),
            operation_id: self.asleep.intent.operation_id.clone(),
            expected_journal_revision: self.asleep.journal_revision,
            expected_provider_conversation_ref: None,
            message: Some(WakeMessageV1::Given {
                title: "[dure send · from lead]".into(),
                text: text.into(),
            }),
        }
    }

    async fn journal(&self) -> AgentRuntimeTransitionRecordV1 {
        let operation = &self.asleep.intent.operation_id;
        let journal = self.state.store.agent_runtime_transition(operation);
        journal.await.unwrap().unwrap()
    }

    fn recipient(&self) -> ChildParent {
        ChildParent::Agent {
            agent_id: self.agent.clone(),
            session: None,
        }
    }

    /// Every Message the Agent's inbox holds.
    async fn inbox(&self) -> Vec<String> {
        let options = sqlx::sqlite::SqliteConnectOptions::new()
            .filename(self._roots.0.path().join("domain.sqlite"));
        let db = sqlx::SqlitePool::connect_with(options).await.unwrap();
        sqlx::query_scalar("SELECT record_json FROM workflow_interactions")
            .fetch_all(&db)
            .await
            .unwrap()
    }

    /// How many of those Messages carry `text`.
    async fn holds(&self, text: &str) -> usize {
        let inbox = self.inbox().await;
        inbox.iter().filter(|record| record.contains(text)).count()
    }

    /// Nothing started it and nothing is on its way to it.
    async fn assert_sleeps_on(&self) {
        assert_eq!(self.journal().await, self.asleep);
        assert!(self.launcher.requests().is_empty(), "nothing starts it");
        assert!(self.inbox().await.is_empty());
    }
}

/// Its login's usage window is full until `resets_at_ms`.
fn fill_window(rested: &Rested, resets_at_ms: i64) {
    let AgentExecutionProfileV1::CredentialReference { reference_id, .. } =
        &rested.asleep.intent.target_execution_profile
    else {
        panic!("the fixture runs on an account of its own");
    };
    super::super::super::runtime_transition_hmux_tests::native_account_recovery_tests::record_full_window_for(
        &rested.state,
        Some(reference_id.as_str()),
        resets_at_ms,
    );
}

/// Two senders at once: one start, and the Agent has both Messages, each
/// once, also when a sender that lost its answer asks again.
#[tokio::test]
async fn two_messages_at_once_start_a_resting_agent_once_and_both_arrive() {
    let rested = rested("codex").await;
    let (first, second) = (rested.body("the first"), rested.body("the second"));
    let (one, other) = tokio::join!(
        wake(&rested.state, "sender-1", first.clone()),
        wake(&rested.state, "sender-2", second),
    );
    for answered in [one.unwrap(), other.unwrap()] {
        let answered = serde_json::to_value(answered).unwrap();
        assert_eq!(answered["state"], "stable", "{answered}");
    }
    wake(&rested.state, "sender-1", first).await.unwrap();

    assert_eq!(rested.launcher.requests().len(), 1, "one start");
    assert_eq!(rested.holds("the first").await, 1);
    assert_eq!(rested.holds("the second").await, 1);
    assert_eq!(last_start(&rested.state, &rested.agent).await.0, "message");
}

/// A sender is told at once why its Message can't wake the Agent, and until
/// when; nothing of the Message is kept.
#[tokio::test]
async fn a_sender_is_told_at_once_what_keeps_an_agent_asleep() {
    let rested = rested("codex").await;
    let resets_at_ms = (now_ms().unwrap() / 1000 + 60 * 60) * 1000;
    fill_window(&rested, resets_at_ms);
    let refused = wake(&rested.state, "sender", rested.body("too soon")).await;
    let refused = refused.unwrap_err();
    assert_eq!(refused.code, "agent_runtime_wake_at_limit");
    assert_eq!(
        refused.details,
        Some(json!({ "limitResetsAtMs": resets_at_ms }))
    );
    rested.assert_sleeps_on().await;

    // One the backend keeps waits at the limit too, and wakes it after.
    let recipient = rested.recipient();
    assert!(AgentInbox::waking(&rested.state, &recipient).await.is_err());
    rested.assert_sleeps_on().await;
    fill_window(&rested, (now_ms().unwrap() / 1000 - 60) * 1000);
    assert!(
        AgentInbox::waking(&rested.state, &recipient)
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(rested.launcher.requests().len(), 1);
}

/// A sender that follows its Message asks for the start alone: a second one
/// finds the Agent that the first woke.
#[tokio::test]
async fn a_followed_message_wakes_a_resting_agent_for_its_sender() {
    let rested = rested("codex").await;
    let mut body = rested.body("");
    body.message = Some(WakeMessageV1::Follows);
    for sender in ["sender-1", "sender-2"] {
        let answered = wake(&rested.state, sender, body.clone()).await.unwrap();
        let answered = serde_json::to_value(answered).unwrap();
        assert_eq!(answered["state"], "stable", "{answered}");
    }
    assert_eq!(rested.launcher.requests().len(), 1);
    assert!(rested.inbox().await.is_empty(), "the sender opens its own");
}

/// The backend bounds a Message itself, before it starts anything for it.
#[tokio::test]
async fn a_message_out_of_bounds_wakes_nothing() {
    use agent_orchestration::domain::{MAX_MARKDOWN_BYTES, MAX_TITLE_BYTES};
    let rested = rested("codex").await;
    for (title, text) in [
        ("a title".to_owned(), "x".repeat(MAX_MARKDOWN_BYTES)),
        ("x".repeat(MAX_TITLE_BYTES + 1), "hello".to_owned()),
        (" ".to_owned(), "hello".to_owned()),
        ("a title".to_owned(), "\n".to_owned()),
    ] {
        let mut body = rested.body("");
        body.message = Some(WakeMessageV1::Given { title, text });
        let refused = wake(&rested.state, "sender", body).await.unwrap_err();
        assert_eq!(refused.code, "agent_runtime_wake_request_invalid");
    }
    rested.assert_sleeps_on().await;
}

/// A start that fails is the sender's answer, not silence.
#[tokio::test]
async fn a_sender_is_told_when_the_start_fails() {
    let rested = rested("codex").await;
    *rested.launcher.outcomes.lock().unwrap() =
        [LaunchOutcome::Reject("fixture_start_failed")].into();
    let refused = wake(&rested.state, "sender", rested.body("hello?")).await;
    assert!(refused.is_err(), "{refused:?}");
    assert!(rested.inbox().await.is_empty());
}

/// An Agent that a person or an agent ended stays ended, whoever sends
/// (#3249): only a rest is woken.
#[tokio::test]
async fn no_message_wakes_an_agent_that_was_ended() {
    let rested = rested("codex").await;
    let stopped = agent_runtime_close_apply::apply(
        &rested.state,
        "end-resting-agent",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id: rested.agent.clone(),
        },
    )
    .await;
    assert!(stopped.is_ok(), "{stopped:?}");

    let refused = wake(&rested.state, "sender", rested.body("wake up")).await;
    assert!(refused.is_err(), "{refused:?}");
    let recipient = rested.recipient();
    let inbox = AgentInbox::waking(&rested.state, &recipient).await;
    assert!(!matches!(inbox, Ok(Some(_))), "it takes no Message");
    let asleep = Runtimes.read(&rested.state, &rested.agent).await;
    assert_ne!(asleep, AgentTurns::Asleep);
    assert!(rested.launcher.requests().is_empty(), "nothing starts it");
}

/// What the backend keeps for an Agent, such as a child's result or a
/// message from another computer, wakes it and is in its inbox at once. A
/// sender that only looks wakes nothing.
#[tokio::test]
async fn a_kept_message_wakes_a_resting_agent_and_is_given_to_it() {
    let rested = rested("codex").await;
    let recipient = rested.recipient();
    assert!(AgentInbox::of(&rested.state, &recipient).await.is_err());
    rested.assert_sleeps_on().await;

    for _ in 0..2 {
        let inbox = AgentInbox::waking(&rested.state, &recipient).await;
        let message = InboxMessage {
            ids: InboxMessageIds {
                interaction_id: "message.kept-1".into(),
                input_id: "kept-1".into(),
            },
            title: "A child finished".into(),
            markdown: "the child's result".into(),
            from: None,
            hearing: Hearing::NextStep,
            chat_notice: None,
        };
        let inbox = inbox.unwrap().expect("the Agent it woke has an inbox");
        inbox.deliver(&rested.state, message).await.unwrap();
    }
    assert_eq!(rested.launcher.requests().len(), 1);
    assert_eq!(rested.holds("the child's result").await, 1);
}

/// What the person writes in Work, from any app or phone however old, only
/// asks the backend to post it. That wakes the Agent and reaches it.
#[tokio::test]
async fn a_message_written_in_work_wakes_a_resting_agent() {
    use super::super::super::team_personal_tests::{add, client, command, notes, switch};
    use crate::phone_hub::personal_route::{Route, pass};

    let rested = rested("codex").await;
    let state = &rested.state;
    state.phone_hub.host(std::sync::Weak::new()).await.unwrap();
    switch(state, true).await;
    let notes = notes(state).await;
    let principal = add(state, rested.agent.as_str(), &notes).await;
    let post = dure_team::host::Command::Post {
        conversation: notes,
        thread: None,
        body: "are you there?".to_owned(),
        mentions: vec![principal],
        attachments: Vec::new(),
        client_id: client("work-1"),
        ask: None,
        answers: None,
        signed: None,
    };
    command(state, None, &post).await.unwrap();
    assert_eq!(
        Runtimes.read(state, &rested.agent).await,
        AgentTurns::Asleep
    );

    let opened = crate::phone_hub::personal_ops::opened_at_home(state).await;
    let mut route = Route::default();
    for _ in 0..2 {
        pass(state, &opened, &mut route, &Runtimes).await.unwrap();
    }
    assert_eq!(rested.launcher.requests().len(), 1);
    assert_eq!(rested.holds("are you there?").await, 1);
}
