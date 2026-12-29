//! A Chat keeps a change of its account, model or effort until it rests
//! (#3902): its continuation step tries the change as its turn ends, and a
//! tick of the at-rest loop tries it again.

use super::*;
use crate::workflow_tests::child_result_delivery_tests::ChatConversation;
use dure_app::{
    AgentRuntimeAtRestChangeV1, AgentRuntimeAtRestRowV1, AgentRuntimeAtRestStore,
    AgentTimelineLifecycleStateV1,
};

const MODEL: &str = "claude-sonnet-5-5";

fn agent() -> AgentIdV1 {
    AgentIdV1::new("coordinator-1").unwrap()
}

fn working() -> AgentActivityEvidence {
    AgentActivityEvidence {
        working: true,
        ..Default::default()
    }
}

/// A Chat whose driver runs and whose provider reports `activity`.
async fn chat(
    provider: &'static str,
    fail_first: bool,
    activity: AgentActivityEvidence,
) -> (TempDir, TempDir, ServiceState, Arc<WorkspaceRuntime>) {
    let (root, destination, mut state, runtime) = fixture(provider, fail_first, false).await;
    make_fixture_mutation_authority(&mut state);
    *runtime.driver.lock().unwrap() = SourceDriver::Running;
    *runtime.activity.lock().unwrap() = Some(activity);
    (root, destination, state, runtime)
}

/// Another model on the account the Chat runs on.
fn chat_model_pick() -> agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
    let mut body = chat_account_switch();
    body.target_execution_profile = None;
    body.target_launch_selection = Some(dure_app::AgentRuntimeLaunchSelectionV1 {
        model: Some(dure_app::AgentSpawnModelSelectionV1::parse(MODEL).unwrap()),
        effort: None,
        permission_mode: None,
    });
    body
}

/// The request as a client sends it: the body, and `atRest` when it asks to
/// wait.
async fn request(
    state: &ServiceState,
    attempt: &str,
    body: &agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1,
    at_rest: Option<Value>,
) -> Result<Value, BackendDispatchError> {
    let mut request = orchestration_backend_request(state, attempt, "", Value::Null);
    request.operation = "agent_runtime.transition".into();
    request.expected.required_capabilities.clear();
    request.body = serde_json::to_value(body).unwrap();
    if let Some(at_rest) = at_rest {
        request.body["atRest"] = at_rest;
    }
    dispatch(state, &request).await
}

/// The Chat's continuation step, as its loop runs it when a turn ends. What
/// the step goes on to, for queued input or a goal, is not read here.
async fn step(state: &ServiceState) {
    let _ = crate::agent_conversation::continuation::advance(state, &agent(), None).await;
}

async fn held(state: &ServiceState) -> Option<AgentRuntimeAtRestChangeV1> {
    state
        .store
        .agent_runtime_at_rest_row(&agent())
        .await
        .unwrap()
        .and_then(AgentRuntimeAtRestRowV1::into_change)
}

async fn selection(state: &ServiceState) -> AgentRuntimeSelectionV1 {
    state
        .store
        .agent_runtime_selection(&agent())
        .await
        .unwrap()
        .unwrap()
}

async fn projection(state: &ServiceState) -> Value {
    serde_json::to_value(
        agent_runtime_transition_apply::inspect_projection(
            state,
            agent_runtime_transition_apply::AgentRuntimeInspectBodyV1 {
                schema_version: 1,
                agent_id: agent(),
            },
        )
        .await
        .unwrap(),
    )
    .unwrap()
}

async fn rows(state: &ServiceState) -> sqlx::SqlitePool {
    sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap()
}

/// Writes a row for the Chat that this build can't read, under `change_id`.
/// One that changes nothing this build knows is what a newer build writes
/// for a change it alone can keep.
async fn write_unread_row(state: &ServiceState, change_id: &str) {
    let pool = rows(state).await;
    sqlx::query(
        "INSERT INTO agent_runtime_at_rest_changes (agent_id, change_id, asked_revision, \
         changes_account, changes_model, changes_effort, shares_conversations, asked_at_ms, \
         deadline_ms) VALUES ('coordinator-1', ?1, 1, 0, 0, 0, 0, 1000, 61000)",
    )
    .bind(change_id)
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
}

/// The ID of the row the Chat keeps, readable or not.
async fn row_id(state: &ServiceState) -> Option<String> {
    let pool = rows(state).await;
    let id = sqlx::query_scalar(
        "SELECT change_id FROM agent_runtime_at_rest_changes WHERE agent_id = 'coordinator-1'",
    )
    .fetch_optional(&pool)
    .await
    .unwrap();
    pool.close().await;
    id
}

/// What holds a waiting change is read without asking for one (#2961): the
/// change stays as it is, and an Agent that keeps none has nothing to name.
#[tokio::test]
async fn what_holds_a_waiting_change_is_read_and_changes_nothing() {
    async fn read(state: &ServiceState) -> Value {
        let mut request = orchestration_backend_request(state, "read", "", Value::Null);
        request.operation = "agent_runtime.at_rest.inspect".into();
        request.expected.required_capabilities.clear();
        request.body = json!({"schemaVersion": 1, "agentId": "coordinator-1"});
        dispatch(state, &request).await.unwrap()
    }
    let left_work = AgentActivityEvidence {
        background_work: Some(true),
        ..Default::default()
    };
    let (root, _destination, state, _runtime) = chat("claude", false, left_work).await;
    assert_eq!(read(&state).await, json!({"schemaVersion": 1}));

    request(&state, "waits", &chat_account_switch(), Some(json!({})))
        .await
        .unwrap();
    let (kept, runs_on) = (held(&state).await, selection(&state).await);
    assert!(kept.is_some());
    // The work the turn left is on record only after the change was asked for.
    record_running_background_shell(root.path());
    let holds = read(&state).await;
    assert_eq!(holds["reasonCode"], "agent_background_work", "{holds}");
    assert_eq!(
        holds["backgroundWork"]["items"][0]["label"], "Run the release checks",
        "{holds}"
    );
    assert_eq!(held(&state).await, kept);
    assert_eq!(selection(&state).await, runs_on);
}

/// The answer names the work its Agent's turn left, as the refusal of a
/// request without the wait does (#2961). It is what the records said then,
/// so the same request read again names none.
#[tokio::test]
async fn a_change_that_waits_for_background_work_is_answered_with_its_names() {
    let left_work = AgentActivityEvidence {
        background_work: Some(true),
        ..Default::default()
    };
    let (root, _destination, state, _runtime) = chat("claude", false, left_work).await;
    record_running_background_shell(root.path());

    let body = chat_account_switch();
    let refused = request(&state, "refused", &body, None).await.unwrap_err();
    let waits = request(&state, "waits", &body, Some(json!({})))
        .await
        .unwrap();
    assert_eq!(waits["reasonCode"], "agent_background_work", "{waits}");
    let work = &waits["backgroundWork"];
    assert_eq!(
        work["items"][0]["label"], "Run the release checks",
        "{waits}"
    );
    assert_eq!(work, &refused.details.unwrap()["backgroundWork"]);

    let again = request(&state, "waits", &body, Some(json!({})))
        .await
        .unwrap();
    assert_eq!(again["atRest"], waits["atRest"]);
    assert!(again.get("backgroundWork").is_none(), "{again}");
}

#[tokio::test]
async fn a_switch_into_a_healthy_chat_leaves_no_restart_to_retry_on_a_later_failure() {
    let (_root, _destination, state, runtime) = chat("codex", false, working()).await;
    request(&state, "switch", &chat_account_switch(), Some(json!({})))
        .await
        .unwrap();
    let change = held(&state).await.unwrap();
    state
        .store
        .record_restart_outcome(
            &agent(),
            &OperationIdV1::new("drop").unwrap(),
            change.asked_at_ms,
            None,
            Some(Vec::new()),
        )
        .await
        .unwrap();
    assert!(
        !state
            .store
            .restart_outcomes(&change.change_id)
            .await
            .unwrap()
            .unwrap()
            .is_empty()
    );
    *runtime.activity.lock().unwrap() = Some(AgentActivityEvidence::default());
    step(&state).await;
    assert_eq!(
        selection(&state).await.execution_profile,
        AgentExecutionProfileV1::ProviderDefault
    );
    assert!(held(&state).await.is_none());
    assert!(
        state
            .store
            .settled_restart_changes()
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn a_busy_chat_keeps_an_account_change_and_takes_it_as_its_turn_ends() {
    for provider in ["claude", "codex"] {
        let (_root, _destination, state, runtime) = chat(provider, false, working()).await;

        let waits = request(&state, "chat-kept", &chat_account_switch(), Some(json!({})))
            .await
            .unwrap();
        assert_eq!(waits["reasonCode"], "agent_working", "{provider}: {waits}");
        assert!(waits.get("receipt").is_none(), "{provider}: {waits}");
        let kept = held(&state).await.expect("the change waits");
        assert_eq!(waits["atRest"]["changeId"], kept.change_id.as_str());
        assert_eq!(kept.choice.account.as_ref().unwrap().id, None);
        assert_eq!((&kept.choice.model, &kept.choice.effort), (&None, &None));
        assert_eq!(
            projection(&state).await["atRest"]["changeId"],
            kept.change_id.as_str()
        );

        // A step during the turn tries it and takes nothing.
        step(&state).await;
        assert_eq!(held(&state).await, Some(kept), "{provider}");
        assert_eq!(runtime.stops.load(Ordering::SeqCst), 0, "{provider}");
        assert_eq!(selection(&state).await.revision, 1, "{provider}");

        // The turn ends: the step applies the change before anything else.
        *runtime.activity.lock().unwrap() = Some(AgentActivityEvidence::default());
        step(&state).await;
        assert_eq!(
            selection(&state).await.execution_profile,
            AgentExecutionProfileV1::ProviderDefault,
            "{provider}"
        );
        assert_eq!(held(&state).await, None, "{provider}");
        assert_eq!(runtime.stops.load(Ordering::SeqCst), 1, "{provider}");
        assert_eq!(runtime.opens.lock().unwrap().len(), 1, "{provider}");
        assert!(
            projection(&state).await.get("atRest").is_none(),
            "{provider}"
        );

        // Nothing waits any more: a later step changes nothing.
        step(&state).await;
        assert_eq!(runtime.stops.load(Ordering::SeqCst), 1, "{provider}");
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_chat_that_takes_no_pick_in_place_keeps_a_model_change_for_its_rest() {
    let (_root, _destination, state, runtime) = chat("claude", false, working()).await;

    let waits = request(
        &state,
        "chat-model-kept",
        &chat_model_pick(),
        Some(json!({})),
    )
    .await
    .unwrap();
    assert_eq!(waits["reasonCode"], "agent_working", "{waits}");
    assert_eq!(waits["atRest"]["choice"]["model"]["id"], MODEL, "{waits}");
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);

    *runtime.activity.lock().unwrap() = Some(AgentActivityEvidence::default());
    step(&state).await;
    let selection = selection(&state).await;
    assert_eq!(
        selection.model.as_ref().map(|model| model.as_str()),
        Some(MODEL)
    );
    assert_eq!(held(&state).await, None);
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 1);
}

/// A backend that starts finds the change in the store. No Host reading
/// shows a Chat at rest, so the loop's tick tries it.
#[tokio::test]
async fn a_tick_tries_a_chats_change_after_a_backend_restart() {
    let (_root, _destination, mut state, runtime) = chat("claude", false, working()).await;
    request(
        &state,
        "chat-restart",
        &chat_account_switch(),
        Some(json!({})),
    )
    .await
    .unwrap();

    state.at_rest = Default::default();
    crate::agent_runtime_at_rest::round(&state, true).await;
    assert!(held(&state).await.is_some(), "a working Chat keeps it");
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);

    *runtime.activity.lock().unwrap() = Some(AgentActivityEvidence::default());
    crate::agent_runtime_at_rest::round(&state, true).await;
    assert_eq!(
        selection(&state).await.execution_profile,
        AgentExecutionProfileV1::ProviderDefault
    );
    assert_eq!(held(&state).await, None);
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 1);
}

/// The change takes only a Chat that runs and whose provider says that it
/// rests. One that ended meanwhile stays ended, and nobody is there to hear
/// that a stop found a Chat busy after all.
#[tokio::test]
async fn a_chat_that_ended_or_cannot_say_what_it_does_is_not_taken() {
    for (label, driver, activity) in [
        (
            "ended",
            SourceDriver::Ended,
            Some(AgentActivityEvidence::default()),
        ),
        (
            "unknown",
            SourceDriver::Unknown,
            Some(AgentActivityEvidence::default()),
        ),
        ("cannot say", SourceDriver::Running, None),
    ] {
        let (_root, _destination, state, runtime) = chat("claude", false, working()).await;
        request(
            &state,
            "chat-ended",
            &chat_account_switch(),
            Some(json!({})),
        )
        .await
        .unwrap();
        let kept = held(&state).await;

        *runtime.driver.lock().unwrap() = driver;
        *runtime.activity.lock().unwrap() = activity;
        step(&state).await;
        crate::agent_runtime_at_rest::round(&state, true).await;

        assert_eq!(held(&state).await, kept, "{label}");
        assert_eq!(runtime.stops.load(Ordering::SeqCst), 0, "{label}");
        assert!(runtime.opens.lock().unwrap().is_empty(), "{label}");
        assert_eq!(selection(&state).await.revision, 1, "{label}");
    }
}

/// A provider that leaves work running after a turn rests only when its
/// host says that none is left. A host that does not count that work never
/// says so: its Chat keeps no change and gets today's refusal.
#[tokio::test]
async fn a_chat_whose_host_does_not_say_what_it_left_running_keeps_no_change() {
    let (_root, _destination, state, runtime) = chat("claude", false, working()).await;
    runtime.tells_of_work_left.store(true, Ordering::SeqCst);

    let error = request(
        &state,
        "chat-work-untold",
        &chat_account_switch(),
        Some(json!({})),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "agent_runtime_source_busy", "{error:?}");
    assert_eq!(row_id(&state).await, None);

    // A host that counts it keeps the change,
    let counts = |working| AgentActivityEvidence {
        working,
        background_work: Some(false),
        ..Default::default()
    };
    *runtime.activity.lock().unwrap() = Some(counts(true));
    request(
        &state,
        "chat-work-told",
        &chat_account_switch(),
        Some(json!({})),
    )
    .await
    .unwrap();
    // a reading that leaves the count out is not rest,
    *runtime.activity.lock().unwrap() = Some(AgentActivityEvidence::default());
    step(&state).await;
    crate::agent_runtime_at_rest::round(&state, true).await;
    assert!(held(&state).await.is_some());
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);

    // and one that says none is left is.
    *runtime.activity.lock().unwrap() = Some(counts(false));
    step(&state).await;
    assert_eq!(held(&state).await, None);
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 1);
}

/// A turn the conversation shows is asked of nobody, whatever its provider
/// says: that is also the turn being handed to a provider that does not
/// report it yet.
#[tokio::test]
async fn a_turn_the_conversation_shows_keeps_the_change() {
    let (_root, _destination, state, runtime) = chat("claude", false, working()).await;
    request(
        &state,
        "chat-turn-shown",
        &chat_account_switch(),
        Some(json!({})),
    )
    .await
    .unwrap();
    let mut conversation = ChatConversation {
        binding: state
            .store
            .agent_interaction_for_agent(&agent())
            .await
            .unwrap()
            .unwrap(),
        sequence: 0,
    };
    conversation
        .commit(
            &state,
            vec![conversation.lifecycle("started", AgentTimelineLifecycleStateV1::TurnStarted)],
        )
        .await;
    *runtime.activity.lock().unwrap() = Some(AgentActivityEvidence::default());

    step(&state).await;
    crate::agent_runtime_at_rest::round(&state, true).await;
    assert!(held(&state).await.is_some());
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);

    conversation
        .commit(
            &state,
            vec![conversation.lifecycle("done", AgentTimelineLifecycleStateV1::TurnCompleted)],
        )
        .await;
    step(&state).await;
    assert_eq!(held(&state).await, None);
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 1);
}

/// A stop that keeps the Chat after all is asked again by a tick, not by a
/// step: the journal it leaves announces itself, and that brings a step.
#[tokio::test]
async fn a_chat_whose_stop_keeps_it_is_asked_again_by_a_tick_not_by_a_step() {
    let (_root, _destination, state, runtime) = chat("claude", false, working()).await;
    request(
        &state,
        "chat-stop-kept",
        &chat_account_switch(),
        Some(json!({})),
    )
    .await
    .unwrap();
    *runtime.activity.lock().unwrap() = Some(AgentActivityEvidence::default());
    *runtime.stop_error.lock().unwrap() = Some(StructuredProviderRuntimeErrorV1::new(
        StructuredProviderRuntimeErrorKindV1::SourceBusy,
        "fixture_source_busy",
    ));

    step(&state).await;
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 1);
    step(&state).await;
    step(&state).await;
    assert_eq!(
        runtime.stops.load(Ordering::SeqCst),
        1,
        "no step asks again"
    );
    assert!(held(&state).await.is_some());

    crate::agent_runtime_at_rest::round(&state, true).await;
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 2, "a tick does");
    step(&state).await;
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 2);

    *runtime.stop_error.lock().unwrap() = None;
    crate::agent_runtime_at_rest::round(&state, true).await;
    assert_eq!(held(&state).await, None);
    assert_eq!(runtime.opens.lock().unwrap().len(), 1);
    assert_eq!(
        selection(&state).await.execution_profile,
        AgentExecutionProfileV1::ProviderDefault
    );
}

#[tokio::test]
async fn only_an_account_a_model_or_an_effort_waits_for_a_chat() {
    let mut wider = chat_account_switch();
    wider.target_launch_selection = Some(dure_app::AgentRuntimeLaunchSelectionV1 {
        model: None,
        effort: None,
        permission_mode: Some(ProviderPermissionModeV1::AutoEdit),
    });
    let mut to_terminal = chat_account_switch();
    to_terminal.target_interaction_profile = AgentInteractionProfileV1::NativeCli;
    for (label, body) in [("permission mode", wider), ("to a terminal", to_terminal)] {
        let (_root, _destination, state, runtime) = chat("claude", false, working()).await;

        let error = request(&state, "chat-not-kept", &body, Some(json!({})))
            .await
            .unwrap_err();

        assert_eq!(
            error.code, "agent_runtime_source_busy",
            "{label}: {error:?}"
        );
        assert_eq!(held(&state).await, None, "{label}");
        assert_eq!(runtime.stops.load(Ordering::SeqCst), 0, "{label}");
    }
}

#[tokio::test]
async fn a_chats_change_whose_deadline_passed_does_not_apply() {
    let (_root, _destination, state, runtime) = chat("claude", false, working()).await;
    request(
        &state,
        "chat-deadline",
        &chat_account_switch(),
        Some(json!({ "withinMs": 1 })),
    )
    .await
    .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;

    *runtime.activity.lock().unwrap() = Some(AgentActivityEvidence::default());
    let mut told = state.agent_conversations.notifications();
    step(&state).await;
    crate::agent_runtime_at_rest::round(&state, true).await;

    // Nothing is written when a deadline passes: the look that finds the
    // change over tells its clients to read it again.
    let mut runtime_changes = 0;
    while let Ok(notification) = told.try_recv() {
        if notification
            .kinds
            .contains(&crate::agent_conversation::AgentConversationNotificationKindV1::Runtime)
        {
            runtime_changes += 1;
        }
    }
    assert!(runtime_changes > 0, "its clients are told");
    assert_eq!(
        projection(&state).await["atRest"]["cause"],
        dure_app::AGENT_RUNTIME_AT_REST_DEADLINE_PASSED
    );
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);
    assert_eq!(selection(&state).await.revision, 1);
}

/// Nobody watches when the change applies. A target that does not start
/// must not leave the Chat stopped: it goes back to what it ran on, and the
/// change ends with why.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_chat_whose_target_does_not_start_goes_back_to_what_it_ran_on() {
    let (_root, _destination, state, runtime) = chat("claude", true, working()).await;
    let ran_on = selection(&state).await.execution_profile;
    request(&state, "chat-back", &chat_account_switch(), Some(json!({})))
        .await
        .unwrap();

    *runtime.activity.lock().unwrap() = Some(AgentActivityEvidence::default());
    step(&state).await;

    let ended = held(&state).await.expect("the change stays to be read");
    assert!(ended.cause.is_some(), "{ended:?}");
    assert_eq!(selection(&state).await.execution_profile, ran_on);
    assert_eq!(
        runtime.opens.lock().unwrap().len(),
        2,
        "the target, then the way back"
    );
    assert!(
        state
            .store
            .active_agent_runtime_transition(&agent())
            .await
            .unwrap()
            .is_none()
    );
}

/// A row this build can't read, such as one a newer build wrote, refuses no
/// change a person makes: the change's commit removes the row by its ID. A
/// row whose ID is none can't be named, and stays.
#[tokio::test]
async fn a_row_that_cannot_be_read_refuses_no_change_a_person_makes() {
    let later = dure_app::agent_runtime_at_rest_change_id("a newer build's request");
    for (change_id, removed) in [(later.as_str(), true), ("not a change ID", false)] {
        let (_root, _destination, state, runtime) =
            chat("claude", false, AgentActivityEvidence::default()).await;
        write_unread_row(&state, change_id).await;
        assert!(matches!(
            state.store.agent_runtime_at_rest_row(&agent()).await,
            Ok(Some(AgentRuntimeAtRestRowV1::Unread { .. }))
        ));

        request(&state, "chat-plain", &chat_account_switch(), None)
            .await
            .unwrap_or_else(|error| panic!("{change_id}: {error:?}"));

        assert_eq!(
            selection(&state).await.execution_profile,
            AgentExecutionProfileV1::ProviderDefault,
            "{change_id}"
        );
        assert_eq!(runtime.stops.load(Ordering::SeqCst), 1, "{change_id}");
        assert_eq!(row_id(&state).await.is_none(), removed, "{change_id}");
    }
}

#[tokio::test]
async fn a_row_that_cannot_be_read_is_shown_as_no_waiting_change() {
    let (_root, _destination, state, runtime) = chat("claude", false, working()).await;
    write_unread_row(
        &state,
        &dure_app::agent_runtime_at_rest_change_id("a newer build's request"),
    )
    .await;

    let shown = projection(&state).await;
    assert!(shown.get("atRest").is_none(), "{shown}");
    assert_eq!(shown["receipt"]["agentId"], "coordinator-1", "{shown}");

    // Nothing tries it either, at a step or at a tick.
    *runtime.activity.lock().unwrap() = Some(AgentActivityEvidence::default());
    step(&state).await;
    crate::agent_runtime_at_rest::round(&state, true).await;
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);
    assert!(row_id(&state).await.is_some());
}

/// A row no client can read is none a request has to name: a request that
/// asks to wait replaces it, and one that applies at once removes it.
#[tokio::test]
async fn a_request_that_waits_replaces_a_row_no_client_can_read() {
    let later = dure_app::agent_runtime_at_rest_change_id("a newer build's request");
    for (label, activity) in [
        ("busy", working()),
        ("at rest", AgentActivityEvidence::default()),
    ] {
        let (_root, _destination, state, _runtime) = chat("claude", false, activity).await;
        write_unread_row(&state, &later).await;

        let answer = request(
            &state,
            "chat-over-unread",
            &chat_account_switch(),
            Some(json!({})),
        )
        .await
        .unwrap_or_else(|error| panic!("{label}: {error:?}"));

        if label == "busy" {
            let kept = held(&state).await.expect("the request's change waits");
            assert_eq!(answer["atRest"]["changeId"], kept.change_id.as_str());
            assert_ne!(kept.change_id, later);
        } else {
            assert!(answer.get("receipt").is_some(), "{answer}");
            assert_eq!(row_id(&state).await, None);
        }
    }
}

async fn queued_inbox_messages(state: &ServiceState) -> Vec<(String, String)> {
    let pool = rows(state).await;
    let found: Vec<(String, String)> = sqlx::query_as(
        "SELECT client_message_id, record_json FROM agent_queued_turns ORDER BY queued_sequence",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    pool.close().await;
    found
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn an_ended_account_switch_tells_its_agent_once_and_a_model_change_does_not() {
    // 1. Deadline passed: agent hears it once, even across ticks and a backend restart.
    let (_root, _destination, mut state, runtime) = chat("claude", false, working()).await;
    request(
        &state,
        "chat-deadline-inbox",
        &chat_account_switch(),
        Some(json!({ "withinMs": 1 })),
    )
    .await
    .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    *runtime.activity.lock().unwrap() = Some(AgentActivityEvidence::default());
    crate::agent_runtime_at_rest::round(&state, true).await;
    let messages = queued_inbox_messages(&state).await;
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(messages[0].0.starts_with("account-switch-ended-"));
    assert!(
        messages[0].1.contains("did not happen before its deadline")
            && messages[0].1.contains("default"),
        "{messages:?}"
    );
    // Repeated ticks and a restart with empty in-memory state deliver no duplicate.
    crate::agent_runtime_at_rest::round(&state, true).await;
    state.at_rest = Default::default();
    crate::agent_runtime_at_rest::round(&state, true).await;
    assert_eq!(queued_inbox_messages(&state).await.len(), 1);

    // 2. Target start failed (ended with a cause): agent hears the cause once.
    let (_root2, _destination2, state2, runtime2) = chat("claude", true, working()).await;
    request(
        &state2,
        "chat-cause-inbox",
        &chat_account_switch(),
        Some(json!({})),
    )
    .await
    .unwrap();
    *runtime2.activity.lock().unwrap() = Some(AgentActivityEvidence::default());
    step(&state2).await;
    let cause_messages = queued_inbox_messages(&state2).await;
    assert_eq!(cause_messages.len(), 1, "{cause_messages:?}");
    assert!(
        cause_messages[0].1.contains("could not be applied"),
        "{cause_messages:?}"
    );
    crate::agent_runtime_at_rest::round(&state2, true).await;
    assert_eq!(queued_inbox_messages(&state2).await.len(), 1);

    // 3. A model-only change that times out sends no account-switch inbox notice.
    let (_root3, _destination3, state3, runtime3) = chat("claude", false, working()).await;
    request(
        &state3,
        "chat-model-deadline",
        &chat_model_pick(),
        Some(json!({ "withinMs": 1 })),
    )
    .await
    .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    *runtime3.activity.lock().unwrap() = Some(AgentActivityEvidence::default());
    crate::agent_runtime_at_rest::round(&state3, true).await;
    assert!(queued_inbox_messages(&state3).await.is_empty());
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn handover_only_the_exact_completed_chat_answer_can_restart_the_same_agent() {
    use crate::agent_compaction::handover::{advance, ask};
    use dure_app::{
        AgentCompleteTurnEffectV1, AgentQueuedTurnStore, AgentTimelineMessageRoleV1 as Role,
        AgentTimelineMutationV1 as Mutation, AgentTimelineStore, AgentTurnEffectStateV1,
    };
    for (text, end, expected) in [
        (
            "Done with the first task",
            AgentTimelineLifecycleStateV1::TurnCompleted,
            None,
        ),
        (
            "   ",
            AgentTimelineLifecycleStateV1::TurnCompleted,
            Some("empty"),
        ),
        (
            "What next?",
            AgentTimelineLifecycleStateV1::TurnCompleted,
            Some("question"),
        ),
        (
            "Partial",
            AgentTimelineLifecycleStateV1::TurnFailed,
            Some("interrupted"),
        ),
    ] {
        let (_root, _destination, state, runtime) =
            chat("claude", false, AgentActivityEvidence::default()).await;
        let id = agent();
        let mut chat = ChatConversation {
            binding: state
                .store
                .agent_interaction_for_agent(&id)
                .await
                .unwrap()
                .unwrap(),
            sequence: 0,
        };
        let before = chat.binding.clone();
        let session = &before.interaction_session_id;
        let request = json!({"schemaVersion":1,"agentId":id,"action":"handover"});
        for _ in 0..2 {
            assert_eq!(ask(&state, &request).await.unwrap()["state"], "waiting");
        }
        let job = state.store.context_action(&id).await.unwrap().unwrap();
        let intent = state
            .store
            .prepare_queued_agent_turn(session, &before.runtime, crate::now_ms().unwrap())
            .await
            .unwrap()
            .unwrap()
            .intent;
        assert_eq!(intent.client_message_id.as_str(), job.key);
        assert!(intent.input.contains("Include no secrets"));
        assert!(!intent.input.contains("Request ID"));
        state
            .store
            .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
                schema_version: 1,
                interaction_session_id: session.clone(),
                runtime: before.runtime.clone(),
                client_message_id: intent.client_message_id.clone(),
                state: AgentTurnEffectStateV1::Accepted,
                provider_receipt: Some(json!({})),
                updated_at_ms: crate::now_ms().unwrap(),
            })
            .await
            .unwrap();
        let later =
            crate::agent_inbox::input_intent(&before, "later".into(), "another task".into())
                .unwrap();
        state.store.enqueue_agent_turn(&later, None).await.unwrap();
        advance(&state, &id).await.unwrap();
        assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);
        let mut mutations = vec![
            chat.message("answer", Role::Assistant, text),
            chat.lifecycle("end", end),
        ];
        for mutation in &mut mutations {
            let Mutation::Append { item } = mutation else {
                unreachable!()
            };
            item.turn_id = Some(intent.turn_id.clone());
            item.client_message_id = None;
        }
        chat.commit(&state, mutations).await;
        advance(&state, &id).await.unwrap();
        advance(&state, &id).await.unwrap();
        let target = state
            .store
            .agent_interaction_for_agent(&id)
            .await
            .unwrap()
            .unwrap();
        let action = state.store.context_action(&id).await.unwrap().unwrap();
        if let Some(reason) = expected {
            assert_eq!(
                action.step,
                dure_app_sqlite::ContextStep::Failed(reason.into())
            );
            assert_eq!(before.timeline_epoch, target.timeline_epoch);
            assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);
        } else {
            assert_eq!(
                action.step,
                dure_app_sqlite::ContextStep::Starting(format!(
                    "This is the handover you wrote in your previous conversation.\n\n{text}"
                ))
            );
            assert_eq!(runtime.stops.load(Ordering::SeqCst), 1);
            assert_ne!(before.timeline_epoch, target.timeline_epoch);
            assert_eq!(before.execution_profile, target.execution_profile);
            let first = state
                .store
                .prepare_queued_agent_turn(session, &target.runtime, crate::now_ms().unwrap())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                first.intent.input,
                format!("This is the handover you wrote in your previous conversation.\n\n{text}")
            );
            // On a restart with the first turn already claimed, later
            // input is still behind it until the provider acknowledges it.
            advance(&state, &id).await.unwrap();
            assert_eq!(
                state.store.context_action(&id).await.unwrap().unwrap(),
                action
            );
            state
                .store
                .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
                    schema_version: 1,
                    interaction_session_id: session.clone(),
                    runtime: target.runtime.clone(),
                    client_message_id: first.intent.client_message_id,
                    state: AgentTurnEffectStateV1::Accepted,
                    provider_receipt: Some(json!({})),
                    updated_at_ms: crate::now_ms().unwrap(),
                })
                .await
                .unwrap();
            advance(&state, &id).await.unwrap();
            advance(&state, &id).await.unwrap();
            assert!(state.store.context_action(&id).await.unwrap().is_none());
            assert_eq!(runtime.stops.load(Ordering::SeqCst), 1);
        }
        let page = crate::agent_conversation_outcome::read_tail(&state.store, &target, 10)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(page.queued_inputs.inputs.len(), 1);
        assert_eq!(
            page.queued_inputs.inputs[0].client_message_id,
            later.client_message_id
        );
    }
}

#[tokio::test]
async fn handover_and_compact_require_claude_and_compact_keeps_its_own_queue_position() {
    use crate::agent_compaction::handover::ask;
    use dure_app::AgentQueuedTurnStore;
    for provider in ["codex", "claude"] {
        let (_root, _destination, state, runtime) = chat(provider, false, working()).await;
        let id = agent();
        let body = json!({"schemaVersion":1,"agentId":id,"action":"compact"});
        if provider == "codex" {
            for action in ["compact", "handover"] {
                let request = json!({"schemaVersion":1,"agentId":id,"action":action});
                assert_eq!(
                    ask(&state, &request).await.unwrap_err().code,
                    "agent_context_unsupported"
                );
            }
            assert!(state.store.context_action(&id).await.unwrap().is_none());
            continue;
        }
        let binding = state
            .store
            .agent_interaction_for_agent(&id)
            .await
            .unwrap()
            .unwrap();
        for text in ["before", "after"] {
            let input =
                crate::agent_inbox::input_intent(&binding, text.into(), text.into()).unwrap();
            state.store.enqueue_agent_turn(&input, None).await.unwrap();
            if text == "before" {
                for _ in 0..2 {
                    assert_eq!(ask(&state, &body).await.unwrap()["state"], "waiting");
                }
            }
        }
        let page = crate::agent_conversation_outcome::read_tail(&state.store, &binding, 10)
            .await
            .unwrap()
            .unwrap();
        let inputs = &page.queued_inputs.inputs;
        assert_eq!(inputs.len(), 3);
        assert_eq!(inputs[0].client_message_id.as_str(), "before");
        assert!(inputs[1].preview.starts_with("/compact Summarize briefly:"));
        assert_eq!(inputs[2].client_message_id.as_str(), "after");
        assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);
    }
}

#[tokio::test]
async fn a_handover_waiting_at_another_selection_cancels_only_its_own_request() {
    use crate::agent_compaction::handover::{advance, ask};
    use dure_app::AgentQueuedTurnStore;
    let (_root, _destination, state, runtime) = chat("claude", false, working()).await;
    let id = agent();
    let binding = state
        .store
        .agent_interaction_for_agent(&id)
        .await
        .unwrap()
        .unwrap();
    let request = json!({"schemaVersion":1,"agentId":id,"action":"handover"});
    ask(&state, &request).await.unwrap();
    let mut old = state.store.context_action(&id).await.unwrap().unwrap();
    old.revision += 1;
    state.store.keep_context_action(&old, None).await.unwrap();
    let later = crate::agent_inbox::input_intent(&binding, "later".into(), "after".into()).unwrap();
    state.store.enqueue_agent_turn(&later, None).await.unwrap();
    advance(&state, &id).await.unwrap();
    assert_eq!(
        state.store.context_action(&id).await.unwrap().unwrap().step,
        dure_app_sqlite::ContextStep::Failed("changed".into())
    );
    let page = crate::agent_conversation_outcome::read_tail(&state.store, &binding, 10)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(page.queued_inputs.inputs.len(), 1);
    assert_eq!(
        page.queued_inputs.inputs[0].client_message_id,
        later.client_message_id
    );
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn handover_after_an_older_backend_moved_the_agent_on() {
    use crate::agent_compaction::handover::{advance, ask};
    let (_root, _destination, state, runtime) =
        chat("claude", false, AgentActivityEvidence::default()).await;
    ask(&state, &handover_request()).await.unwrap();
    let id = agent();
    // An older backend can apply a model pick without driving this row.
    request(&state, "older-backend", &chat_model_pick(), None)
        .await
        .unwrap();
    assert_eq!(selection(&state).await.revision, 2);
    assert_eq!(
        state
            .store
            .context_action(&id)
            .await
            .unwrap()
            .unwrap()
            .revision,
        1
    );
    let stops = runtime.stops.load(Ordering::SeqCst);
    advance(&state, &id).await.unwrap();
    assert_eq!(runtime.stops.load(Ordering::SeqCst), stops);
    assert_eq!(
        state.store.context_action(&id).await.unwrap().unwrap().step,
        dure_app_sqlite::ContextStep::Failed("changed".into())
    );
    assert!(state.store.context_actions().await.unwrap().is_empty());
}

fn handover_request() -> Value {
    json!({"schemaVersion":1,"agentId":agent(),"action":"handover"})
}

#[tokio::test]
async fn handover_can_be_taken_back_only_while_still_queued() {
    use crate::agent_compaction::handover::ask;
    use dure_app::AgentQueuedTurnStore;
    for claimed in [false, true] {
        let (_root, _destination, state, _runtime) = chat("claude", false, working()).await;
        let id = agent();
        let reply = ask(&state, &handover_request()).await.unwrap();
        let job = state.store.context_action(&id).await.unwrap().unwrap();
        let binding = state
            .store
            .agent_interaction_for_agent(&id)
            .await
            .unwrap()
            .unwrap();
        if claimed {
            state
                .store
                .prepare_queued_agent_turn(
                    &binding.interaction_session_id,
                    &binding.runtime,
                    crate::now_ms().unwrap(),
                )
                .await
                .unwrap()
                .unwrap();
        }
        let body = json!({"schemaVersion":1,"agentId":id,"dayStartMs":crate::now_ms().unwrap(),"hideEpisode":reply["episode"]});
        crate::agent_compaction::read(&state, &body).await.unwrap();
        assert_eq!(
            state.store.context_action(&id).await.unwrap().is_some(),
            claimed
        );
        assert!(
            crate::agent_conversation_outcome::read_tail(&state.store, &binding, 8)
                .await
                .unwrap()
                .unwrap()
                .queued_inputs
                .inputs
                .is_empty()
        );
        assert_eq!(reply["episode"], job.key);
    }
}

#[tokio::test]
async fn handover_busy_and_idle_receipts_name_what_is_happening() {
    use crate::agent_compaction::handover::ask;
    let (_root, _destination, state, _runtime) =
        chat("claude", false, AgentActivityEvidence::default()).await;
    let compact = json!({"schemaVersion":1,"agentId":agent(),"action":"compact"});
    let result = ask(&state, &compact).await.unwrap();
    let refusal = ask(&state, &handover_request()).await.unwrap_err();
    assert_eq!(refusal.code, "agent_context_busy");
    assert!(refusal.message.contains("compacting"), "{refusal:?}");
    assert_eq!(result["state"], "compacting");
}

async fn saved_handover(state: &ServiceState) -> String {
    use crate::agent_compaction::handover::{advance, ask};
    ask(state, &handover_request()).await.unwrap();
    let mut job = state.store.context_action(&agent()).await.unwrap().unwrap();
    // Simulate a restart at the boundary after collecting the answer.
    state.store.finish_context_action(&agent()).await.unwrap();
    let binding = state
        .store
        .agent_interaction_for_agent(&agent())
        .await
        .unwrap()
        .unwrap();
    use dure_app::AgentQueuedTurnStore;
    state
        .store
        .cancel_queued_agent_turn(
            &dure_app::AgentCancelQueuedTurnV1 {
                schema_version: 1,
                interaction_session_id: binding.interaction_session_id,
                client_message_id: dure_app::AgentClientMessageIdV1::new(&job.key).unwrap(),
                notice_revision: None,
            },
            crate::now_ms().unwrap(),
        )
        .await
        .unwrap();
    job.step = dure_app_sqlite::ContextStep::Ready("Saved handover".into());
    state.store.keep_context_action(&job, None).await.unwrap();
    advance(state, &agent()).await.unwrap();
    job.key
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn handover_follows_a_model_change_after_commit() {
    changed_after_commit(false).await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn handover_follows_a_kept_account_change_after_commit() {
    changed_after_commit(true).await;
}

async fn changed_after_commit(kept: bool) {
    use crate::agent_compaction::handover::advance;
    use dure_app::AgentQueuedTurnStore;
    let (_root, _destination, state, runtime) =
        chat("claude", false, AgentActivityEvidence::default()).await;
    saved_handover(&state).await;
    assert_eq!(selection(&state).await.revision, 2);
    let mut change = if kept {
        chat_account_switch()
    } else {
        chat_model_pick()
    };
    change.expected_source_revision = Some(2);
    if kept {
        *runtime.activity.lock().unwrap() = Some(working());
    }
    request(&state, "another-change", &change, kept.then(|| json!({})))
        .await
        .unwrap();
    if kept {
        assert!(held(&state).await.is_some());
        *runtime.activity.lock().unwrap() = Some(AgentActivityEvidence::default());
        crate::agent_runtime_at_rest::round(&state, true).await;
    }
    assert_eq!(selection(&state).await.revision, 3);
    advance(&state, &agent()).await.unwrap();
    let target = state
        .store
        .agent_interaction_for_agent(&agent())
        .await
        .unwrap()
        .unwrap();
    let first = state
        .store
        .prepare_queued_agent_turn(
            &target.interaction_session_id,
            &target.runtime,
            crate::now_ms().unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.intent.input, "Saved handover");
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn handover_failed_first_effect_releases_the_queue() {
    first_effect(None).await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn handover_failed_first_effect_after_reattach_releases_the_queue() {
    first_effect(Some(false)).await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn handover_uncertain_first_effect_after_reattach_releases_the_queue() {
    first_effect(Some(true)).await;
}

async fn first_effect(reattach: Option<bool>) {
    use crate::agent_compaction::handover::{advance, ask};
    use dure_app::{
        AgentCompleteTurnEffectV1, AgentQueuedTurnStore, AgentTimelineStore,
        AgentTurnEffectStateV1 as Effect,
    };
    let (_root, _destination, state, _runtime) =
        chat("claude", false, AgentActivityEvidence::default()).await;
    let key = saved_handover(&state).await;
    advance(&state, &agent()).await.unwrap();
    let target = state
        .store
        .agent_interaction_for_agent(&agent())
        .await
        .unwrap()
        .unwrap();
    let session = &target.interaction_session_id;
    let now = crate::now_ms().unwrap();
    let first = state
        .store
        .prepare_queued_agent_turn(session, &target.runtime, now)
        .await
        .unwrap()
        .unwrap()
        .intent;
    assert_eq!(first.client_message_id.as_str(), format!("{key}-first"));
    let later = crate::agent_inbox::input_intent(&target, "later".into(), "later".into()).unwrap();
    state.store.enqueue_agent_turn(&later, None).await.unwrap();
    if let Some(queues_steers) = reattach {
        let pool = rows(&state).await;
        sqlx::query("UPDATE agent_turn_effects SET provider_receipt_json=json_object('owner','previous','background',1) WHERE client_message_id=?1").bind(first.client_message_id.as_str()).execute(&pool).await.unwrap();
        pool.close().await;
        state
            .store
            .recover_agent_turn_effects(&target, now + 1, queues_steers)
            .await
            .unwrap();
    } else {
        state
            .store
            .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
                schema_version: 1,
                interaction_session_id: session.clone(),
                runtime: target.runtime.clone(),
                client_message_id: first.client_message_id.clone(),
                state: Effect::Failed,
                provider_receipt: None,
                updated_at_ms: now + 1,
            })
            .await
            .unwrap();
    }
    assert_eq!(
        state
            .store
            .agent_input_effect(session, &first.client_message_id)
            .await
            .unwrap()
            .unwrap()
            .state,
        if reattach == Some(true) {
            Effect::Uncertain
        } else {
            Effect::Failed
        }
    );
    advance(&state, &agent()).await.unwrap();
    assert!(state.store.context_actions().await.unwrap().is_empty());
    assert_eq!(
        ask(&state, &handover_request()).await.unwrap()["state"],
        "uncertain"
    );
    // A late click on the waiting line must not delete a saved answer.
    let stale = json!({"schemaVersion":1,"agentId":agent(),"dayStartMs":now,"hideEpisode":key});
    let load = crate::agent_compaction::read(&state, &stale).await.unwrap();
    let resend = json!({"schemaVersion":1,"agentId":agent(),"action":"resend","episode":load["load"]["handover"]["episode"]});
    assert_eq!(ask(&state, &resend).await.unwrap()["state"], "queued");
    assert!(ask(&state, &resend).await.is_err());
    let inputs = crate::agent_conversation_outcome::read_tail(&state.store, &target, 10)
        .await
        .unwrap()
        .unwrap()
        .queued_inputs
        .inputs;
    assert_eq!(inputs.len(), 2);
    assert_eq!(inputs[0].client_message_id, later.client_message_id);
    assert_eq!(inputs[1].preview, first.input);
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn handover_repair_then_replacement_keeps_the_answer() {
    use crate::agent_compaction::handover::{advance, ask};
    let (_root, _destination, state, _runtime) =
        chat("claude", true, AgentActivityEvidence::default()).await;
    let key = saved_handover(&state).await;
    let failed = state
        .store
        .agent_runtime_transition_by_idempotency_key(&key)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(failed.state, AgentRuntimeTransitionStateV1::RepairRequired);
    let body:agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1=serde_json::from_value(json!({"schemaVersion":1,"agentId":agent(),"expectedSourceRevision":1,
        "expectedOperationId":failed.intent.operation_id,"targetInteractionProfile":"structured_protocol"})).unwrap();
    agent_runtime_transition_apply::apply(&state, "replacement", body.clone())
        .await
        .unwrap();
    agent_runtime_transition_apply::apply(&state, "replacement", body)
        .await
        .unwrap();
    advance(&state, &agent()).await.unwrap();
    assert_eq!(
        ask(&state, &handover_request()).await.unwrap()["state"],
        "uncertain"
    );
    assert!(state.store.context_actions().await.unwrap().is_empty());
}

#[tokio::test]
async fn handover_times_out_before_the_switch() {
    idle_timeout(false).await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn handover_times_out_after_the_switch() {
    idle_timeout(true).await;
}

async fn idle_timeout(switched: bool) {
    use crate::agent_compaction::handover::{advance, ask};
    let (_root, _destination, state, runtime) =
        chat("claude", false, AgentActivityEvidence::default()).await;
    if switched {
        saved_handover(&state).await;
        advance(&state, &agent()).await.unwrap();
    } else {
        ask(&state, &handover_request()).await.unwrap();
    }
    let pool = rows(&state).await;
    for (running, expired) in [(true, false), (false, false), (false, true)] {
        *runtime.activity.lock().unwrap() = Some(if running {
            working()
        } else {
            AgentActivityEvidence::default()
        });
        sqlx::query("UPDATE agent_context_actions SET record_json=json_set(record_json,'$.progress_at_ms',?1)").bind(crate::now_ms().unwrap()-600_000).execute(&pool).await.unwrap();
        advance(&state, &agent()).await.unwrap();
        assert_eq!(
            state.store.context_actions().await.unwrap().is_empty(),
            expired
        );
    }
    pool.close().await;
    let body = json!({"schemaVersion":1,"agentId":agent(),"dayStartMs":crate::now_ms().unwrap()});
    let reply = crate::agent_compaction::read(&state, &body).await.unwrap();
    assert_eq!(
        reply["load"]["handover"]["state"],
        if switched { "uncertain" } else { "failed" }
    );
    let target = state
        .store
        .agent_interaction_for_agent(&agent())
        .await
        .unwrap()
        .unwrap();
    assert!(
        crate::agent_conversation_outcome::read_tail(&state.store, &target, 10)
            .await
            .unwrap()
            .unwrap()
            .queued_inputs
            .inputs
            .is_empty()
    );
}

#[tokio::test]
async fn handover_a_tick_recovers_after_an_unreadable_startup() {
    use crate::agent_compaction::handover::ask;
    let (_root, _destination, mut state, _runtime) = chat("claude", false, working()).await;
    ask(&state, &handover_request()).await.unwrap();
    state.compactions = Default::default();
    let pool = rows(&state).await;
    sqlx::query("ALTER TABLE agent_context_actions RENAME TO unavailable")
        .execute(&pool)
        .await
        .unwrap();
    crate::agent_runtime_at_rest::round(&state, true).await;
    sqlx::query("ALTER TABLE unavailable RENAME TO agent_context_actions")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    crate::agent_runtime_at_rest::round(&state, true).await;
    assert!(state.compactions.watches_for_test(&agent()));
}

#[tokio::test]
async fn handover_chat_waits_out_an_approval() {
    wait_for_chat_rest(AgentActivityEvidence {
        attention_required: true,
        ..Default::default()
    })
    .await;
}

#[tokio::test]
async fn handover_chat_waits_out_background_work() {
    wait_for_chat_rest(AgentActivityEvidence {
        background_work: Some(true),
        ..Default::default()
    })
    .await;
}

async fn wait_for_chat_rest(activity: AgentActivityEvidence) {
    use crate::agent_compaction::handover::{TEST_CLOCK, advance, ask};
    let (_root, _destination, state, runtime) = chat("claude", false, activity).await;
    let id = agent();
    let receipt = ask(&state, &handover_request()).await.unwrap();
    let later = crate::now_ms().unwrap() + 601_000;
    TEST_CLOCK.scope(later, advance(&state, &id)).await.unwrap();
    let job = state.store.context_action(&id).await.unwrap().unwrap();
    assert_eq!(job.step, dure_app_sqlite::ContextStep::Waiting);
    assert_eq!(receipt["state"], "waiting");
    assert!(job.waiting);
    *runtime.activity.lock().unwrap() = Some(AgentActivityEvidence::default());
    TEST_CLOCK
        .scope(later + 601_000, advance(&state, &id))
        .await
        .unwrap();
    let idle = state.store.context_action(&id).await.unwrap().unwrap();
    assert_eq!(idle.progress_at_ms, later + 601_000);
    assert!(!idle.waiting);
    let cancel = json!({"schemaVersion":1,"agentId":id,"dayStartMs":crate::now_ms().unwrap(),"hideEpisode":receipt["episode"]});
    crate::agent_compaction::read(&state, &cancel)
        .await
        .unwrap();
    assert!(state.store.context_action(&id).await.unwrap().is_none());
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn phone_context_reconnect_and_late_presses_keep_the_new_request() {
    use crate::workflow_tests::phone_hub_chat_tests::{hosted, send_to};
    use dure_hub_protocol::agent_chat::{AgentChatDelivery, HubAgentChatWatchEvent};
    use dure_hub_protocol::agent_context::{
        ContextOutcome::*, ContextRequest::*, ContextResult, LoadUpdate,
    };
    use dure_hub_protocol::hello::HubRequest;
    use dure_phone_hub::{host::THIS_BOX_ID, test_phone};
    let (_root, _destination, state, _runtime) = chat("claude", false, working()).await;
    let (state, phone) = hosted(state).await;
    let id = agent();
    let press = async |target: &str, request| {
        phone
            .ask::<ContextResult>(HubRequest::AgentContextV1 {
                box_id: THIS_BOX_ID.into(),
                agent_id: target.into(),
                request,
            })
            .await
            .outcome
    };
    let start = Handover {
        action_id: "press-1".into(),
    };
    assert_eq!(press("absent", start.clone()).await, Refused);
    assert!(state.store.context_action(&id).await.unwrap().is_none());
    let mut stream = phone.connect(HubRequest::AgentChatWatchV1 {
        box_id: THIS_BOX_ID.into(),
        agent_id: id.to_string(),
    });
    let first: HubAgentChatWatchEvent = test_phone::answer(&mut stream).unwrap();
    assert_eq!(
        first.signal,
        dure_hub_protocol::watch::WatchSignal::Watching
    );
    assert_eq!(press(id.as_str(), start.clone()).await, Accepted);
    let one = state.store.context_action(&id).await.unwrap().unwrap();
    assert!(one.key.starts_with("handover-"));
    let mut found = false;
    for _ in 0..4 {
        let event: HubAgentChatWatchEvent = test_phone::answer(&mut stream).unwrap();
        if let LoadUpdate::Changed(Some(load)) = event.agent_load {
            let handover = load.handover.unwrap();
            assert_eq!(handover.state, "waiting");
            assert_eq!(handover.episode, one.key);
            found = true;
            break;
        }
    }
    assert!(found);
    assert_eq!(press(id.as_str(), start.clone()).await, Accepted);
    assert_eq!(state.store.context_action(&id).await.unwrap().unwrap(), one);
    let sent = send_to(&phone, id.as_str(), "queued-1", "fixture").await;
    assert_eq!(sent.delivery, Some(AgentChatDelivery::Queued));
    let retried = send_to(&phone, id.as_str(), "queued-1", "fixture").await;
    assert_eq!(retried.delivery, Some(AgentChatDelivery::Queued));
    let binding = state
        .store
        .agent_interaction_for_agent(&id)
        .await
        .unwrap()
        .unwrap();
    let read = crate::agent_conversation_outcome::read_tail(&state.store, &binding, 10)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(read.queued_inputs.inputs.len(), 2);
    assert_eq!(
        read.queued_inputs.inputs[0].client_message_id.as_str(),
        one.key
    );
    let cancel = Cancel {
        episode: one.key.clone(),
    };
    assert_eq!(press(id.as_str(), cancel.clone()).await, Accepted);
    assert!(state.store.context_action(&id).await.unwrap().is_none());
    assert_eq!(press(id.as_str(), start).await, Accepted);
    assert!(state.store.context_action(&id).await.unwrap().is_none());
    let compact = Compact {
        action_id: "press-2".into(),
    };
    assert_eq!(press(id.as_str(), compact.clone()).await, Accepted);
    let two = state.store.context_action(&id).await.unwrap().unwrap();
    assert!(two.compact);
    assert_eq!(press(id.as_str(), compact).await, Accepted);
    for stale in [
        cancel,
        Dismiss {
            episode: one.key.clone(),
        },
        Resend { episode: one.key },
    ] {
        assert_eq!(press(id.as_str(), stale).await, Stale);
        assert_eq!(state.store.context_action(&id).await.unwrap().unwrap(), two);
    }
    drop(stream);
    state.phone_hub.shutdown().await;
}
