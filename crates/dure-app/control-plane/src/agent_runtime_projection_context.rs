use dure_app::{
    AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1, AgentIdV1, AgentRuntimeBindingAuthorityV1,
    AgentRuntimeTransitionStateV1, AgentRuntimeTransitionStore, DomainStore, OperationIdV1,
    ProjectIdV1, ProviderIdV1, WorkspaceIdV1,
};
use serde::Serialize;

use crate::ServiceState;
use crate::agent_last_start::LastStartProjectionV1;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentRuntimeProjectionContextV1 {
    schema_version: u16,
    identity: AgentRuntimeProjectionIdentityV1,
    agent: AgentRuntimeProjectionAgentV1,
    workspace: AgentRuntimeProjectionWorkspaceV1,
    project: AgentRuntimeProjectionProjectV1,
    #[serde(skip_serializing_if = "Option::is_none")]
    workspace_move: Option<AgentRuntimeWorkspaceMoveProjectionV1>,
    /// What started the stable runtime, and when (#3249).
    #[serde(skip_serializing_if = "Option::is_none")]
    last_start: Option<LastStartProjectionV1>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct AgentRuntimeWorkspaceMoveProjectionV1 {
    operation_id: OperationIdV1,
    committed_selection_revision: i64,
    source_root_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_authority: Option<dure_app::AgentCheckpointBindingAuthorityV1>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_structured_binding: Option<dure_app::AgentInteractionBindingV1>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum AgentRuntimeProjectionIdentityV1 {
    Registered,
    CheckpointBootstrap {
        #[serde(rename = "runtimeWorkspaceId")]
        runtime_workspace_id: WorkspaceIdV1,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct AgentRuntimeProjectionAgentV1 {
    agent_id: AgentIdV1,
    workspace_id: WorkspaceIdV1,
    provider_id: ProviderIdV1,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct AgentRuntimeProjectionWorkspaceV1 {
    workspace_id: WorkspaceIdV1,
    project_id: ProjectIdV1,
    root_path: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct AgentRuntimeProjectionProjectV1 {
    project_id: ProjectIdV1,
    root_path: String,
}

/// [`read_agent`], for an Agent whose stable runtime is `authority`.
pub(crate) async fn read(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    provider_id: &ProviderIdV1,
    authority: &AgentRuntimeBindingAuthorityV1,
) -> Result<AgentRuntimeProjectionContextV1, String> {
    let mut context = read_agent(state, agent_id).await?;
    if context.agent.provider_id != *provider_id {
        return Err("agent_runtime_projection_identity_mismatch".into());
    }
    context.last_start = crate::agent_last_start::read(&state.store, agent_id, authority).await;
    Ok(context)
}

pub(crate) async fn read_agent(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<AgentRuntimeProjectionContextV1, String> {
    let agent = state
        .store
        .agent(agent_id)
        .await
        .map_err(|_| "agent_runtime_projection_identity_read_failed")?
        .ok_or("agent_runtime_projection_identity_unavailable")?;
    let workspace = state
        .store
        .workspace(&agent.workspace_id)
        .await
        .map_err(|_| "agent_runtime_projection_identity_read_failed")?
        .ok_or("agent_runtime_projection_identity_unavailable")?;
    let project = state
        .store
        .project(&workspace.project_id)
        .await
        .map_err(|_| "agent_runtime_projection_identity_read_failed")?
        .ok_or("agent_runtime_projection_identity_unavailable")?;

    let identity = match dure_app::agent_bootstrap_runtime_workspace(
        &agent.agent_id,
        &workspace.workspace_id,
        &project.project_id,
    )
    .map_err(|_| "agent_runtime_projection_identity_mismatch")?
    {
        Some(runtime_workspace_id) => AgentRuntimeProjectionIdentityV1::CheckpointBootstrap {
            runtime_workspace_id,
        },
        None => AgentRuntimeProjectionIdentityV1::Registered,
    };

    let workspace_move = committed_workspace_move(state, &agent.agent_id, &workspace).await?;

    Ok(AgentRuntimeProjectionContextV1 {
        schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
        identity,
        workspace_move,
        last_start: None,
        agent: AgentRuntimeProjectionAgentV1 {
            agent_id: agent.agent_id,
            workspace_id: agent.workspace_id,
            provider_id: agent.provider_id,
        },
        workspace: AgentRuntimeProjectionWorkspaceV1 {
            workspace_id: workspace.workspace_id,
            project_id: workspace.project_id,
            root_path: workspace.root_path,
        },
        project: AgentRuntimeProjectionProjectV1 {
            project_id: project.project_id,
            root_path: project.root_path,
        },
    })
}

// Deterministic workspace names locate evidence; only an exact committed journal
// grants a move. Pre-existing workspace names with this prefix remain readable.
pub(crate) async fn committed_move(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    workspace: &dure_app::WorkspaceRecordV1,
) -> Result<Option<dure_app::AgentRuntimeTransitionIntentV1>, String> {
    let Some(operation) = workspace
        .workspace_id
        .as_str()
        .strip_prefix("move-")
        .and_then(|id| OperationIdV1::new(id).ok())
    else {
        return Ok(None);
    };
    let Some(transition) = state
        .store
        .agent_runtime_transition(&operation)
        .await
        .map_err(|_| "agent_runtime_projection_identity_read_failed")?
    else {
        return Ok(None);
    };
    let Some(movement) = &transition.intent.workspace_move else {
        return Ok(None);
    };
    if transition.state != AgentRuntimeTransitionStateV1::Committed
        || transition.intent.source.agent_id != *agent_id
        || movement.target_workspace != *workspace
    {
        return Ok(None);
    }
    Ok(Some(transition.intent))
}

async fn committed_workspace_move(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    workspace: &dure_app::WorkspaceRecordV1,
) -> Result<Option<AgentRuntimeWorkspaceMoveProjectionV1>, String> {
    let Some(intent) = committed_move(state, agent_id, workspace).await? else {
        return Ok(None);
    };
    let Some(movement) = intent.workspace_move else {
        return Ok(None);
    };
    Ok(Some(AgentRuntimeWorkspaceMoveProjectionV1 {
        operation_id: intent.operation_id,
        committed_selection_revision: intent.source.revision + 1,
        source_root_path: movement.source_workspace.root_path,
        source_authority: match &intent.source_authority {
            AgentRuntimeBindingAuthorityV1::NativeCli { authority } => Some(authority.clone()),
            _ => None,
        },
        source_structured_binding: match &intent.source_authority {
            AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => Some(binding.clone()),
            _ => None,
        },
    }))
}
