//! A switch hands its conversation's Hmux writer claim straight from its
//! source to its target, so nothing else can take the conversation in between
//! (hebbianai/dure#2381).
use super::*;
use dure_app::{AgentRuntimeTransitionAdvanceRequestV1, AgentRuntimeTransitionAdvanceV1};
use hmux_client::recovery_journal::managed_create_ledger::{
    PendingConversationWriterHandoff, pending_conversation_writer_handoffs,
};

mod other_writer;

/// The backend dies after it handed the conversation to the switch's target
/// and before it stopped the source, and a person then ends the source by
/// hand. No other create can take the conversation; the backend's next start
/// keeps the handoff its switch still needs, and the switch's own target takes
/// the conversation.
#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn a_switch_keeps_its_conversation_when_its_backend_dies_between_handoff_and_stop() {
    let (hmux, state, agent_id, source) = admitted_switch("handoff", Some(CONVERSATION)).await;
    hand_off(&state, &agent_id).await;
    hmux.stop(&source);

    let refused = intrude(&state, &hmux, "handoff-intruder")
        .await
        .unwrap_err();
    assert_eq!(refused.code, "hmux_managed_conversation_writer_conflict");
    let detail = refused.detail.unwrap_or_default();
    assert!(
        detail.contains("held for the runtime switch of handoff-agent, whose old session"),
        "{detail}"
    );
    agent_runtime_transition_apply::release_unused_handoffs(&state, None).await;
    assert_eq!(pending(&hmux).len(), 1);

    let receipt = agent_runtime_transition_apply::apply(&state, "handoff", switch(&agent_id))
        .await
        .expect("the switch's own target takes the conversation");
    assert_eq!(
        serde_json::to_value(&receipt).unwrap()["selectionRevision"],
        2
    );
    assert!(pending(&hmux).is_empty());
    let held = intrude(&state, &hmux, "handoff-late-intruder")
        .await
        .unwrap_err();
    assert_eq!(held.code, "hmux_managed_conversation_writer_conflict");
    assert!(!held.detail.unwrap_or_default().contains("runtime switch"));
    close(&state, &agent_id).await;
}

/// A switch that ends in repair releases its handoff as it ends: the
/// conversation is free for the repair, or for anyone.
#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn a_switch_that_ends_in_repair_releases_its_handoff() {
    let (hmux, state, agent_id, source) =
        admitted_switch("handoff-repair", Some(CONVERSATION)).await;
    hand_off(&state, &agent_id).await;
    hmux.stop(&source);
    hmux.refuse_next_launch("qa_target_rejected");

    let refused =
        agent_runtime_transition_apply::apply(&state, "handoff-repair", switch(&agent_id))
            .await
            .unwrap_err();

    assert_eq!(refused.code, "agent_runtime_repair_required", "{refused:?}");
    assert!(pending(&hmux).is_empty());
    let started = intrude(&state, &hmux, "repair-intruder")
        .await
        .expect("a repaired switch holds no conversation");
    hmux.stop(&started);
}

/// Two backends share one discovery root. Each ends only the handoffs it
/// wrote: the other backend, which knows neither the Agent nor its switch,
/// leaves this one's handoff alone, and this backend ends it once its switch
/// has ended.
#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn a_backend_releases_only_the_handoffs_it_wrote() {
    let (hmux, state, agent_id, source) =
        admitted_switch("handoff-shared", Some(CONVERSATION)).await;
    hand_off(&state, &agent_id).await;
    let (_other_root, mut other, _, _) = fixture(Vec::new()).await;
    other.hmux_identity = state.hmux_identity.clone();
    assert_ne!(other.store.database_path(), state.store.database_path());

    agent_runtime_transition_apply::release_unused_handoffs(&other, None).await;
    let kept_by_other = pending(&hmux);
    agent_runtime_transition_apply::release_unused_handoffs(&state, None).await;
    let kept_while_needed = pending(&hmux);
    let transition = active(&state, &agent_id).await;
    state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: transition.intent.operation_id.clone(),
            expected_journal_revision: transition.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceRetained {
                reason: None,
                login: None,
            },
            advanced_at_ms: transition.updated_at_ms + 1,
        })
        .await
        .unwrap();
    agent_runtime_transition_apply::release_unused_handoffs(&other, None).await;
    let kept_after_end_by_other = pending(&hmux);
    agent_runtime_transition_apply::release_unused_handoffs(&state, None).await;
    let left = pending(&hmux);
    hmux.stop(&source);

    assert_eq!(kept_by_other.len(), 1);
    assert_eq!(kept_while_needed, kept_by_other);
    assert_eq!(kept_after_end_by_other, kept_by_other);
    assert!(left.is_empty());
}

/// A switch that ended while no backend released its handoff leaves none
/// behind: the next backend start ends it, and the conversation is free.
#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn a_backend_start_releases_the_handoff_of_a_switch_that_ended() {
    let (hmux, state, agent_id, source) =
        admitted_switch("handoff-ended", Some(CONVERSATION)).await;
    hand_off(&state, &agent_id).await;
    hmux.stop(&source);
    let transition = active(&state, &agent_id).await;
    state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: transition.intent.operation_id.clone(),
            expected_journal_revision: transition.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceRetained {
                reason: None,
                login: None,
            },
            advanced_at_ms: transition.updated_at_ms + 1,
        })
        .await
        .unwrap();
    assert!(intrude(&state, &hmux, "ended-intruder").await.is_err());

    agent_runtime_transition_apply::release_unused_handoffs(&state, None).await;

    assert!(pending(&hmux).is_empty());
    let started = intrude(&state, &hmux, "ended-intruder-again")
        .await
        .expect("the conversation is free once the ended switch's handoff is released");
    hmux.stop(&started);
}

async fn active(state: &ServiceState, agent_id: &AgentIdV1) -> AgentRuntimeTransitionRecordV1 {
    state
        .store
        .active_agent_runtime_transition(agent_id)
        .await
        .unwrap()
        .unwrap()
}

/// What the switch does before it stops its source.
async fn hand_off(state: &ServiceState, agent_id: &AgentIdV1) {
    let transition = active(state, agent_id).await;
    let prepared = state
        .credential_profiles
        .prepare_for_launch(
            &transition.intent.source.provider_id,
            &transition.intent.target_execution_profile,
        )
        .await
        .unwrap();
    assert!(
        agent_runtime_transition_apply::native::hand_off_before_stop(state, &transition, &prepared)
            .await
            .is_ok()
    );
    assert_eq!(
        pending_conversation_writer_handoffs(&state.hmux_identity.discovery_root)
            .unwrap()
            .len(),
        1
    );
}

fn pending(hmux: &RealHmux) -> Vec<PendingConversationWriterHandoff> {
    pending_conversation_writer_handoffs(&hmux.discovery).unwrap()
}

/// Another session asking for the same conversation.
async fn intrude(
    state: &ServiceState,
    hmux: &RealHmux,
    key: &str,
) -> Result<WorkflowSessionGenerationV1, WorkflowSessionLaunchFailureV1> {
    state
        .credential_aware_workflow_launcher
        .launch_with_provider_state(
            WorkflowSessionLaunchRequestV1 {
                runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                launch_idempotency_key: key.into(),
                session_id: key.into(),
                workspace_id: "workspace-1".into(),
                provider_id: ProviderIdV1::new("codex").unwrap(),
                provider_conversation_ref: Some(CONVERSATION.into()),
                permission_mode: ProviderPermissionModeV1::Default,
                provider_executable: hmux.root.join("codex-fixture").to_str().unwrap().into(),
                provider_arguments: vec!["resume".into(), CONVERSATION.into()],
                provider_resume: None,
                initial_prompt: None,
                working_directory: hmux.root.to_str().unwrap().into(),
                prelaunch_command: None,
                first_run_prompts: Vec::new(),
                unattended: false,
            },
            ProviderStateEnvironment::default(),
            None,
        )
        .await
        .map(|receipt| receipt.session)
}

/// A project move hands the conversation to its target in the destination
/// workspace. Its source stops, and its target's launch fails once before
/// Hmux starts anything: in that gap no other create can take the
/// conversation, and the next attempt's target, in the other workspace, takes
/// it.
#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn a_project_move_hands_its_conversation_to_its_target_in_another_workspace() {
    use agent_runtime_transition_apply::project_move;
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    let destination = crate::workspace_git::tests::repository().await;
    let destination_root = dunce::canonicalize(destination.path()).unwrap();
    write_fixture_executable(
        root.path().join("codex-fixture"),
        "#!/bin/sh\nexec sleep 120\n",
    );
    register_project(
        &state.projects_catalog_path,
        "move-destination".into(),
        "Move destination".into(),
        destination_root.to_str().unwrap().into(),
    )
    .unwrap();
    let sessions = disposable_home().join(".codex/sessions");
    fs::create_dir_all(&sessions).unwrap();
    fs::write(
        sessions.join(format!("rollout-{CONVERSATION}.jsonl")),
        format!("{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{CONVERSATION}\"}}}}\n"),
    )
    .unwrap();
    let hmux = RealHmux::install(root, &mut state);
    let source = launch(&state, &hmux, "handoff-move-source").await;
    let agent = AgentIdV1::new("handoff-move-agent").unwrap();
    bind_source(&state, &agent, &source).await;
    state_reporter::report(
        &hmux,
        &source,
        hmux_client::AgentRuntimeActivity::Waiting,
        hmux_client::AgentRuntimeAttention::None,
        true,
    );
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent)
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !query_hmux_for_runtime_transition(
            &state.hmux_identity,
            &source.session_id,
            &source.workspace_id,
            &authority_stop_fence(&authority),
        )
        .await
        .is_ok_and(|observed| observed.managed_stop_quiescence_fence().is_ok())
        {
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    let preview = project_move::preview(&state, serde_json::from_value(json!({"schemaVersion": 1, "agentId": agent, "projectId": "move-destination", "idempotencyKey": "handoff-project-move"})).unwrap()).await.unwrap();
    let body = json!({"schemaVersion": 1, "plan": preview["plan"], "confirmRestart": true});
    hmux.defer_next_launch("qa_target_launch_deferred");

    let deferred = project_move::apply(&state, serde_json::from_value(body.clone()).unwrap())
        .await
        .unwrap_err();
    let waiting = pending(&hmux);
    let stopped = hmux.session(&source).lifecycle;
    let refused = intrude(&state, &hmux, "handoff-move-intruder")
        .await
        .unwrap_err();
    let applied = project_move::apply(&state, serde_json::from_value(body).unwrap())
        .await
        .expect("the move's own target takes the conversation");

    assert_eq!(deferred.code, "qa_target_launch_deferred", "{deferred:?}");
    assert_eq!(stopped, hmux_client::SessionLifecycle::Exited);
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].holder, "handoff-move-agent");
    assert_eq!(waiting[0].source.workspace_id(), source.workspace_id);
    assert_ne!(waiting[0].target.workspace_id(), source.workspace_id);
    assert!(
        refused
            .detail
            .unwrap_or_default()
            .contains("held for the runtime switch of handoff-move-agent"),
    );
    assert_eq!(applied["receipt"]["providerConversationRef"], CONVERSATION);
    assert!(pending(&hmux).is_empty());
    let selected = state.store.agent(&agent).await.unwrap().unwrap();
    assert_eq!(
        state
            .store
            .workspace(&selected.workspace_id)
            .await
            .unwrap()
            .unwrap()
            .root_path,
        destination_root.to_str().unwrap()
    );
}
