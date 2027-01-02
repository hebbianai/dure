use super::*;
use crate::agent_runtime_transition_apply::{
    AgentRuntimeTransitionApplyBodyV1, AgentRuntimeTransitionApplyReceiptV1, apply,
};
use dure_app::{AgentIdV1, AgentQueuedInputPageV1, AgentQueuedTurnStore};

pub(crate) fn reserve_competing_writer(
    state: &crate::ServiceState,
    provider: &str,
    thread: &str,
) -> &'static str {
    use hmux_client::recovery_journal::managed_create_ledger::{
        ManagedCreateLedgerState, reserve_with_rehost_recipe_and_conversation,
    };

    let session = "session-0123456789abcdef0123456789abcdef";
    let conversation =
        hmux_client::ProviderConversationIdentitySeed::new(provider, thread).unwrap();
    let ManagedCreateLedgerState::Prepared(mut other) =
        reserve_with_rehost_recipe_and_conversation(
            &state.hmux_identity.discovery_root,
            "another-workspace",
            session,
            "other-start",
            &"a".repeat(64),
            None,
            Some(&conversation),
        )
        .unwrap()
    else {
        panic!("expected a writer")
    };
    other.checkpoint_pre_spawn_absence().unwrap();
    drop(other);
    session
}

pub(crate) fn release_competing_writer(state: &crate::ServiceState, session: &str) {
    use hmux_client::recovery_journal::managed_create_ledger::{
        ManagedCreateReconcileLedgerState, reconcile_identity,
    };
    let launch = hmux_client::ManagedCreateReconcileRequest::new(
        "other-start",
        session,
        "another-workspace",
    )
    .unwrap();
    let ManagedCreateReconcileLedgerState::PreSpawnAbsenceCheckpointed(mut other) =
        reconcile_identity(&state.hmux_identity.discovery_root, &launch).unwrap()
    else {
        panic!("the other session was changed")
    };
    other.abandon_before_completion().unwrap();
    drop(other);
}

pub(crate) async fn name_holder(state: &crate::ServiceState, agent: &AgentIdV1, session: &str) {
    let mut owner = state.store.agent(agent).await.unwrap().unwrap();
    owner.agent_id = dure_app::AgentIdV1::new("agent-holder").unwrap();
    owner.display_name = "Release notes".into();
    state.store.upsert_agent(&owner).await.unwrap();
    let generation = dure_app::WorkflowSessionGenerationV1 {
        session_id: session.into(),
        workspace_id: "another-workspace".into(),
        provider_id: owner.provider_id.clone(),
        runner_principal: "principal".into(),
        runner_instance: "instance".into(),
        channel_epoch: "1".into(),
        host_instance_id: "host".into(),
        terminal_epoch: "terminal".into(),
    };
    let binding = crate::service_fixture::rehost::runtime_transition_target_authority(
        &owner.agent_id,
        &generation,
        1,
        "account",
        10,
    );
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&binding)
        .await
        .unwrap();
}

pub(crate) async fn queue_message(state: &ServiceState, agent: &AgentIdV1) {
    let binding = state
        .store
        .agent_interaction_for_agent(agent)
        .await
        .unwrap()
        .unwrap();
    let intent =
        crate::timeline_bridge_test_support::turn_intent(&binding, "waiting", "Still unsent");
    state.store.enqueue_agent_turn(&intent, None).await.unwrap();
}

pub(crate) async fn stop_wait(state: &ServiceState, agent: &AgentIdV1) -> AgentQueuedInputPageV1 {
    let binding = state
        .store
        .agent_interaction_for_agent(agent)
        .await
        .unwrap()
        .unwrap();
    let queued = state
        .store
        .read_queued_agent_turns(&binding.interaction_session_id, 0)
        .await
        .unwrap();
    assert_eq!(queued.inputs.len(), 1);
    let body = crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
        schema_version: 1,
        agent_id: agent.clone(),
    };
    let result = Box::pin(crate::agent_runtime_close_apply::apply(
        state,
        "stop",
        body.clone(),
    ))
    .await
    .unwrap();
    assert_eq!(
        result,
        Box::pin(crate::agent_runtime_close_apply::apply(state, "stop", body))
            .await
            .unwrap()
    );
    assert_quiet(state, agent, &queued).await;
    queued
}

pub(crate) async fn assert_quiet(
    state: &ServiceState,
    agent: &AgentIdV1,
    queued: &AgentQueuedInputPageV1,
) {
    let observed = crate::agent_runtime_projection::read_locked(state, agent)
        .await
        .unwrap();
    assert!(observed.is_stopped() && !observed.is_removed());
    assert!(state.store.agent(agent).await.unwrap().is_some());
    assert!(
        !state
            .store
            .agent_runtime_incomplete_recovery_candidates()
            .await
            .unwrap()
            .contains(agent)
    );
    assert!(
        !state
            .store
            .agent_runtime_startup_recovery_candidates()
            .await
            .unwrap()
            .contains(agent)
    );
    assert!(
        !state
            .store
            .agents_with_queued_turns()
            .await
            .unwrap()
            .contains(agent)
    );
    assert_eq!(
        state
            .store
            .read_queued_agent_turns(&queued.interaction_session_id, 0)
            .await
            .unwrap(),
        *queued
    );
}

/// A person's request to start the Agent as it is selected, with `edit`.
pub(crate) async fn start(
    state: &ServiceState,
    key: &str,
    agent: &AgentIdV1,
    edit: impl FnOnce(&mut AgentRuntimeTransitionApplyBodyV1),
) -> Result<AgentRuntimeTransitionApplyReceiptV1, crate::BackendDispatchError> {
    let selection = state
        .store
        .agent_runtime_selection(agent)
        .await
        .unwrap()
        .unwrap();
    let mut body = AgentRuntimeTransitionApplyBodyV1 {
        schema_version: 1,
        agent_id: agent.clone(),
        expected_source_revision: Some(selection.revision),
        expected_operation_id: None,
        expected_journal_revision: None,
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        only_if_ended: false,
        share_conversations: false,
        target_interaction_profile: selection.interaction_profile,
        target_execution_profile: Some(selection.execution_profile),
        target_launch_selection: None,
        target_provider_id: None,
    };
    edit(&mut body);
    Box::pin(apply(state, key, body)).await
}

pub(crate) async fn resume_after_stop(state: &ServiceState, agent: &AgentIdV1, pending: &str) {
    let error = start(state, "resume-held-chat", agent, |_| {})
        .await
        .unwrap_err();
    assert_eq!(error.code, pending, "{error:?}");
}
