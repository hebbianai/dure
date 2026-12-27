use super::*;
use crate::managed_structured_runtime::cloud;
use dure_app::{AgentExecutionProfileV1, AgentSpawnWorktreePolicyV1, DomainStore, ProviderIdV1};

pub(crate) const CLOUD_ENVIRONMENTS: &str = "agent_spawn.cloud_environments";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    schema_version: u16,
    provider_id: ProviderIdV1,
    reference_id: String,
    credential_generation: String,
    place: Option<Place>,
}

pub(crate) async fn cloud_environments(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let request: Request = serde_json::from_value(body.clone()).map_err(|_| invalid())?;
    if request.schema_version != 1 {
        return Err(invalid());
    }
    let login = AgentExecutionProfileV1::CredentialReference {
        reference_id: request.reference_id,
        credential_generation: Some(request.credential_generation),
    };
    login.validate().map_err(|_| invalid())?;
    let provider = request.provider_id;
    let profile = state
        .credential_profiles
        .resolve(&provider, &login)
        .await
        .map_err(|error| BackendDispatchError::terminal(error.code()))?
        .ok_or_else(invalid)?;
    let runs = state
        .store
        .recent_cloud_runs(&provider, &login, None)
        .await
        .map_err(|_| invalid())?;
    let mut environments = Vec::with_capacity(runs.len());
    for run in runs {
        let plan = run.plan.request;
        if let AgentSpawnWorktreePolicyV1::Cloud {
            environment_id: Some(id),
        } = plan.worktree
            && cloud::validate(&provider, Some(&id)).is_ok()
        {
            let project = state
                .store
                .project(&plan.project_id)
                .await
                .map_err(|_| invalid())?
                .map_or(plan.agent_name, |project| project.display_name);
            environments.push(json!({"id":id, "project":project, "at":run.created_at_ms}));
        }
    }
    let mut response = json!({"schemaVersion":1, "environments":environments});
    // Existing callers ask only for local history. A place opts into a
    // provider read and project recall, even when there is no project.
    let Some(place) = request.place else {
        return Ok(response);
    };
    if let Ok(Some(resolved)) = place::lookup(state, &place).await
        && let Some(last) = state
            .store
            .recent_cloud_runs(&provider, &login, Some(&resolved.project.projection().id))
            .await
            .map_err(|_| invalid())?
            .first()
        && let AgentSpawnWorktreePolicyV1::Cloud {
            environment_id: Some(id),
        } = &last.plan.request.worktree
        && cloud::validate(&provider, Some(id)).is_ok()
    {
        response["lastUsed"] = json!(id);
    }
    if let Some(entries) = cloud::environments(&provider, profile.directory()).await {
        response["catalog"] = Value::Array(entries);
    }
    state
        .credential_profiles
        .resolve(&provider, &login)
        .await
        .map_err(|error| BackendDispatchError::terminal(error.code()))?
        .ok_or_else(invalid)?;
    Ok(response)
}
