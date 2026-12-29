//! Messages that wait behind a handover in a terminal without an inbox: how
//! many wait, their order in a new terminal, and the one whose arrival nobody
//! knows (#4782).
use super::*;

const FRESH: &str = "019f0000-0000-7000-8000-000000000190";
const BUSY: &str = "workflow_prompt_provider_busy";

/// A Host whose answer to a write never comes.
struct SilentDeliverer;
impl dure_app::WorkflowPromptDeliverer for SilentDeliverer {
    fn deliver(
        &self,
        _: dure_app::WorkflowPromptDeliveryRequestV1,
    ) -> dure_app::WorkflowPromptDeliveryFutureV1 {
        Box::pin(std::future::pending())
    }
}

async fn send(
    state: &ServiceState,
    id: &AgentIdV1,
    (revision, terminal): (i64, &str),
    text: &str,
) -> Result<Value, BackendDispatchError> {
    let mut request = orchestration_backend_request(state, text, "", Value::Null);
    request.operation = "agent_runtime.native.input".into();
    request.expected.required_capabilities.clear();
    request.body = json!({"schemaVersion":1,"agentId":id,"text":text,"keepDuringHandover":true,
        "expectedSelectionRevision":revision,"expectedTerminalEpoch":terminal});
    dispatch(state, &request).await
}

async fn load(state: &ServiceState, id: &AgentIdV1, hide: Option<&str>) -> Value {
    let mut body = json!({"schemaVersion":1,"agentId":id,"dayStartMs":crate::now_ms().unwrap()});
    if let Some(hide) = hide {
        body["hideEpisode"] = json!(hide);
    }
    crate::agent_compaction::read(state, &body).await.unwrap()["load"].clone()
}

fn resend(id: &AgentIdV1, key: &Value) -> Value {
    json!({"schemaVersion":1,"agentId":id,"action":"resend","episode":key})
}

/// The kept messages as they were typed, without Dure's own notices.
fn typed(deliverer: &FakePromptDeliverer) -> Vec<String> {
    deliverer
        .requests()
        .iter()
        .filter_map(|r| r.handoff.strip_prefix("Message from the person\n\n"))
        .map(str::to_owned)
        .collect()
}

/// An agent in its terminal whose canceled handover left `texts` waiting.
async fn left_waiting(
    texts: &[&str],
    outcomes: impl IntoIterator<Item = DeliveryOutcome>,
) -> (
    (TempDir, TempDir),
    ServiceState,
    FakePromptDeliverer,
    AgentIdV1,
) {
    let (root, destination, mut state, _) =
        setup_provider(vec![LaunchOutcome::Succeed], "claude").await;
    make_fixture_mutation_authority(&mut state);
    write_restart_inspection(&mut state, "claude", json!({}), false, None);
    let id = AgentIdV1::new("coordinator-1").unwrap();
    let deliverer = FakePromptDeliverer::new(outcomes);
    state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
    let asked = ask(
        &state,
        &json!({"schemaVersion":1,"agentId":id,"action":"handover"}),
    )
    .await
    .unwrap();
    for text in texts {
        let receipt = send(&state, &id, (1, "coordinator-terminal"), text)
            .await
            .unwrap();
        assert_eq!(receipt["receipt"]["state"], "kept_in_inbox");
    }
    load(&state, &id, asked["episode"].as_str()).await;
    ((root, destination), state, deliverer, id)
}

/// The agent goes on with another model in a new terminal, which runs
/// `conversation`.
async fn new_terminal(state: &mut ServiceState, conversation: &str) {
    let _ = agent_runtime_transition_apply::apply(state, "other-model", another_model()).await;
    let admitted = active_switch(state).await.unwrap();
    write_restart_inspection(
        state,
        "claude",
        json!({}),
        false,
        Some(&admitted.intent.operation_id),
    );
    let stopped = state
        .store
        .advance_agent_runtime_transition(&dure_app::AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: admitted.intent.operation_id.clone(),
            expected_journal_revision: admitted.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: admitted.updated_at_ms,
        })
        .await
        .unwrap();
    assert!(matches!(
        agent_runtime_transition_apply::drive_locked(state, stopped, None)
            .await
            .unwrap(),
        agent_runtime_transition_apply::TransitionDriveOutcome::Committed(_)
    ));
    write_restart_inspection_for(
        state,
        "claude",
        json!({}),
        false,
        Some(&admitted.intent.operation_id),
        conversation,
    );
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn the_line_counts_the_messages_until_the_last_has_arrived() {
    let (_root, _destination, state, _, id, _) = switched_terminal(
        json!({}),
        std::iter::repeat_with(|| DeliveryOutcome::Succeed).take(3),
    )
    .await;
    for text in ["First", "Second"] {
        send(&state, &id, (2, "worker-terminal"), text)
            .await
            .unwrap();
    }
    let read = load(&state, &id, None).await;
    assert_eq!(read["handover"]["state"], "writing");
    assert_eq!(read["messages"], json!({"waiting":2}));
    advance(&state, &id).await.unwrap();
    let read = load(&state, &id, None).await;
    assert!(read.get("handover").is_none());
    assert_eq!(read["messages"], json!({"waiting":2}));
    advance(&state, &id).await.unwrap();
    assert_eq!(
        load(&state, &id, None).await["messages"],
        json!({"waiting":1})
    );
    advance(&state, &id).await.unwrap();
    assert_eq!(load(&state, &id, None).await, Value::Null);
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn waiting_messages_reach_a_new_terminal_before_a_newer_one() {
    let (_roots, mut state, deliverer, id) = left_waiting(
        &["One", "Two"],
        std::iter::repeat_with(|| DeliveryOutcome::Succeed).take(4),
    )
    .await;
    new_terminal(&mut state, CONVERSATION).await;
    let receipt = send(&state, &id, (2, "worker-terminal"), "Three")
        .await
        .unwrap();
    assert_eq!(receipt["receipt"]["state"], "kept_in_inbox");
    for _ in 0..4 {
        advance(&state, &id).await.unwrap();
    }
    assert_eq!(typed(&deliverer), ["One", "Two", "Three"]);
    assert!(
        deliverer
            .requests()
            .iter()
            .all(|r| r.session.terminal_epoch == "worker-terminal")
    );
    assert!(state.store.context_action(&id).await.unwrap().is_none());
}

#[tokio::test]
async fn a_message_whose_answer_was_lost_is_shown_and_goes_again_only_on_request() {
    let (_roots, mut state, deliverer, id) = left_waiting(
        &["One", "Two"],
        [
            DeliveryOutcome::Fail(BUSY, true),
            DeliveryOutcome::Succeed,
            DeliveryOutcome::Succeed,
        ],
    )
    .await;
    advance(&state, &id).await.unwrap();
    let shown = load(&state, &id, None).await["messages"].clone();
    assert_eq!(shown["waiting"], 1);
    assert_eq!(shown["unconfirmed"]["count"], 1);
    assert_eq!(shown["unconfirmed"]["state"], "uncertain");
    assert_eq!(shown["unconfirmed"]["text"], "One");
    // Neither the next checks nor a new backend type it by themselves.
    for _ in 0..3 {
        advance(&state, &id).await.unwrap();
    }
    state.compactions = Default::default();
    state.typed_messages = Default::default();
    state.compactions.restore_actions(&state).await;
    advance(&state, &id).await.unwrap();
    assert_eq!(typed(&deliverer), ["One", "Two"]);
    let shown = load(&state, &id, None).await["messages"].clone();
    assert!(shown.get("waiting").is_none());
    let request = resend(&id, &shown["unconfirmed"]["episode"]);
    assert_eq!(ask(&state, &request).await.unwrap()["state"], "queued");
    assert!(ask(&state, &request).await.is_err(), "a second click");
    advance(&state, &id).await.unwrap();
    advance(&state, &id).await.unwrap();
    assert_eq!(typed(&deliverer), ["One", "Two", "One"]);
    assert_eq!(load(&state, &id, None).await, Value::Null);
}

#[tokio::test]
async fn a_backend_that_stops_while_it_types_leaves_the_message_to_the_person() {
    let (_roots, mut state, _, id) = left_waiting(&["One", "Two"], []).await;
    state.workflow_prompt_deliverer = Arc::new(SilentDeliverer);
    let typing = tokio::time::timeout(std::time::Duration::from_secs(2), advance(&state, &id));
    assert!(typing.await.is_err());
    let deliverer = FakePromptDeliverer::new([DeliveryOutcome::Succeed]);
    state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
    state.compactions = Default::default();
    state.typed_messages = Default::default();
    state.compactions.restore_actions(&state).await;
    for _ in 0..3 {
        advance(&state, &id).await.unwrap();
    }
    assert_eq!(typed(&deliverer), ["Two"]);
    let shown = load(&state, &id, None).await["messages"]["unconfirmed"].clone();
    assert_eq!(shown["text"], "One");
    // Dismissing it is the other way out, and frees the agent's row.
    assert_eq!(
        load(&state, &id, shown["episode"].as_str()).await,
        Value::Null
    );
    assert!(state.store.context_action(&id).await.unwrap().is_none());
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn messages_meant_for_another_conversation_wait_for_the_persons_choice() {
    let (_roots, mut state, deliverer, id) = left_waiting(
        &["One", "Two"],
        std::iter::repeat_with(|| DeliveryOutcome::Succeed).take(2),
    )
    .await;
    new_terminal(&mut state, FRESH).await;
    for _ in 0..3 {
        advance(&state, &id).await.unwrap();
    }
    assert!(typed(&deliverer).is_empty());
    let shown = load(&state, &id, None).await["messages"].clone();
    assert!(shown.get("waiting").is_none());
    assert_eq!(shown["unconfirmed"]["count"], 2);
    assert_eq!(shown["unconfirmed"]["state"], "other_conversation");
    assert_eq!(shown["unconfirmed"]["text"], "One");
    // What the person writes now is for this conversation and waits for none.
    let newer = send(&state, &id, (2, "worker-terminal"), "Three").await;
    assert!(!matches!(&newer, Ok(sent) if sent["receipt"]["state"] == "kept_in_inbox"));
    let request = resend(&id, &shown["unconfirmed"]["episode"]);
    ask(&state, &request).await.unwrap();
    advance(&state, &id).await.unwrap();
    assert_eq!(typed(&deliverer), ["One"]);
    let shown = load(&state, &id, None).await["messages"].clone();
    assert_eq!(shown["unconfirmed"]["text"], "Two");
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn messages_sent_again_one_after_another_keep_their_order() {
    let (_roots, mut state, deliverer, id) = left_waiting(
        &["One", "Two"],
        std::iter::repeat_with(|| DeliveryOutcome::Succeed).take(2),
    )
    .await;
    new_terminal(&mut state, FRESH).await;
    advance(&state, &id).await.unwrap();
    for text in ["One", "Two"] {
        let shown = load(&state, &id, None).await["messages"]["unconfirmed"].clone();
        assert_eq!(shown["text"], text);
        ask(&state, &resend(&id, &shown["episode"])).await.unwrap();
    }
    for _ in 0..3 {
        advance(&state, &id).await.unwrap();
    }
    assert_eq!(typed(&deliverer), ["One", "Two"]);
    assert_eq!(load(&state, &id, None).await, Value::Null);
}
