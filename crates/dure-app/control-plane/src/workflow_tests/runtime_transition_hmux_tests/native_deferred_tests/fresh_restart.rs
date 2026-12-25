//! An Agent never given a message has no conversation to resume, so Update
//! agents' restart starts it fresh on the new release (#2821). Anything the
//! Host shows was said, or text typed and not sent, keeps it running.
use super::*;

/// The restart Update agents asks for.
fn restart(agent_id: &AgentIdV1, wake_after_stop: bool) -> Value {
    json!({ "schemaVersion": 1, "agentId": agent_id, "expectedSourceRevision": 1,
        "wakeAfterStop": wake_after_stop })
}

/// A Codex Agent whose Host shows nothing was ever said: no conversation, no
/// turn, idle, and nothing typed.
async fn never_given_a_message(
    state: &ServiceState,
    hmux: &RealHmux,
    agent: &str,
) -> (AgentIdV1, WorkflowSessionGenerationV1) {
    let agent_id = AgentIdV1::new(agent).unwrap();
    let source = launch_conversation(state, hmux, &format!("{agent}-source"), None).await;
    bind_source_conversation(state, &agent_id, &source, None).await;
    state_reporter::report(
        hmux,
        &source,
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        false,
    );
    (agent_id, source)
}

async fn selection(state: &ServiceState, agent_id: &AgentIdV1) -> AgentRuntimeSelectionV1 {
    state
        .store
        .agent_runtime_selection(agent_id)
        .await
        .unwrap()
        .unwrap()
}

/// The restarted Agent keeps everything it was started with but its session.
fn assert_same_launch(before: &AgentRuntimeSelectionV1, after: &AgentRuntimeSelectionV1) {
    assert_eq!(after.revision, before.revision + 1);
    assert_eq!(
        (
            &after.agent_id,
            &after.provider_id,
            after.interaction_profile,
            &after.execution_profile,
            &after.permission_mode,
            &after.model,
            &after.effort,
        ),
        (
            &before.agent_id,
            &before.provider_id,
            before.interaction_profile,
            &before.execution_profile,
            &before.permission_mode,
            &before.model,
            &before.effort,
        )
    );
}

/// The launch names no conversation to resume, in its plan or its arguments.
/// (Its resume plan is only the template Hmux fills in once a conversation
/// exists.)
fn assert_starts_fresh(launch: &WorkflowSessionLaunchRequestV1) {
    assert_eq!(launch.provider_conversation_ref, None);
    assert!(
        !launch
            .provider_arguments
            .iter()
            .any(|argument| argument.contains("resume")),
        "{:?}",
        launch.provider_arguments
    );
}

fn without_conversation(receipt: &Value) -> bool {
    receipt
        .get("providerConversationRef")
        .is_none_or(Value::is_null)
}

#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run the deferred runtime control-plane smoke"]
async fn runtime_restart_starts_an_agent_never_given_a_message_fresh_uses_real_hmux() {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    write_fixture_executable(
        root.path().join("codex-fixture"),
        "#!/bin/sh\nexec sleep 300\n",
    );
    let hmux = RealHmux::install(root, &mut state);
    make_fixture_mutation_authority(&mut state);
    let (agent_id, source) = never_given_a_message(&state, &hmux, "fresh-update-agent").await;
    let original = hmux.session(&source);
    let before = selection(&state, &agent_id).await;

    let restarted = call(
        &state,
        "hibernate",
        "fresh-update",
        restart(&agent_id, true),
    )
    .await
    .expect("an Agent never given a message restarts fresh");
    assert_eq!(restarted["state"], "stable", "{restarted}");
    assert_eq!(restarted["receipt"]["selectionRevision"], 2);
    assert!(without_conversation(&restarted["receipt"]), "{restarted}");
    RealHmux::assert_exited(&original).await;
    let requests = hmux.requests();
    assert_eq!(requests.len(), 2, "one stop, one fresh start");
    assert_starts_fresh(&requests[1]);
    assert_eq!(requests[1].provider_id, source.provider_id);
    assert_eq!(requests[1].permission_mode, before.permission_mode);
    assert_same_launch(&before, &selection(&state, &agent_id).await);

    // The same request, retried, reads the restart back and starts nothing.
    // What started the agent is written on a task of its own, so either answer
    // may come before it.
    let without_last_start = |mut answer: Value| {
        answer["projectionContext"]
            .as_object_mut()
            .unwrap()
            .remove("lastStart");
        answer
    };
    let replayed = call(
        &state,
        "hibernate",
        "fresh-update",
        restart(&agent_id, true),
    )
    .await
    .unwrap();
    assert_eq!(without_last_start(replayed), without_last_start(restarted));
    assert_eq!(hmux.requests().len(), 2);
    call(
        &state,
        "stop",
        "fresh-update-close",
        json!({ "schemaVersion": 1, "agentId": agent_id }),
    )
    .await
    .unwrap();
}

#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run the deferred runtime control-plane smoke"]
async fn runtime_restart_keeps_an_agent_something_was_said_to_uses_real_hmux() {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    write_fixture_executable(
        root.path().join("codex-fixture"),
        "#!/bin/sh\nexec sleep 300\n",
    );
    let hmux = RealHmux::install(root, &mut state);
    make_fixture_mutation_authority(&mut state);

    // Each is refused before anything stops: (agent, how it differs from one
    // never given a message, the restart asked for, the refusal, its reason).
    // One busy before its first turn ends waits like any busy Agent: it has
    // a conversation or nothing said once that settles.
    type Said = fn(&RealHmux, &WorkflowSessionGenerationV1);
    let cases: [(&str, Said, bool, &str, Option<&str>); 5] = [
        (
            "typed-update-agent",
            |hmux, source| {
                hmux_client::LocalSessionCatalog::new(&hmux.discovery)
                    .open(&hmux_client::SessionSelector::new(
                        &source.session_id,
                        Some(source.workspace_id.clone()),
                    ))
                    .unwrap()
                    .send_input(b"first message, not sent".to_vec())
                    .unwrap();
            },
            true,
            "agent_runtime_source_busy",
            Some("controller_input_pending"),
        ),
        (
            "answered-update-agent",
            // A turn ran, and its Host was told no conversation.
            |hmux, source| {
                state_reporter::report(
                    hmux,
                    source,
                    AgentRuntimeActivity::Working,
                    AgentRuntimeAttention::None,
                    false,
                );
                state_reporter::report(
                    hmux,
                    source,
                    AgentRuntimeActivity::Waiting,
                    AgentRuntimeAttention::None,
                    true,
                );
            },
            true,
            "agent_runtime_provider_conversation_unavailable",
            None,
        ),
        (
            "working-update-agent",
            |hmux, source| {
                state_reporter::report(
                    hmux,
                    source,
                    AgentRuntimeActivity::Working,
                    AgentRuntimeAttention::None,
                    false,
                );
            },
            true,
            "agent_runtime_source_busy",
            Some("agent_working"),
        ),
        (
            "asking-update-agent",
            |hmux, source| {
                state_reporter::report(
                    hmux,
                    source,
                    AgentRuntimeActivity::Waiting,
                    AgentRuntimeAttention::InputRequired,
                    false,
                );
            },
            true,
            "agent_runtime_source_busy",
            Some("agent_attention_required"),
        ),
        // A hibernation that doesn't wake after its stop still has nothing
        // to wake, so it is refused as before.
        (
            "hibernated-fresh-agent",
            |_, _| {},
            false,
            "agent_runtime_provider_conversation_unavailable",
            None,
        ),
    ];
    for (agent, said, wake_after_stop, code, reason) in cases {
        let (agent_id, source) = never_given_a_message(&state, &hmux, agent).await;
        said(&hmux, &source);
        let original = hmux.session(&source);
        let launches = hmux.requests().len();

        let refused = call(
            &state,
            "hibernate",
            agent,
            restart(&agent_id, wake_after_stop),
        )
        .await
        .unwrap_err();
        assert_eq!(refused.code, code, "{agent}: {refused:?}");
        assert_eq!(
            refused
                .details
                .as_ref()
                .and_then(|details| details["reasonCode"].as_str()),
            reason,
            "{agent}"
        );
        assert_eq!(
            refused.disposition == BackendFailureDispositionV1::Terminal,
            !wake_after_stop,
            "{agent}: only the hibernation can't be answered differently later"
        );
        assert!(
            hmux.session(&source).same_generation(&original),
            "{agent} keeps running"
        );
        assert_eq!(hmux.requests().len(), launches, "{agent}");
        assert_eq!(
            state
                .store
                .active_agent_runtime_transition(&agent_id)
                .await
                .unwrap(),
            None,
            "{agent}: nothing was admitted"
        );
        hmux.stop(&source);
    }
}

/// A restart cut off between its stop and the new session's start, as by a
/// backend that quit there, starts the Agent fresh once a backend is back:
/// the stop already asked for the wake, and nothing asks for a conversation.
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run the deferred runtime control-plane smoke"]
async fn runtime_restart_cut_off_after_its_stop_starts_fresh_on_recovery_uses_real_hmux() {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    write_fixture_executable(
        root.path().join("codex-fixture"),
        "#!/bin/sh\nexec sleep 300\n",
    );
    let hmux = RealHmux::install(root, &mut state);
    make_fixture_mutation_authority(&mut state);
    let (agent_id, source) = never_given_a_message(&state, &hmux, "cut-update-agent").await;
    let original = hmux.session(&source);
    let before = selection(&state, &agent_id).await;

    hmux.defer_next_launch("qa_target_launch_deferred");
    let cut = call(&state, "hibernate", "cut-update", restart(&agent_id, true))
        .await
        .unwrap_err();
    assert_eq!(cut.code, "qa_target_launch_deferred", "{cut:?}");
    RealHmux::assert_exited(&original).await;

    // Another backend opens the same store.
    state.store = Arc::new(
        SqliteDomainStore::open(hmux.root.join("domain.sqlite"))
            .await
            .unwrap(),
    );
    let pending = state
        .store
        .active_agent_runtime_transition(&agent_id)
        .await
        .unwrap()
        .expect("the stopped restart is still under way");
    assert!(
        pending.permits_target_effects(),
        "its stop asked for the wake"
    );
    assert!(
        pending
            .intent
            .provider_conversation_ref
            .as_option()
            .is_none()
    );
    assert!(
        state
            .store
            .agent_runtime_incomplete_recovery_candidates()
            .await
            .unwrap()
            .contains(&agent_id)
    );
    let state = Arc::new(state);
    let recovery = tokio::spawn(crate::agent_runtime_recovery::run(Arc::clone(&state)));
    let stable = eventually(async || inspect(&state, &agent_id).await["state"] == "stable").await;
    recovery.abort();
    let _ = recovery.await;
    stable.expect("recovery starts the stopped restart's Agent");

    let requests = hmux.requests();
    assert_eq!(
        requests.len(),
        3,
        "the source, the cut-off start, the fresh one"
    );
    assert_starts_fresh(&requests[2]);
    let after = inspect(&state, &agent_id).await;
    assert!(without_conversation(&after["receipt"]), "{after}");
    assert_same_launch(&before, &selection(&state, &agent_id).await);
    call(
        &state,
        "stop",
        "cut-update-close",
        json!({ "schemaVersion": 1, "agentId": agent_id }),
    )
    .await
    .unwrap();
}

/// A restart cut off between its Host's stop and the stop's record, as by a
/// backend that quit there, starts the Agent fresh too once a backend is
/// back: its provider is gone, and every look before showed nothing said.
#[tokio::test]
#[ignore = "requires isolated real Hmux binaries; run the deferred runtime control-plane smoke"]
async fn runtime_restart_cut_off_during_its_stop_starts_fresh_on_recovery_uses_real_hmux() {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    write_fixture_executable(
        root.path().join("codex-fixture"),
        "#!/bin/sh\nexec sleep 300\n",
    );
    let hmux = RealHmux::install(root, &mut state);
    make_fixture_mutation_authority(&mut state);
    let (agent_id, source) = never_given_a_message(&state, &hmux, "stopping-update-agent").await;
    let original = hmux.session(&source);
    let before = selection(&state, &agent_id).await;

    // The restart as admission records it, its stop not yet recorded.
    let crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable {
        selection: stable,
        authority,
    } = crate::agent_runtime_projection::read_locked(&state, &agent_id)
        .await
        .unwrap()
    else {
        panic!("stable source required")
    };
    let intent = AgentRuntimeTransitionIntentV1 {
        schema_version: 1,
        operation_id: OperationIdV1::new("runtime-transition-stopping-update").unwrap(),
        idempotency_key: "runtime-attempt-stopping-update".into(),
        source: *stable.clone(),
        source_authority: *authority,
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::fresh(),
        target_interaction_profile: stable.interaction_profile,
        target_execution_profile: stable.execution_profile.clone(),
        target_launch_selection: None,
        workspace_move: None,
        requested_at_ms: stable.updated_at_ms + 1,
        pending_scheduled_prompts: None,
        continues_turn_stopped_by: None,
        target_provider_id: None,
    };
    crate::agent_runtime_checkout::ensure(&state, &intent.source, &intent.source_authority)
        .await
        .unwrap();
    state
        .store
        .admit_agent_runtime_transition_waking_after_stop(&intent)
        .await
        .unwrap();
    // Its stop went through, and the backend quit before recording it.
    hmux.stop(&source);
    RealHmux::assert_exited(&original).await;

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
    let record = state
        .store
        .agent_runtime_transition(&intent.operation_id)
        .await
        .unwrap();
    stable.unwrap_or_else(|_| panic!("recovery starts the Agent: {record:?}"));

    let requests = hmux.requests();
    assert_eq!(
        requests.len(),
        2,
        "the source and the fresh one: {record:?}"
    );
    assert_starts_fresh(&requests[1]);
    let after = inspect(&state, &agent_id).await;
    assert!(without_conversation(&after["receipt"]), "{after}");
    assert_same_launch(&before, &selection(&state, &agent_id).await);
    call(
        &state,
        "stop",
        "stopping-update-close",
        json!({ "schemaVersion": 1, "agentId": agent_id }),
    )
    .await
    .unwrap();
}
