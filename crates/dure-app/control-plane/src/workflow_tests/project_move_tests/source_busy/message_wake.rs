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
    rested_with(provider, true).await
}

/// [`rested`], whose Session had an inbox or not.
async fn rested_with(provider: &'static str, inbox: bool) -> Rested {
    let (root, destination, mut state, launcher) =
        setup_provider(vec![LaunchOutcome::Succeed], provider).await;
    make_fixture_mutation_authority(&mut state);
    let deliverer = FakePromptDeliverer::new(vec![DeliveryOutcome::Succeed; 4]);
    state.workflow_prompt_deliverer = Arc::new(deliverer);
    write_restart_inspection(&mut state, provider, json!({}), false, None);
    let mut run = existing_session_run_body();
    run["session"]["providerId"] = json!(provider);
    if inbox {
        invoke_orchestration(&state, "rested-inbox", "run.create", run).await;
    }
    let agent = AgentIdV1::new("coordinator-1").unwrap();
    let asleep = put_to_rest(&state, &agent, "rest-once").await;
    let operation_id = asleep.intent.operation_id.clone();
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

    /// Hands on a Message that the backend keeps for the Agent.
    async fn keep(&self, id: &str, text: &str) -> Result<(), BackendDispatchError> {
        let inbox = AgentInbox::waking(&self.state, &self.recipient()).await?;
        let message = InboxMessage {
            ids: InboxMessageIds {
                interaction_id: format!("message.{id}"),
                input_id: id.into(),
            },
            title: "A child finished".into(),
            markdown: text.into(),
            from: None,
            hearing: Hearing::NextStep,
            chat_notice: None,
        };
        let inbox = inbox.expect("an Agent that rests takes a Message");
        inbox.deliver(&self.state, message).await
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
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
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
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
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
    rested.keep("kept-1", "after the reset").await.unwrap();
    assert_eq!(rested.launcher.requests().len(), 1);
    assert_eq!(rested.holds("after the reset").await, 1);
}

/// A sender that follows its Message asks for the start alone: a second one
/// finds the Agent that the first woke.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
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

/// One without an inbox has nowhere to open a followed Message, so its sender
/// is told before anything starts. What the backend keeps sees that too.
#[tokio::test]
async fn a_followed_message_starts_no_agent_without_an_inbox() {
    let rested = rested_with("codex", false).await;
    let mut body = rested.body("");
    body.message = Some(WakeMessageV1::Follows);
    let refused = wake(&rested.state, "sender", body).await.unwrap_err();
    assert_eq!(refused.code, "agent_runtime_wake_without_inbox");
    let looked = AgentInbox::waking(&rested.state, &rested.recipient()).await;
    let Ok(Some(AgentInbox::Resting(resting))) = looked else {
        panic!("it rests");
    };
    assert!(!resting.has_inbox);
    rested.assert_sleeps_on().await;
}

/// A Message is typed again until the terminal takes it, for up to 20 seconds.
/// A Stop asked for meanwhile doesn't wait for that: it goes first, and the
/// sender is told that its Message wasn't given.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_stop_does_not_wait_for_a_message_that_is_typed_again() {
    let mut rested = rested_with("codex", false).await;
    let refusing = FakePromptDeliverer::new(vec![DeliveryOutcome::Fail("not_ready", false); 40]);
    rested.state.workflow_prompt_deliverer = Arc::new(refusing.clone());
    let body = rested.body("hello?");
    let sending = async {
        let started = std::time::Instant::now();
        let answer = wake(&rested.state, "sender", body).await;
        (answer, started.elapsed())
    };
    let stopping = async {
        while refusing.requests().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let asked = std::time::Instant::now();
        let stop = agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id: rested.agent.clone(),
        };
        let stopped = agent_runtime_close_apply::apply(&rested.state, "stop-it", stop).await;
        (stopped, asked.elapsed())
    };
    let ((answer, sent_in), (stopped, stopped_in)) = tokio::join!(sending, stopping);
    let limit = std::time::Duration::from_secs(10);
    assert!(stopped_in < limit, "{stopped_in:?}: {stopped:?}");
    assert!(sent_in < limit, "{sent_in:?}");
    assert!(answer.is_err(), "{answer:?}");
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
/// sender that only looks wakes nothing, whichever way it looks.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_kept_message_wakes_a_resting_agent_and_is_given_to_it() {
    let rested = rested("codex").await;
    let recipient = rested.recipient();
    assert!(AgentInbox::of(&rested.state, &recipient).await.is_err());
    let looked = AgentInbox::waking(&rested.state, &recipient).await;
    let Ok(Some(AgentInbox::Resting(resting))) = looked else {
        panic!("it rests");
    };
    assert!(resting.has_inbox);
    rested.assert_sleeps_on().await;

    for _ in 0..2 {
        rested.keep("kept-1", "the child's result").await.unwrap();
    }
    assert_eq!(rested.launcher.requests().len(), 1);
    assert_eq!(rested.holds("the child's result").await, 1);
}

/// An Antigravity agent is woken like any other; whether its new process takes
/// the Message yet is the Host's to say. Nothing wakes a Cursor agent.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_kept_message_wakes_an_antigravity_agent_and_no_cursor_agent() {
    let rested_agy = rested("antigravity").await;
    let refused = rested_agy
        .keep("kept-1", "the child's result")
        .await
        .unwrap_err();
    assert_eq!(refused.code, "agent_inbox_unavailable");
    rested_agy.assert_sleeps_on().await;

    // The sender keeps the same message until the recipient can wake.
    let account = rested_agy._roots.0.path().join("accounts/antigravity-move");
    let [_, login] = dure_app::ANTIGRAVITY_ACCOUNT_INVOCATION_V1.login_directories(&account);
    let cache = login.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(
        cache.join("onboarding.json"),
        r#"{"onboardingComplete":true}"#,
    )
    .unwrap();
    rested_agy
        .keep("kept-1", "the child's result")
        .await
        .unwrap();
    assert_eq!(rested_agy.launcher.requests().len(), 1);
    assert_eq!(rested_agy.holds("the child's result").await, 1);

    let rested_cursor = rested("cursor").await;
    let refused = wake(&rested_cursor.state, "sender", rested_cursor.body("hello?")).await;
    assert_eq!(
        refused.unwrap_err().code,
        "agent_runtime_wake_not_by_message"
    );
    rested_cursor.assert_sleeps_on().await;
}

/// A child's result waits while its lead rests at a usage limit, and wakes the
/// lead once the limit resets, without a restart of the backend.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_childs_result_wakes_its_resting_lead_after_the_limit_resets() {
    use super::super::super::child_result_delivery_tests::{report_child, spawn_child_linked_to};
    use crate::child_result_delivery::{ChildResultDeliveries, tick};

    let rested = rested("codex").await;
    let state = &rested.state;
    *rested.launcher.outcomes.lock().unwrap() =
        [LaunchOutcome::Succeed, LaunchOutcome::Succeed].into();
    let lead = json!({ "parentAgent": { "agentId": rested.agent.as_str() } });
    let (child, _repository) = spawn_child_linked_to(state, lead).await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    report_child(state, &authority, "ready", "waiting", ("none", None), "1");
    // Sooner than a paused child is looked at again anyway.
    fill_window(&rested, (now_ms().unwrap() / 1000 + 10 * 60) * 1000);

    let mut deliveries = ChildResultDeliveries::new(state);
    tick(state, &mut deliveries).await.unwrap();
    assert_eq!(rested.launcher.requests().len(), 1, "only the child ran");
    assert_eq!(rested.journal().await, rested.asleep);

    fill_window(&rested, (now_ms().unwrap() / 1000 - 60) * 1000);
    // Until the reset the waiting child is not looked at, also with a reading
    // that would let its lead start.
    deliveries.minutes_later(8);
    tick(state, &mut deliveries).await.unwrap();
    assert_eq!(rested.launcher.requests().len(), 1, "before the reset");
    deliveries.minutes_later(2);
    for _ in 0..2 {
        tick(state, &mut deliveries).await.unwrap();
    }
    assert_eq!(rested.launcher.requests().len(), 2, "one start of the lead");
    assert_eq!(rested.holds("fix-12 finished a turn").await, 1);
}

/// What the person writes in Work, from any app or phone however old, only
/// asks the backend to post it. That wakes the Agent and reaches it.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_message_written_in_work_wakes_a_resting_agent() {
    use crate::phone_hub::personal_route::{Route, pass};
    let (rested, _) = resting_with_message().await;
    let state = &rested.state;
    let opened = crate::phone_hub::personal_ops::opened_at_home(state).await;
    let mut route = Route::default();
    for _ in 0..2 {
        pass(state, &opened, &mut route, &Runtimes).await.unwrap();
    }
    assert_eq!(rested.launcher.requests().len(), 1);
    assert_eq!(rested.holds("are you there?").await, 1);
}

/// Its backend says that it rests and since when, on its own and in one list
/// of all, until something wakes it (#3928).
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_resting_agent_reads_as_resting_since_it_stopped_until_it_wakes() {
    let rested = rested("codex").await;
    let state = &rested.state;
    let list = async || {
        let body = json!({"schemaVersion": 1});
        crate::agent_runtime_resting::list(state, &body)
            .await
            .unwrap()
    };
    let inspected = async || {
        let body = agent_runtime_transition_apply::AgentRuntimeInspectBodyV1 {
            schema_version: 1,
            agent_id: rested.agent.clone(),
        };
        let projection = agent_runtime_transition_apply::inspect_projection(state, body);
        serde_json::to_value(projection.await.unwrap()).unwrap()
    };
    let AgentRuntimeBindingAuthorityV1::NativeCli { authority } =
        &rested.asleep.intent.source_authority
    else {
        panic!("the fixture runs in a terminal");
    };
    let listed = list().await;
    let agent = &listed["agents"][0];
    assert_eq!(listed["agents"].as_array().unwrap().len(), 1, "{listed}");
    assert_eq!(agent["agentId"], rested.agent.as_str());
    assert_eq!(agent["restingSinceMs"], 21);
    assert_eq!(
        agent["session"],
        json!({
            "sessionId": authority.binding.session_id,
            "workspaceId": authority.runtime_workspace_id,
        })
    );
    assert_eq!(inspected().await["restingSinceMs"], 21);
    // The phone's rows say it from the same reading.
    let rows = async || crate::phone_hub::recovery::resting_sessions(&state.store).await;
    let (session_id, workspace_id) = (
        &authority.binding.session_id,
        &authority.runtime_workspace_id,
    );
    let session = dure_phone_hub::seats::SessionKey {
        session_id: session_id.clone(),
        workspace_id: workspace_id.clone(),
    };
    let rest = dure_phone_hub::watched_rows::Rest {
        since_ms: 21,
        after_failure: false,
        at_limit: false,
    };
    assert_eq!(rows().await, [(session, rest)].into());
    // With no screen, the hub finds whose Session it is.
    let owner = crate::agent_runtime_session_lookup::session_agent(state, session_id, workspace_id);
    assert_eq!(owner.await.as_ref(), Some(&rested.agent));
    // Nothing runs there, so a listing names no Agent for it (#4264).
    let asked = json!({"schemaVersion": 1, "sessionIds": [session_id]});
    let listed = crate::agent_runtime_session_lookup::list(state, &asked).await;
    assert_eq!(listed.unwrap()["sessions"][0]["agents"], json!([]));

    wake(state, "sender-1", rested.body("hello")).await.unwrap();
    assert_eq!(list().await["agents"], json!([]));
    assert_eq!(inspected().await.get("restingSinceMs"), None);
    assert!(rows().await.is_empty());
}

/// A list of agents leaves out a scheduled one that rests (#3595), so the
/// list of the resting ones says which those are.
#[tokio::test]
async fn a_resting_agent_that_a_schedule_started_is_marked() {
    let rested = rested("codex").await;
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(rested.state.store.database_path())
        .foreign_keys(false);
    let pool = sqlx::SqlitePool::connect_with(options).await.unwrap();
    sqlx::query(
        "INSERT INTO agent_spawn_receipts (operation_id, idempotency_key, plan_token, state, last_sequence, receipt_json, created_at_ms, updated_at_ms) \
         VALUES ('scheduled-run', 'scheduled-key', 'plan', 'succeeded', 1, json_object('plan', json_object('agentId', ?1)), 1, 1)",
    )
    .bind(rested.agent.as_str())
    .execute(&pool)
    .await
    .unwrap();
    let list = async || {
        let body = json!({"schemaVersion": 1});
        crate::agent_runtime_resting::list(&rested.state, &body)
            .await
            .unwrap()
    };
    assert_eq!(list().await["agents"][0].get("startedBySchedule"), None);
    sqlx::query(
        "INSERT INTO schedule_occurrences (idempotency_key, schedule_id, schema_version, schedule_revision, run_template_json, state, operation_id, created_at_ms, updated_at_ms) \
         VALUES ('scheduled-key', 'schedule-1', 2, 1, '{}', 'started', 'scheduled-run', 1, 1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(list().await["agents"][0]["startedBySchedule"], true);
    let rows = crate::phone_hub::recovery::resting_sessions(&rested.state.store).await;
    assert!(rows.is_empty(), "the phone reads it as ended");
    // A receipt that names no agent readably costs only its own mark.
    for receipt in ["{}", r#"{"plan":{"agentId":""}}"#, "not json"] {
        sqlx::query("UPDATE agent_spawn_receipts SET receipt_json = ?1 WHERE operation_id = 'scheduled-run'")
            .bind(receipt)
            .execute(&pool)
            .await
            .unwrap();
        let listed = list().await;
        assert_eq!(listed["agents"][0]["restingSinceMs"], 21, "{receipt}");
        assert_eq!(listed["agents"][0].get("startedBySchedule"), None);
    }
    pool.close().await;
}

#[tokio::test]
async fn an_agent_that_cannot_be_read_is_left_out_of_the_resting_ones() {
    let rested = rested("codex").await;
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(rested.state.store.database_path()),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE agent_runtime_transitions SET record_json = '{}' WHERE agent_id = ?1")
        .bind(rested.agent.as_str())
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    assert!(
        crate::agent_runtime_projection::read_from(&rested.state.store, &rested.agent)
            .await
            .is_err()
    );
    let body = json!({"schemaVersion": 1});
    let listed = crate::agent_runtime_resting::list(&rested.state, &body).await;
    assert_eq!(listed.unwrap()["agents"], json!([]));
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_send_held_at_wake_is_followed_without_typing_it_again() {
    check_prompt_wake(true, true, false).await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_wake_without_first_prompt_observation_keeps_inbox_recovery() {
    check_prompt_wake(false, true, false).await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_wake_reports_the_first_prompt_written_at_once() {
    check_prompt_wake(true, false, false).await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_second_typing_try_at_wake_reports_the_first_prompt_written() {
    check_prompt_wake(true, false, true).await;
}

async fn check_prompt_wake(asks: bool, held: bool, retry: bool) {
    let mut rested = rested_with("claude", false).await;
    let prompts = FakePromptDeliverer::new(vec![
        if retry {
            DeliveryOutcome::Fail("hmux_agent_prompt_runtime_changed", false)
        } else if held {
            DeliveryOutcome::Fail(workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START, true)
        } else {
            DeliveryOutcome::Succeed
        },
        DeliveryOutcome::Succeed,
    ]);
    rested.state.workflow_prompt_deliverer = Arc::new(prompts.clone());
    let state = &rested.state;
    let identity =
        dure_app::agent_runtime_native_launch_identity_v1(&rested.asleep.intent.operation_id);
    let mut host = query_hmux_sessions(
        &state.hmux_identity,
        &["session".into(), "show".into(), identity.session_id.clone()],
    )
    .await
    .unwrap();
    host["agentRuntimeState"] = json!({"terminal_epoch":"worker-terminal","revision":"1","observed_through_output_seq":"0",
        "lifecycle":"running","activity":"waiting","attention":"none","attention_id":null,"source":"provider_event",
        "turn_completed_count":"0","fresh_prompt":{"state":"held"}});
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join(format!("session-{}.json", identity.session_id)),
        host.to_string(),
    )
    .unwrap();
    let body = serde_json::to_value(rested.body("do not keep this")).unwrap();
    let request = test_request(
        state,
        "agent_runtime.wake",
        if asks {
            &["agent_runtime.wake", "agent_spawn.first_prompt.v1"]
        } else {
            &["agent_runtime.wake"]
        },
        body,
    );
    let request = serde_json::from_value(request).unwrap();
    let result = crate::agent_runtime_api::dispatch(state, &request)
        .await
        .unwrap();
    if !held {
        assert_eq!(prompts.requests().len(), if retry { 2 } else { 1 });
        assert_eq!(result["firstPrompt"], json!({"state":"written"}));
        return;
    }
    if asks {
        assert_eq!(result["firstPrompt"], json!({"state":"held"}));
    } else {
        assert!(result.get("firstPrompt").is_none());
    }
    let loss = crate::first_prompt::FirstPrompt::LetGo(
        hmux_session_protocol::FreshPromptLetGoReason::PersonPrompt,
    );
    assert_eq!(crate::first_prompt::settle_all(state, loss).await, 1);
    assert_eq!(prompts.requests().len(), if asks { 1 } else { 2 });
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn pull_request_wakes_a_resting_terminal_with_or_without_an_inbox() {
    use crate::workflow_tests::terminal_inbox_tests::failed_checks;
    for has_inbox in [true, false] {
        let resting = rested_with("codex", has_inbox).await;
        let state = &resting.state;
        let agent = &resting.agent;
        state.store.follow_checks(agent, true).await.unwrap();
        failed_checks(state, agent, "run").await;
        fill_window(&resting, now_ms().unwrap() + 3_600_000);
        let failures = &state.pull_requests.observations().failures;
        let status = async || {
            state
                .store
                .check_delivery("https://github.com/example/app/pull/12", &"a".repeat(40))
                .await
                .unwrap()
                .unwrap()
        };
        failures.pass(state).await.unwrap();
        let before = status().await;
        resting.assert_sleeps_on().await;
        fill_window(&resting, now_ms().unwrap() - 60_000);
        failures.pass(state).await.unwrap();
        failures.pass(state).await.unwrap();
        assert_eq!(resting.launcher.requests().len(), 1);
        assert_eq!(
            resting.holds("Checks failed on").await,
            usize::from(has_inbox)
        );
        assert_eq!(status().await, "told");
        assert_eq!(before, "waiting_agent");
    }
}

async fn resting_with_message() -> (Rested, dure_team::id::ResourceId) {
    use super::super::super::team_personal_tests::{add, client, command, notes, switch};

    let rested = rested("codex").await;
    let state = &rested.state;
    state.phone_hub.host(std::sync::Weak::new()).await.unwrap();
    switch(state, true).await;
    let notes = notes(state).await;
    let principal = add(state, rested.agent.as_str(), &notes).await;
    let post = dure_team::host::Command::Post {
        conversation: notes.clone(),
        thread: None,
        body: "are you there?".to_owned(),
        mentions: vec![principal],
        attachments: Vec::new(),
        client_id: client("work-1"),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    };
    command(state, None, &post).await.unwrap();
    assert_eq!(
        Runtimes.read(state, &rested.agent).await,
        AgentTurns::Asleep
    );

    (rested, notes)
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn team_corrections_wake_a_resting_agent() {
    use super::super::super::team_personal_tests::command;
    use crate::phone_hub::personal_route::{Route, pass};
    let (rested, notes) = resting_with_message().await;
    let state = &rested.state;
    let opened = crate::phone_hub::personal_ops::opened_at_home(state).await;
    let home = crate::phone_hub::personal_ops::home_of(state).unwrap();
    let pending = opened
        .pending(&home, None, 1, Default::default())
        .await
        .unwrap();
    opened
        .keep(
            &home,
            crate::team::Planned::of(
                Vec::new(),
                vec![(pending[0].0.clone(), dure_team::host::Settlement::Taken)],
            ),
        )
        .await
        .unwrap();
    let change = dure_team::host::Command::Edit {
        conversation: notes,
        seq: 1,
        body: "latest request".into(),
        signed: None,
    };
    command(state, None, &change).await.unwrap();
    let mut route = Route::default();
    for _ in 0..2 {
        pass(state, &opened, &mut route, &Runtimes).await.unwrap();
    }
    assert_eq!(rested.launcher.requests().len(), 1);
    assert_eq!(rested.holds("latest request").await, 1);
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn wake_policy_leaves_a_resting_lead_asleep_until_its_digest() {
    let lead = rested("codex").await;
    lead.state
        .store
        .put_wake_batch(&lead.agent, Some(30000))
        .await
        .unwrap();
    lead.keep("news", "routine report").await.unwrap();
    assert_eq!(lead.holds("routine report").await, 1);
    assert_eq!(lead.journal().await, lead.asleep);
    assert!(lead.launcher.requests().is_empty());
    crate::interaction_wake::retry_queued_wakes(
        &lead.state,
        crate::now_ms().unwrap() + 31000,
        &mut Default::default(),
    )
    .await;
    assert_eq!(lead.launcher.requests().len(), 1);
}

#[tokio::test]
async fn wake_policy_refuses_a_terminal_without_an_inbox() {
    let lead = rested_with("codex", false).await;
    let error = crate::inbox_wake_policy::invoke(
        &lead.state,
        crate::inbox_wake_policy::PUT,
        &json!({"schemaVersion":1,"agentId":lead.agent,"batchMs":30000}),
        None,
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "agent_runtime_wake_without_inbox");
    lead.assert_sleeps_on().await;
}

#[tokio::test]
async fn wake_quiet_commits_to_the_resting_inbox_without_a_timer() {
    let lead = rested("codex").await;
    let policy = crate::inbox_wake_policy::invoke(
        &lead.state,
        crate::inbox_wake_policy::GET,
        &json!({"schemaVersion":1,"agentId":lead.agent}),
        None,
    )
    .await
    .unwrap();
    let session = &policy["restingSession"];
    let context = invoke_orchestration(
        &lead.state,
        "quiet-context",
        "dispatch.context.get.exact-session",
        json!({"schemaVersion":1,"restingAgentId":lead.agent,"session":session}),
    )
    .await;
    let opened=invoke_orchestration(&lead.state,"quiet-send","interaction.message.open.exact-session",json!({
        "schemaVersion":1,"session":session,"restingAgentId":lead.agent,"wakeUrgency":"quiet",
        "expectedEndpointRef":context["receipt"]["endpointFence"]["endpointRef"],
        "idempotencyKey":"quiet","interactionId":"quiet","title":"Update","descriptionMarkdown":"quiet text",
        "openedAtMs":crate::now_ms().unwrap()
    })).await;
    assert_eq!(
        opened["receipt"]["deliveries"][0]["wake"]["reasonCode"],
        "quiet_until_next_wake"
    );
    assert_eq!(lead.holds("quiet text").await, 1);
    crate::interaction_wake::retry_queued_wakes(
        &lead.state,
        crate::now_ms().unwrap() + 8_000_000,
        &mut Default::default(),
    )
    .await;
    assert!(lead.launcher.requests().is_empty());
    assert_eq!(lead.journal().await, lead.asleep);
}
