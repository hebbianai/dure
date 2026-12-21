use super::*;
use dure_app::{AgentExecutionProfileV1, AgentSpawnWorktreePolicyV1, DomainStore, ProviderIdV1};

pub(crate) const CLOUD_ENVIRONMENTS: &str = "agent_spawn.cloud_environments";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    schema_version: u16,
    provider_id: ProviderIdV1,
    reference_id: String,
    credential_generation: String,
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
    state
        .credential_profiles
        .resolve(&provider, &login)
        .await
        .map_err(|error| BackendDispatchError::terminal(error.code()))?
        .ok_or_else(invalid)?;
    let runs = state
        .store
        .recent_cloud_runs(&provider, &login)
        .await
        .map_err(|_| invalid())?;
    let mut environments = Vec::with_capacity(runs.len());
    for run in runs {
        let plan = run.plan.request;
        if let AgentSpawnWorktreePolicyV1::Cloud {
            environment_id: Some(id),
        } = plan.worktree
            && crate::managed_structured_runtime::cloud::validate(&provider, Some(&id)).is_ok()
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
    Ok(json!({"schemaVersion":1, "environments":environments}))
}
