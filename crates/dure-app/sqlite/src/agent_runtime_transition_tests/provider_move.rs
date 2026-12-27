//! A Chat Agent that goes on with another provider (#2857).

use dure_app::{
    AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentProviderConversationPlanV1,
    AgentRuntimeLaunchSelectionV1, AgentRuntimeReplacementV1,
};

use super::*;

fn chat_selection() -> AgentRuntimeSelectionV1 {
    AgentRuntimeSelectionV1 {
        interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
        ..native_selection()
    }
}

fn codex_login() -> AgentExecutionProfileV1 {
    AgentExecutionProfileV1::CredentialReference {
        reference_id: "codex-work".into(),
        credential_generation: Some("codex-v1".into()),
    }
}

fn move_to_codex() -> AgentRuntimeTransitionIntentV1 {
    AgentRuntimeTransitionIntentV1 {
        source: chat_selection(),
        source_authority: structured_authority(),
        target_execution_profile: codex_login(),
        target_launch_selection: Some(AgentRuntimeLaunchSelectionV1 {
            model: None,
            effort: None,
            permission_mode: Some(ProviderPermissionModeV1::Default),
        }),
        target_provider_id: Some(ProviderIdV1::new("codex").unwrap()),
        ..intent("move-1", "move-agent-1-to-codex")
    }
}

/// The Agent, its selection and its conversation run Claude until the move
/// commits, and Codex from then on, in one step; the person's conversation
/// keeps its place.
#[tokio::test]
async fn a_move_to_another_provider_commits_the_agent_and_its_conversation_there() {
    let temp_dir = TempDir::new().unwrap();
    let store = initialized_store(&database_path(&temp_dir)).await;
    publish_runtime_authority(&store, &structured_authority()).await;
    store
        .initialize_agent_runtime_selection(&chat_selection())
        .await
        .unwrap();
    let plan = move_to_codex();
    let agent_id = plan.source.agent_id.clone();
    store.admit_agent_runtime_transition(&plan).await.unwrap();
    store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            1,
            AgentRuntimeTransitionAdvanceV1::SourceStopped,
            125,
        ))
        .await
        .unwrap();
    let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: source } =
        structured_authority()
    else {
        unreachable!()
    };
    let target = store
        .replace_agent_interaction_runtime(&AgentRuntimeReplacementV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: source.interaction_session_id.clone(),
            expected_binding_revision: source.binding_revision,
            source: source.runtime.clone(),
            source_execution_profile: source.execution_profile.clone(),
            target: AgentProviderRuntimeFenceV1 {
                runtime_generation: "codex-runtime-1".into(),
                provider_epoch: "codex-server-1".into(),
            },
            target_execution_profile: codex_login(),
            provider_conversation_ref: plan
                .target_conversation_plan()
                .as_option()
                .map(str::to_owned),
            replaced_at_ms: 131,
            target_provider_id: Some(ProviderIdV1::new("codex").unwrap()),
        })
        .await
        .unwrap();
    assert_eq!(target.timeline_epoch, source.timeline_epoch);
    store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            2,
            AgentRuntimeTransitionAdvanceV1::TargetStarted {
                workspace: None,
                launch_idempotency_key: None,
                authority: Box::new(AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                    binding: target.clone(),
                }),
            },
            132,
        ))
        .await
        .unwrap();
    let agent = store.agent(&agent_id).await.unwrap().unwrap();
    assert_eq!(agent.provider_id.as_str(), "claude");
    assert_eq!(
        store.agent_runtime_selection(&agent_id).await.unwrap(),
        Some(chat_selection())
    );

    let committed = store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            3,
            AgentRuntimeTransitionAdvanceV1::Committed,
            140,
        ))
        .await
        .unwrap();
    assert_eq!(committed.state, AgentRuntimeTransitionStateV1::Committed);
    let selected = plan.target_selection_at(140).unwrap();
    assert_eq!(selected.provider_id.as_str(), "codex");
    assert_eq!(
        store.agent_runtime_selection(&agent_id).await.unwrap(),
        Some(selected)
    );
    let agent = store.agent(&agent_id).await.unwrap().unwrap();
    assert_eq!(agent.provider_id.as_str(), "codex");
    assert_eq!(agent.updated_at_ms, 140);
    assert_eq!(
        store.agent_interaction_for_agent(&agent_id).await.unwrap(),
        Some(target)
    );
    assert_eq!(
        plan.provider_conversation_ref,
        AgentProviderConversationPlanV1::resume("conversation-1").unwrap()
    );
}
