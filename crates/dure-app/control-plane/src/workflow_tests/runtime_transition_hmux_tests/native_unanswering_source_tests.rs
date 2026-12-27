//! A switch admitted while its source answered, whose source Host then stops
//! answering, as a Host does that never noticed its provider exit. Its
//! modules drive the same admitted switch after other changes at the source:
//! `handoff` after its conversation's writer claim moved, and
//! `work_after_admission` after it started a turn.
use super::*;
use hmux_client::{LocalProcessGenerationStatus, ProcessDescriptor, SessionLifecycle};

mod handoff;
mod work_after_admission;

const OPERATION: &str = "admitted-while-its-host-answered";

/// Once the provider and its session are gone, the stop retires the
/// generation, so the switch goes on instead of waiting for an inspection
/// that cannot come.
#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn an_admitted_switch_goes_on_when_its_host_cannot_answer_and_its_provider_is_gone() {
    let (hmux, state, agent_id, source) =
        admitted_switch("gone-provider", Some(CONVERSATION)).await;
    let before = hmux.session(&source);
    signal_exact(&before.host_process, libc::SIGSTOP);
    signal_exact(&before.provider_process, libc::SIGKILL);
    wait_absent(&before.provider_process).await;

    let result =
        agent_runtime_transition_apply::apply(&state, "gone-provider", switch(&agent_id)).await;
    let after = hmux.session(&source);
    let host = hmux_client::probe_local_process_generation(&before.host_process).unwrap();
    end_if_live(&before.host_process);

    let receipt = result.expect("the switch must go on once its provider is gone");
    let projection = serde_json::to_value(&receipt).unwrap();
    assert_eq!(projection["selectionRevision"], 2);
    assert_eq!(projection["providerConversationRef"], CONVERSATION);
    assert_eq!(after.lifecycle, SessionLifecycle::Exited);
    assert_eq!(
        after.exit.map(|exit| exit.reason).as_deref(),
        Some("abandoned_ready_generation")
    );
    assert_eq!(host, LocalProcessGenerationStatus::Absent);
    assert_eq!(hmux.requests().len(), 2);
    close(&state, &agent_id).await;
}

/// A source that may still run its provider is left as it is: the switch
/// stays admitted and refuses, as before, until the source stops or answers.
#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn an_admitted_switch_waits_while_its_unanswering_source_may_still_run() {
    let (hmux, state, agent_id, source) =
        admitted_switch("live-provider", Some(CONVERSATION)).await;
    let before = hmux.session(&source);
    signal_exact(&before.host_process, libc::SIGSTOP);

    let refused = agent_runtime_transition_apply::apply(&state, "live-provider", switch(&agent_id))
        .await
        .unwrap_err();
    let after = hmux.session(&source);
    let provider = hmux_client::probe_local_process_generation(&before.provider_process).unwrap();
    let observed = inspect(&state, &agent_id).await;
    end_if_live(&before.provider_process);
    end_if_live(&before.host_process);

    assert_eq!(refused.code, "hmux_descriptor_unavailable", "{refused:?}");
    assert!(
        refused
            .message
            .ends_with("the source's Host does not answer, and its provider still runs"),
        "a waiting switch says what it waits for: {refused:?}"
    );
    assert!(after.same_generation(&before));
    assert_eq!(after.lifecycle, SessionLifecycle::Ready);
    assert_eq!(provider, LocalProcessGenerationStatus::Live);
    assert_eq!(observed["state"], "transitioning");
    assert_eq!(observed["stage"], "admitted");
    assert_eq!(hmux.requests().len(), 1);
}

/// A switch that recorded no conversation cannot show which one it would
/// continue, so even a source whose provider is gone stays as it is.
#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn an_admitted_switch_without_a_conversation_leaves_an_unanswering_source() {
    let (hmux, state, agent_id, source) = admitted_switch("no-conversation", None).await;
    let before = hmux.session(&source);
    signal_exact(&before.host_process, libc::SIGSTOP);
    signal_exact(&before.provider_process, libc::SIGKILL);
    wait_absent(&before.provider_process).await;

    let refused =
        agent_runtime_transition_apply::apply(&state, "no-conversation", switch(&agent_id))
            .await
            .unwrap_err();
    let after = hmux.session(&source);
    let observed = inspect(&state, &agent_id).await;
    end_if_live(&before.host_process);

    assert_eq!(refused.code, "hmux_descriptor_unavailable", "{refused:?}");
    assert!(
        refused
            .message
            .ends_with("this switch recorded no conversation to continue"),
        "{refused:?}"
    );
    assert!(after.same_generation(&before));
    assert_eq!(after.lifecycle, SessionLifecycle::Ready);
    assert_eq!(observed["stage"], "admitted");
    assert_eq!(hmux.requests().len(), 1);
}

/// A source on its own Host, and a launch-selection switch the store admitted
/// while that Host answered. Another model stands for another account, so the
/// fixture needs no account secrets.
async fn admitted_switch(
    name: &str,
    conversation: Option<&str>,
) -> (
    RealHmux,
    ServiceState,
    AgentIdV1,
    WorkflowSessionGenerationV1,
) {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    write_fixture_executable(
        root.path().join("codex-fixture"),
        "#!/bin/sh\nexec sleep 120\n",
    );
    let hmux = RealHmux::install(root, &mut state);
    let agent_id = AgentIdV1::new(format!("{name}-agent")).unwrap();
    let source = launch(&state, &hmux, &format!("{name}-source")).await;
    bind_source_conversation(&state, &agent_id, &source, conversation).await;
    let selection = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let body = switch(&agent_id);
    state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: OperationIdV1::new(OPERATION).unwrap(),
            idempotency_key: OPERATION.into(),
            target_execution_profile: selection.execution_profile.clone(),
            source: selection,
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli { authority },
            source_stop_policy: body.source_stop_policy,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::from_option(
                conversation.map(str::to_owned),
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            target_launch_selection: body.target_launch_selection,
            workspace_move: None,
            requested_at_ms: 20,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();
    (hmux, state, agent_id, source)
}

/// The admitted switch, asked again: its retry drives the same transition.
fn switch(
    agent_id: &AgentIdV1,
) -> agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
    agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        target_interaction_profile: AgentInteractionProfileV1::NativeCli,
        expected_source_revision: Some(1),
        expected_operation_id: None,
        expected_journal_revision: None,
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        only_if_ended: false,
        share_conversations: false,
        target_execution_profile: None,
        target_launch_selection: Some(dure_app::AgentRuntimeLaunchSelectionV1 {
            model: Some(dure_app::AgentSpawnModelSelectionV1::parse("gpt-6-astra").unwrap()),
            effort: None,
            permission_mode: None,
        }),
        target_provider_id: None,
    }
}

/// Signals one exact fixture generation, never a reused process id.
fn signal_exact(process: &ProcessDescriptor, signal: libc::c_int) {
    assert_eq!(
        hmux_client::probe_local_process_generation(process).unwrap(),
        LocalProcessGenerationStatus::Live
    );
    let process_id = i32::try_from(process.process_id).unwrap();
    // SAFETY: the exact fixture generation was revalidated just above.
    assert_eq!(unsafe { libc::kill(process_id, signal) }, 0);
}

fn end_if_live(process: &ProcessDescriptor) {
    if matches!(
        hmux_client::probe_local_process_generation(process),
        Ok(LocalProcessGenerationStatus::Live)
    ) {
        signal_exact(process, libc::SIGKILL);
    }
}

async fn wait_absent(process: &ProcessDescriptor) {
    for _ in 0..200 {
        if hmux_client::probe_local_process_generation(process).unwrap()
            == LocalProcessGenerationStatus::Absent
        {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("fixture process {} did not exit", process.process_id);
}

async fn close(state: &ServiceState, agent_id: &AgentIdV1) {
    agent_runtime_close_apply::apply(
        state,
        "close-unanswering-source-successor",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
        },
    )
    .await
    .unwrap();
}
