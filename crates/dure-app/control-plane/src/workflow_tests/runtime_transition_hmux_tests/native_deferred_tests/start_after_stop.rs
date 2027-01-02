//! #5738 on a real Hmux: a terminal Agent that rested, or whose start gave
//! up, starts again after its stop, once, and only when it is asked to.
use super::*;

async fn current(state: &ServiceState, agent: &AgentIdV1) -> WorkflowSessionGenerationV1 {
    let authority = state
        .store
        .agent_checkpoint_binding_authority(agent)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        authority.binding.provider_conversation_id.as_deref(),
        Some(CONVERSATION)
    );
    WorkflowSessionGenerationV1 {
        session_id: authority.binding.session_id,
        workspace_id: authority.runtime_workspace_id,
        provider_id: ProviderIdV1::new("codex").unwrap(),
        runner_principal: authority.runner_principal,
        runner_instance: authority.runner_instance,
        channel_epoch: authority.channel_epoch,
        host_instance_id: authority.host_instance_id,
        terminal_epoch: authority.terminal_epoch,
    }
}

async fn stop(state: &ServiceState, key: &str, agent: &AgentIdV1) {
    let body = agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
        schema_version: 1,
        agent_id: agent.clone(),
    };
    let stopped = agent_runtime_close_apply::apply(state, key, body).await;
    assert_eq!(
        stopped.unwrap(),
        json!({ "schemaVersion": 1, "stopped": true })
    );
}

async fn starts_again(gave_up: bool) {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    write_fixture_executable(
        root.path().join("codex-fixture"),
        "#!/bin/sh\nexec sleep 300\n",
    );
    let hmux = RealHmux::install(root, &mut state);
    make_fixture_mutation_authority(&mut state);
    let agent = AgentIdV1::new("start-after-stop-agent").unwrap();
    let source = launch(&state, &hmux, "start-after-stop-source").await;
    bind_source(&state, &agent, &source).await;
    let body = agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        schema_version: 1,
        agent_id: agent.clone(),
        target_interaction_profile: AgentInteractionProfileV1::NativeCli,
        expected_source_revision: Some(1),
        expected_operation_id: None,
        expected_journal_revision: None,
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        only_if_ended: false,
        share_conversations: false,
        target_execution_profile: None,
        target_launch_selection: None,
        target_provider_id: None,
    };
    let start = async |state: &ServiceState, key: &str| {
        agent_runtime_transition_apply::apply(state, key, body.clone()).await
    };

    state_reporter::report(
        &hmux,
        &source,
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        true,
    );
    let idle = observe_idle_body(&state, &hmux, &agent, &source).await;
    let asleep = call(&state, "hibernate", "rest", idle).await.unwrap();
    assert_eq!(asleep["deferredTarget"]["state"], "waiting");
    if gave_up {
        // Another session really holds the conversation, so Hmux refuses.
        let holder = launch(&state, &hmux, "conversation-holder").await;
        let wake = json!({
            "schemaVersion": 1, "agentId": agent,
            "operationId": asleep["operationId"],
            "expectedJournalRevision": asleep["journalRevision"],
            "expectedProviderConversationRef": CONVERSATION,
        });
        assert!(call(&state, "wake", "refused-wake", wake).await.is_err());
        hmux.stop(&holder);
    }
    let step = state
        .store
        .active_agent_runtime_transition(&agent)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (step.is_dormant(), step.state),
        if gave_up {
            (
                false,
                dure_app::AgentRuntimeTransitionStateV1::RepairRequired,
            )
        } else {
            (true, dure_app::AgentRuntimeTransitionStateV1::SourceStopped)
        }
    );
    let open = state
        .store
        .effective_agent_runtime_close(&agent)
        .await
        .unwrap();
    assert_eq!(open, None, "the stop below is the first");
    assert_eq!(
        hmux.session(&source).lifecycle,
        hmux_client::SessionLifecycle::Exited
    );

    let launched = hmux.requests().len();
    stop(&state, "stop", &agent).await;
    state.store = Arc::new(
        SqliteDomainStore::open(hmux.root.join("domain.sqlite"))
            .await
            .unwrap(),
    );
    assert_eq!(hmux.requests().len(), launched, "the stop starts nothing");

    let receipt = start(&state, "start").await.unwrap();
    assert_eq!(start(&state, "start").await.unwrap(), receipt);
    let requests = hmux.requests();
    assert_eq!(requests.len(), launched + 1, "one start");
    assert_eq!(
        requests
            .last()
            .unwrap()
            .provider_conversation_ref
            .as_deref(),
        Some(CONVERSATION)
    );
    let running = current(&state, &agent).await;
    assert_ne!(running.host_instance_id, source.host_instance_id);
    assert_eq!(
        hmux.session(&running).lifecycle,
        hmux_client::SessionLifecycle::Ready
    );
    assert_eq!(inspect(&state, &agent).await["state"], "stable");

    stop(&state, "last-stop", &agent).await;
    assert_eq!(
        hmux.session(&running).lifecycle,
        hmux_client::SessionLifecycle::Exited
    );
}

#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn a_resting_terminal_starts_again_after_its_stop_uses_real_hmux() {
    starts_again(false).await;
}

#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn a_terminal_whose_start_gave_up_starts_again_after_its_stop_uses_real_hmux() {
    starts_again(true).await;
}
