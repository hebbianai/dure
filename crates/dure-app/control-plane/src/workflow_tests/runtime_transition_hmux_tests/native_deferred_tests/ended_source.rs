use super::*;

/// Resume on the desktop comes here once a Resume has failed: the Session has
/// already ended by itself, and nothing is left to stop.
#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn runtime_deferred_wakes_a_source_that_already_ended() {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    write_fixture_executable(
        root.path().join("codex-fixture"),
        "#!/bin/sh\nuntil [ -e \"$0.end\" ]; do sleep 0.1; done\n",
    );
    let end = root.path().join("codex-fixture.end");
    let hmux = RealHmux::install(root, &mut state);
    make_fixture_mutation_authority(&mut state);
    let agent_id = AgentIdV1::new("ended-native-agent").unwrap();
    let source = launch(&state, &hmux, "ended-native-source").await;
    bind_source(&state, &agent_id, &source).await;
    let original = hmux.session(&source);

    std::fs::write(&end, "").unwrap();
    RealHmux::assert_exited(&original).await;
    std::fs::remove_file(&end).unwrap();

    let body = json!({ "schemaVersion": 1, "agentId": agent_id, "expectedSourceRevision": 1 });
    let asleep = call(&state, "hibernate", "sleep-ended", body)
        .await
        .unwrap();
    assert_eq!(asleep["stage"], "source_stopped", "{asleep}");
    assert_eq!(asleep["deferredTarget"]["state"], "waiting");
    assert_eq!(hmux.requests().len(), 1, "sleeping launches nothing");

    let wake = json!({ "schemaVersion": 1, "agentId": agent_id,
        "operationId": asleep["operationId"],
        "expectedJournalRevision": asleep["journalRevision"],
        "expectedProviderConversationRef": CONVERSATION });
    let awake = call(&state, "wake", "wake-ended", wake).await.unwrap();
    assert_eq!(awake["state"], "stable", "{awake}");
    assert_eq!(awake["receipt"]["providerConversationRef"], CONVERSATION);
    assert_eq!(hmux.requests().len(), 2);
    assert_eq!(
        hmux.requests()[1].provider_conversation_ref.as_deref(),
        Some(CONVERSATION)
    );
    call(
        &state,
        "stop",
        "close-ended",
        json!({ "schemaVersion": 1, "agentId": agent_id }),
    )
    .await
    .unwrap();
}

/// The request of a person who starts an Agent whose session ended:
/// `conversation` is the one their app recorded, or null for a new one.
fn start_ended(agent_id: &AgentIdV1, conversation: Value) -> Value {
    json!({ "schemaVersion": 1, "agentId": agent_id, "expectedSourceRevision": 1,
        "wakeAfterStop": true, "endedConversation": { "id": conversation } })
}

/// An Agent whose Session ended by itself while neither its Host nor its
/// binding named a conversation.
async fn ended_without_conversation(
    state: &ServiceState,
    hmux: &RealHmux,
    agent: &str,
) -> AgentIdV1 {
    let agent_id = AgentIdV1::new(agent).unwrap();
    let source = launch_conversation(state, hmux, &format!("{agent}-source"), None).await;
    bind_source_conversation(state, &agent_id, &source, None).await;
    end_session(hmux, &source).await;
    agent_id
}

async fn end_session(hmux: &RealHmux, source: &WorkflowSessionGenerationV1) {
    let original = hmux.session(source);
    let end = hmux.root.join("codex-fixture.end");
    std::fs::write(&end, "").unwrap();
    RealHmux::assert_exited(&original).await;
    std::fs::remove_file(&end).unwrap();
}

async fn ended_fixture() -> (ServiceState, RealHmux) {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    write_fixture_executable(
        root.path().join("codex-fixture"),
        "#!/bin/sh\nuntil [ -e \"$0.end\" ]; do sleep 0.1; done\n",
    );
    let hmux = RealHmux::install(root, &mut state);
    make_fixture_mutation_authority(&mut state);
    (state, hmux)
}

async fn close(state: &ServiceState, agent_id: &AgentIdV1) {
    call(
        state,
        "stop",
        &format!("close-{agent_id}"),
        json!({ "schemaVersion": 1, "agentId": agent_id }),
    )
    .await
    .unwrap();
}

/// Nothing was admitted, and the binding still names `conversation`.
async fn assert_untouched(state: &ServiceState, agent_id: &AgentIdV1, conversation: Option<&str>) {
    assert_eq!(
        state
            .store
            .active_agent_runtime_transition(agent_id)
            .await
            .unwrap(),
        None,
        "{agent_id}: nothing was admitted"
    );
    let authority = state
        .store
        .agent_checkpoint_binding_authority(agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        authority.binding.provider_conversation_id.as_deref(),
        conversation,
        "{agent_id}"
    );
}

/// The Host and the binding know no conversation, but the person's app does
/// (#4047): its Agent goes on with that one, once for two presses.
#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn runtime_ended_source_starts_on_the_conversation_its_client_names() {
    let (state, hmux) = ended_fixture().await;
    let agent_id = ended_without_conversation(&state, &hmux, "named-ended-agent").await;
    let ask = start_ended(&agent_id, json!(CONVERSATION));

    let started = call(&state, "hibernate", "press-1", ask.clone())
        .await
        .unwrap();
    assert_eq!(started["state"], "stable", "{started}");
    assert_eq!(started["receipt"]["providerConversationRef"], CONVERSATION);
    let requests = hmux.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[1].provider_conversation_ref.as_deref(),
        Some(CONVERSATION)
    );

    // The same press, retried, reads its answer back.
    let started = answer_to_replay(&state, &agent_id, started).await;
    assert_eq!(
        call(&state, "hibernate", "press-1", ask.clone())
            .await
            .unwrap(),
        started
    );
    // It can't become a press for something else.
    let mut ordinary = ask.clone();
    ordinary
        .as_object_mut()
        .unwrap()
        .remove("endedConversation");
    for other in [
        start_ended(&agent_id, Value::Null),
        start_ended(&agent_id, json!("another-conversation")),
        ordinary,
    ] {
        let refused = call(&state, "hibernate", "press-1", other.clone())
            .await
            .unwrap_err();
        assert_eq!(
            refused.code, "agent_runtime_transition_idempotency_conflict",
            "{other}"
        );
    }
    // A second press asked about a session that is no longer the Agent's.
    let second = call(&state, "hibernate", "press-2", ask).await.unwrap_err();
    assert_eq!(second.code, "agent_runtime_transition_conflict");
    assert_eq!(hmux.requests().len(), 2, "two presses start one session");
    close(&state, &agent_id).await;
}

/// Start fresh, cut off before the new session started, as by a backend that
/// quit there: the next backend starts the Agent, once.
#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn runtime_ended_source_without_conversation_starts_fresh_once_across_a_backend_restart() {
    let (mut state, hmux) = ended_fixture().await;
    let agent_id = ended_without_conversation(&state, &hmux, "fresh-ended-agent").await;

    hmux.defer_next_launch("qa_target_launch_deferred");
    let cut = call(
        &state,
        "hibernate",
        "fresh-press",
        start_ended(&agent_id, Value::Null),
    )
    .await
    .unwrap_err();
    assert_eq!(cut.code, "qa_target_launch_deferred", "{cut:?}");

    state.store = Arc::new(
        SqliteDomainStore::open(hmux.root.join("domain.sqlite"))
            .await
            .unwrap(),
    );
    let state = Arc::new(state);
    let recovery = tokio::spawn(crate::agent_runtime_recovery::run(Arc::clone(&state)));
    let stable = eventually(async || inspect(&state, &agent_id).await["state"] == "stable").await;
    recovery.abort();
    let _ = recovery.await;
    stable.expect("recovery starts the Agent");

    let requests = hmux.requests();
    assert_eq!(
        requests.len(),
        3,
        "the source, the cut-off start, the fresh one"
    );
    assert_eq!(requests[2].provider_conversation_ref, None);
    let retried = call(
        &state,
        "hibernate",
        "fresh-press",
        start_ended(&agent_id, Value::Null),
    )
    .await
    .unwrap();
    assert_eq!(retried["state"], "stable", "{retried}");
    assert_eq!(hmux.requests().len(), 3, "the retry starts nothing");
    close(&state, &agent_id).await;
}

#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn runtime_ended_source_request_never_takes_a_session_that_runs() {
    let (state, hmux) = ended_fixture().await;
    let agent_id = AgentIdV1::new("running-agent").unwrap();
    let source = launch_conversation(&state, &hmux, "running-source", None).await;
    bind_source_conversation(&state, &agent_id, &source, None).await;
    // At rest, where an ordinary restart would start it fresh.
    state_reporter::report(
        &hmux,
        &source,
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        false,
    );
    let original = hmux.session(&source);
    for (attempt, conversation) in [("fresh", Value::Null), ("named", json!(CONVERSATION))] {
        let refused = call(
            &state,
            "hibernate",
            attempt,
            start_ended(&agent_id, conversation),
        )
        .await
        .unwrap_err();
        assert_eq!(refused.code, "agent_runtime_source_not_ended", "{attempt}");
        assert!(hmux.session(&source).same_generation(&original));
        assert_untouched(&state, &agent_id, None).await;
    }
    assert_eq!(hmux.requests().len(), 1);
    hmux.stop(&source);
}

#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn runtime_ended_source_keeps_the_conversation_the_backend_knows() {
    let (state, hmux) = ended_fixture().await;
    let agent_id = AgentIdV1::new("known-ended-agent").unwrap();
    let source = launch(&state, &hmux, "known-ended-source").await;
    bind_source(&state, &agent_id, &source).await;
    end_session(&hmux, &source).await;
    for (attempt, conversation) in [("fresh", Value::Null), ("other", json!("another"))] {
        let refused = call(
            &state,
            "hibernate",
            attempt,
            start_ended(&agent_id, conversation),
        )
        .await
        .unwrap_err();
        assert_eq!(refused.code, "agent_runtime_provider_conversation_stale");
        assert_eq!(refused.disposition, BackendFailureDispositionV1::Terminal);
        assert_untouched(&state, &agent_id, Some(CONVERSATION)).await;
    }

    // What only its Host's record of the exit names counts the same.
    let unrecorded = AgentIdV1::new("unrecorded-ended-agent").unwrap();
    let source = launch_conversation(
        &state,
        &hmux,
        "unrecorded-ended-source",
        Some("host-conversation"),
    )
    .await;
    bind_source_conversation(&state, &unrecorded, &source, None).await;
    end_session(&hmux, &source).await;
    for (attempt, conversation) in [
        ("host-fresh", Value::Null),
        ("host-other", json!("another")),
    ] {
        let refused = call(
            &state,
            "hibernate",
            attempt,
            start_ended(&unrecorded, conversation),
        )
        .await
        .unwrap_err();
        assert_eq!(refused.code, "agent_runtime_provider_conversation_stale");
        // The client reads there what to go on with.
        assert_untouched(&state, &unrecorded, Some("host-conversation")).await;
    }

    // Nor does another Agent get it.
    let other = ended_without_conversation(&state, &hmux, "other-ended-agent").await;
    let refused = call(
        &state,
        "hibernate",
        "take",
        start_ended(&other, json!(CONVERSATION)),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, "agent_runtime_transition_conflict");
    assert_untouched(&state, &other, None).await;
    assert_eq!(hmux.requests().len(), 3, "nothing was started");

    let started = call(
        &state,
        "hibernate",
        "named",
        start_ended(&agent_id, json!(CONVERSATION)),
    )
    .await
    .unwrap();
    assert_eq!(started["receipt"]["providerConversationRef"], CONVERSATION);
    close(&state, &agent_id).await;

    // A conversation its Agent has left is free again.
    let holder = state
        .store
        .agent_checkpoint_binding_authority(&unrecorded)
        .await
        .unwrap()
        .unwrap();
    crate::agent_runtime_transition_apply::record_native_provider_conversation_id(
        &state, holder, "went-on",
    )
    .await
    .unwrap();
    let started = call(
        &state,
        "hibernate",
        "left",
        start_ended(&other, json!("host-conversation")),
    )
    .await
    .unwrap();
    assert_eq!(
        started["receipt"]["providerConversationRef"],
        "host-conversation"
    );
    close(&state, &other).await;
}
