use dure_app::{
    AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentClientMessageIdV1, AgentExecutionProfileV1, AgentIdV1,
    AgentInteractionBindingV1, AgentInteractionSessionIdV1, AgentProviderRuntimeFenceV1,
    AgentRecordV1, AgentStartTurnIntentV1, AgentTimelineEpochV1, AgentTimelinePageV1,
    AgentTimelineReadDirectionV1, AgentTimelineReadRequestV1, AgentTimelineReadV1,
    AgentTimelineStore, AgentTurnIdV1, DomainStore, ProjectIdV1, ProjectRecordV1, ProviderIdV1,
    WorkspaceIdV1, WorkspaceRecordV1,
};
use dure_app_sqlite::SqliteDomainStore;
use std::sync::Arc;

use super::{AgentConversationErrorV1, AgentConversationService, AgentProviderCommands};

/// Exercise the queue with a fixture provider and the service's real store.
pub async fn start_queued_turn(
    service: &AgentConversationService<SqliteDomainStore>,
    provider: &impl AgentProviderCommands,
    binding: &AgentInteractionBindingV1,
) -> Result<Option<dure_app::AgentTurnEffectReceiptV1>, AgentConversationErrorV1> {
    service.start_queued_turn(provider, binding).await
}

pub fn runtime() -> AgentProviderRuntimeFenceV1 {
    AgentProviderRuntimeFenceV1 {
        runtime_generation: "runtime-fake-1".into(),
        provider_epoch: "epoch-fake-1".into(),
    }
}

pub async fn fixture(path: &std::path::Path) -> Arc<SqliteDomainStore> {
    let store = Arc::new(SqliteDomainStore::open(path).await.unwrap());
    store
        .upsert_project(&ProjectRecordV1 {
            project_id: ProjectIdV1::new("project-fake").unwrap(),
            root_path: "/workspace/fake".into(),
            display_name: "Fake".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    store
        .upsert_workspace(&WorkspaceRecordV1 {
            workspace_id: WorkspaceIdV1::new("workspace-fake").unwrap(),
            project_id: ProjectIdV1::new("project-fake").unwrap(),
            root_path: "/workspace/fake/.worktrees/agent".into(),
            base_commit_sha: None,
            created_at_ms: 2,
            updated_at_ms: 2,
        })
        .await
        .unwrap();
    store
        .upsert_agent(&AgentRecordV1 {
            agent_id: AgentIdV1::new("agent-fake").unwrap(),
            workspace_id: WorkspaceIdV1::new("workspace-fake").unwrap(),
            provider_id: ProviderIdV1::new("provider.fake").unwrap(),
            display_name: "Fake".into(),
            created_at_ms: 3,
            updated_at_ms: 3,
        })
        .await
        .unwrap();
    store
        .create_agent_interaction(&AgentInteractionBindingV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-fake").unwrap(),
            agent_id: AgentIdV1::new("agent-fake").unwrap(),
            provider_id: ProviderIdV1::new("provider.fake").unwrap(),
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            provider_conversation_ref: None,
            runtime: runtime(),
            timeline_epoch: AgentTimelineEpochV1::new("timeline-fake").unwrap(),
            binding_revision: 1,
            history_complete: true,
            created_at_ms: 4,
            updated_at_ms: 4,
        })
        .await
        .unwrap();
    store
}

pub fn intent() -> AgentStartTurnIntentV1 {
    AgentStartTurnIntentV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: AgentInteractionSessionIdV1::new("interaction-fake").unwrap(),
        runtime: runtime(),
        turn_id: AgentTurnIdV1::new("turn-fake-1").unwrap(),
        client_message_id: AgentClientMessageIdV1::new("message-fake-1").unwrap(),
        input: "Persist me first".into(),
        requested_at_ms: 10,
    }
}

pub async fn timeline(
    service: &AgentConversationService<SqliteDomainStore>,
) -> AgentTimelinePageV1 {
    let AgentTimelineReadV1::Page { page } = service
        .read(&AgentTimelineReadRequestV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-fake").unwrap(),
            direction: AgentTimelineReadDirectionV1::Tail,
            cursor: None,
            limit: 8,
        })
        .await
        .unwrap()
    else {
        panic!("timeline unexpectedly reset");
    };
    *page
}
